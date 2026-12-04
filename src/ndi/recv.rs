//! NDI receiver thread.
//!
//! The receiver owns the `NDIlib_recv_instance_t` for its whole lifetime and
//! copies every video/audio frame out of NDI's buffers before the next capture
//! call. Video goes into a "latest frame" slot (so a slow renderer can never
//! build up latency), audio goes straight into the CPAL queue and status
//! messages are delivered through a callback.

use std::ffi::{CStr, CString};
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use log::{debug, info, warn};

use super::bindings as sys;
use super::find::Source;
use super::loader::NdiRuntime;
use crate::audio::AudioHandle;
use crate::video::{Frame, PixelFormat};

pub type EventSink = Arc<dyn Fn(ReceiverEvent) + Send + Sync>;

#[derive(Clone, Debug)]
pub enum ReceiverEvent {
    Connected {
        source: String,
    },
    Disconnected {
        reason: String,
    },
    VideoFormat {
        width: usize,
        height: usize,
        format: PixelFormat,
        fps: f32,
    },
    AudioFormat {
        sample_rate: u32,
        channels: u16,
    },
    FrameReady,
    Metadata(String),
    ConnectionState {
        has_connection: bool,
        connections: i32,
    },
    Stats(ReceiverStats),
    Error(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ReceiverStats {
    pub video_frames: i64,
    pub audio_frames: i64,
    pub dropped_video: i64,
    pub queue_video: i32,
    pub queue_audio: i32,
    pub connections: i32,
    /// Decoded video + audio payload bytes copied out of the NDI receiver.
    pub total_bytes: u64,
    /// Decoded payload rate over the last statistics interval, in Mbit/s.
    pub data_rate_mbps: f32,
}

#[derive(Clone, Debug)]
pub struct ReceiverConfig {
    /// `NDIlib_recv_color_format_*` value.
    pub color_format: u32,
    /// `NDIlib_recv_bandwidth_*` value.
    pub bandwidth: i32,
    pub allow_video_fields: bool,
    /// Receiver name shown to the sender/network.
    pub receiver_name: Option<String>,
    /// Send program tally to the source while viewing.
    pub tally: bool,
    pub audio: Option<AudioHandle>,
}

impl Default for ReceiverConfig {
    fn default() -> Self {
        Self {
            color_format: sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_fastest,
            bandwidth: sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_highest,
            allow_video_fields: false,
            receiver_name: None,
            tally: true,
            audio: None,
        }
    }
}

/// Handle to a running receiver thread.
pub struct ReceiverHandle {
    latest: Arc<Mutex<Option<Frame>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub source_name: String,
}

impl ReceiverHandle {
    pub fn take_frame(&self) -> Option<Frame> {
        match self.latest.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        }
    }

    pub fn has_frame(&self) -> bool {
        self.latest.lock().map(|s| s.is_some()).unwrap_or(false)
    }
}

impl Drop for ReceiverHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start receiving `source` on a background thread.
///
/// Receiver creation is retried if it fails, and NDI itself reconnects when a
/// source disappears and later returns.
pub fn spawn(
    runtime: Arc<NdiRuntime>,
    source: Source,
    config: ReceiverConfig,
    sink: EventSink,
) -> Result<ReceiverHandle> {
    let source_name = CString::new(source.name.clone())
        .with_context(|| format!("source name contains a NUL byte: {:?}", source.name))?;
    let source_url = source
        .url
        .as_deref()
        .map(CString::new)
        .transpose()
        .context("source URL contains a NUL byte")?;
    let receiver_name = config
        .receiver_name
        .as_deref()
        .map(CString::new)
        .transpose()
        .context("receiver name contains a NUL byte")?;

    let latest = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let thread_latest = Arc::clone(&latest);
    let thread_stop = Arc::clone(&stop);
    let name_for_event = source.name.clone();

    let thread = thread::Builder::new()
        .name("ndi-receiver".into())
        .spawn(move || {
            receiver_loop(
                runtime,
                source_name,
                source_url,
                receiver_name,
                config,
                sink,
                thread_latest,
                thread_stop,
                name_for_event,
            );
        })
        .context("spawning receiver thread")?;

    Ok(ReceiverHandle {
        latest,
        stop,
        thread: Some(thread),
        source_name: source.name,
    })
}

#[allow(clippy::too_many_arguments)]
fn receiver_loop(
    runtime: Arc<NdiRuntime>,
    source_name: CString,
    source_url: Option<CString>,
    receiver_name: Option<CString>,
    config: ReceiverConfig,
    sink: EventSink,
    latest: Arc<Mutex<Option<Frame>>>,
    stop: Arc<AtomicBool>,
    display_name: String,
) {
    while !stop.load(Ordering::Relaxed) {
        let api = runtime.api();
        let Some(create) = api.recv_create_v3 else {
            sink(ReceiverEvent::Error(
                "runtime has no recv_create_v3 entry".into(),
            ));
            return;
        };

        let settings = sys::NDIlib_recv_create_v3_t {
            source_to_connect_to: sys::NDIlib_source_t {
                p_ndi_name: source_name.as_ptr(),
                p_url_address: source_url
                    .as_ref()
                    .map_or(std::ptr::null(), |url| url.as_ptr()),
            },
            color_format: config.color_format,
            bandwidth: config.bandwidth,
            allow_video_fields: config.allow_video_fields,
            p_ndi_recv_name: receiver_name
                .as_ref()
                .map_or(std::ptr::null(), |n| n.as_ptr()),
        };

        // SAFETY: settings and all pointers it references stay alive for the
        // duration of the call. NDI either returns a valid instance or null.
        let instance = unsafe { create(&settings) };
        if instance.is_null() {
            sink(ReceiverEvent::Disconnected {
                reason: "NDIlib_recv_create_v3() returned null".into(),
            });
            sleep_interruptible(&stop, Duration::from_secs(2));
            continue;
        }

        sink(ReceiverEvent::Connected {
            source: display_name.clone(),
        });
        info!("receiving from {display_name}");

        if config.tally {
            set_tally(runtime.api(), instance, true);
        }

        run_capture(runtime.as_ref(), instance, &config, &sink, &latest, &stop);

        if config.tally {
            set_tally(runtime.api(), instance, false);
        }
        if let Some(destroy) = runtime.api().recv_destroy {
            // SAFETY: instance is valid, owned by this thread, destroyed once.
            unsafe { destroy(instance) };
        }

        if !stop.load(Ordering::Relaxed) {
            warn!("receiver stopped; retrying in 1 second");
            sink(ReceiverEvent::Disconnected {
                reason: "receiver stopped".into(),
            });
            sleep_interruptible(&stop, Duration::from_secs(1));
        }
    }
}

fn set_tally(api: &sys::NDIlib_v6_3, instance: sys::NDIlib_recv_instance_t, on: bool) {
    if let Some(set_tally) = api.recv_set_tally {
        let tally = sys::NDIlib_tally_t {
            on_program: on,
            on_preview: false,
        };
        // SAFETY: instance is valid; tally is a plain struct.
        unsafe {
            set_tally(instance, &tally);
        }
    }
}

fn run_capture(
    runtime: &NdiRuntime,
    instance: sys::NDIlib_recv_instance_t,
    config: &ReceiverConfig,
    sink: &EventSink,
    latest: &Arc<Mutex<Option<Frame>>>,
    stop: &Arc<AtomicBool>,
) {
    let api = runtime.api();
    let Some(capture) = api.recv_capture_v3 else {
        sink(ReceiverEvent::Error(
            "runtime has no recv_capture_v3 entry (NDI 5+ required)".into(),
        ));
        return;
    };

    let mut video = sys::NDIlib_video_frame_v2_t::default();
    let mut audio = sys::NDIlib_audio_frame_v3_t::default();
    let mut metadata = sys::NDIlib_metadata_frame_t::default();

    let mut last_stats = Instant::now();
    let mut last_rate_time = Instant::now();
    let mut last_rate_bytes: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut data_rate_mbps: f32 = 0.0;
    let mut last_connection: Option<bool> = None;
    let mut logged_format: Option<(usize, usize, PixelFormat)> = None;
    let mut logged_audio: Option<(u32, u16)> = None;
    let mut warned_format = false;
    let want_audio = config.audio.is_some();

    while !stop.load(Ordering::Relaxed) {
        // Passing a null audio pointer tells NDI not to capture audio at all,
        // which saves work when `--no-audio` is used.
        let audio_ptr = if want_audio {
            &mut audio as *mut sys::NDIlib_audio_frame_v3_t
        } else {
            std::ptr::null_mut()
        };

        // SAFETY: instance is valid; out-pointers point at stack structs or
        // are null, which the NDI API explicitly allows.
        let frame_type = unsafe { capture(instance, &mut video, audio_ptr, &mut metadata, 100) };

        match frame_type {
            sys::NDIlib_frame_type_e_NDIlib_frame_type_video => {
                if let Some(frame) = copy_video(&video) {
                    total_bytes = total_bytes.saturating_add(frame.data.len() as u64);
                    let format_key = (frame.width, frame.height, frame.format);
                    if logged_format != Some(format_key) {
                        logged_format = Some(format_key);
                        info!(
                            "video: {}x{} {} @ {:.2} fps (stride {})",
                            frame.width,
                            frame.height,
                            frame.format.name(),
                            frame.fps(),
                            frame.stride
                        );
                        sink(ReceiverEvent::VideoFormat {
                            width: frame.width,
                            height: frame.height,
                            format: frame.format,
                            fps: frame.fps(),
                        });
                    }
                    match latest.lock() {
                        Ok(mut slot) => *slot = Some(frame),
                        Err(poisoned) => *poisoned.into_inner() = Some(frame),
                    }
                    sink(ReceiverEvent::FrameReady);
                } else if !warned_format {
                    warned_format = true;
                    sink(ReceiverEvent::Error(format!(
                        "unsupported video format FourCC 0x{:08x}",
                        video.FourCC
                    )));
                }
                // The decoded frame buffer is owned by the receiver and must
                // be returned after copying, otherwise every frame leaks.
                if let Some(free) = api.recv_free_video_v2 {
                    // SAFETY: `video` was returned by the capture call above.
                    unsafe { free(instance, &video) };
                }
            }
            sys::NDIlib_frame_type_e_NDIlib_frame_type_audio => {
                let rate = audio.sample_rate.max(0) as u32;
                let channels = audio.no_channels.max(0) as u16;
                let audio_stride = audio.channel_stride_in_bytes.max(0) as u64;
                total_bytes =
                    total_bytes.saturating_add(audio_stride.saturating_mul(channels as u64));
                let key = (rate, channels);
                if logged_audio != Some(key) && rate > 0 && channels > 0 {
                    logged_audio = Some(key);
                    info!("audio: {rate} Hz, {channels} ch");
                    sink(ReceiverEvent::AudioFormat {
                        sample_rate: rate,
                        channels,
                    });
                }
                if let Some(handle) = &config.audio {
                    copy_audio(&audio, handle);
                }
                if want_audio {
                    if let Some(free) = api.recv_free_audio_v3 {
                        // SAFETY: `audio` was returned by the capture call above.
                        unsafe { free(instance, &audio) };
                    }
                }
            }
            sys::NDIlib_frame_type_e_NDIlib_frame_type_metadata => {
                if let Some(text) = copy_metadata(&metadata) {
                    debug!("metadata: {text}");
                    sink(ReceiverEvent::Metadata(text));
                }
                if let Some(free) = api.recv_free_metadata {
                    // SAFETY: `metadata` was returned by the capture call above.
                    unsafe { free(instance, &metadata) };
                }
            }
            sys::NDIlib_frame_type_e_NDIlib_frame_type_status_change
            | sys::NDIlib_frame_type_e_NDIlib_frame_type_source_change => {
                sink(ReceiverEvent::Metadata(
                    "source settings changed".to_string(),
                ));
            }
            sys::NDIlib_frame_type_e_NDIlib_frame_type_error => {
                sink(ReceiverEvent::Error("NDI reported a receive error".into()));
                break;
            }
            _ => {}
        }

        if last_stats.elapsed() >= Duration::from_secs(1) {
            let now = Instant::now();
            let elapsed = (now - last_rate_time).as_secs_f64();
            if elapsed > 0.2 {
                data_rate_mbps =
                    ((total_bytes - last_rate_bytes) as f64 * 8.0 / elapsed / 1_000_000.0) as f32;
                last_rate_bytes = total_bytes;
                last_rate_time = now;
            }
            last_stats = now;

            let mut stats = read_stats(api, instance);
            stats.total_bytes = total_bytes;
            stats.data_rate_mbps = data_rate_mbps;
            if last_connection != Some(stats.connections > 0) {
                last_connection = Some(stats.connections > 0);
                sink(ReceiverEvent::ConnectionState {
                    has_connection: stats.connections > 0,
                    connections: stats.connections,
                });
            }
            sink(ReceiverEvent::Stats(stats));
        }
    }
}

fn read_stats(api: &sys::NDIlib_v6_3, instance: sys::NDIlib_recv_instance_t) -> ReceiverStats {
    let mut stats = ReceiverStats::default();

    if let Some(get_performance) = api.recv_get_performance {
        let mut total = sys::NDIlib_recv_performance_t::default();
        let mut dropped = sys::NDIlib_recv_performance_t::default();
        // SAFETY: instance is valid; both out-pointers are valid.
        unsafe {
            get_performance(instance, &mut total, &mut dropped);
        }
        stats.video_frames = total.video_frames;
        stats.audio_frames = total.audio_frames;
        stats.dropped_video = dropped.video_frames;
    }

    if let Some(get_queue) = api.recv_get_queue {
        let mut queue = sys::NDIlib_recv_queue_t::default();
        // SAFETY: instance is valid; out-pointer is valid.
        unsafe {
            get_queue(instance, &mut queue);
        }
        stats.queue_video = queue.video_frames;
        stats.queue_audio = queue.audio_frames;
    }

    if let Some(get_no_connections) = api.recv_get_no_connections {
        // SAFETY: instance is valid.
        stats.connections = unsafe { get_no_connections(instance) };
    }

    stats
}

fn copy_video(raw: &sys::NDIlib_video_frame_v2_t) -> Option<Frame> {
    if raw.p_data.is_null() || raw.xres <= 0 || raw.yres <= 0 {
        return None;
    }
    let width = raw.xres as usize;
    let height = raw.yres as usize;
    let format = PixelFormat::from_fourcc(raw.FourCC);
    let stride = raw.line_stride_in_bytes.max(0) as usize;
    let stride = if stride == 0 {
        default_stride(format, width)?
    } else {
        stride
    };
    let size = format.buffer_size(stride, height)?;

    // SAFETY: NDI guarantees p_data points at `size` readable bytes for the
    // duration of this frame. We copy before the next capture call.
    let data = unsafe { slice::from_raw_parts(raw.p_data, size) }.to_vec();

    let metadata = if raw.p_metadata.is_null() {
        None
    } else {
        // SAFETY: NDI metadata is a NUL-terminated UTF-8 string.
        Some(
            unsafe { CStr::from_ptr(raw.p_metadata) }
                .to_string_lossy()
                .into_owned(),
        )
    };

    Some(Frame {
        width,
        height,
        format,
        stride,
        data,
        fps_n: raw.frame_rate_N.max(0) as u32,
        fps_d: raw.frame_rate_D.max(0) as u32,
        aspect: raw.picture_aspect_ratio,
        timestamp: raw.timestamp,
        metadata,
        received: Instant::now(),
    })
}

fn default_stride(format: PixelFormat, width: usize) -> Option<usize> {
    Some(match format {
        PixelFormat::Uyvy | PixelFormat::Uyva => width * 2,
        PixelFormat::P216 | PixelFormat::Pa16 => width * 4,
        PixelFormat::Yv12 | PixelFormat::I420 | PixelFormat::Nv12 => width,
        PixelFormat::Bgra | PixelFormat::Bgrx | PixelFormat::Rgba | PixelFormat::Rgbx => width * 4,
        PixelFormat::Unknown(_) => return None,
    })
}

fn copy_audio(raw: &sys::NDIlib_audio_frame_v3_t, handle: &AudioHandle) {
    if raw.p_data.is_null() || raw.no_channels <= 0 || raw.no_samples <= 0 {
        return;
    }
    let channels = raw.no_channels as usize;
    let samples = raw.no_samples as usize;
    let stride = raw.channel_stride_in_bytes.max(0) as usize;
    if stride < samples * 4 {
        return;
    }
    if raw.FourCC != sys::NDIlib_FourCC_audio_type_e_NDIlib_FourCC_audio_type_FLTP {
        return;
    }

    // SAFETY: NDI guarantees the planar buffer is `channels * stride` bytes.
    let bytes = unsafe { slice::from_raw_parts(raw.p_data, channels * stride) };
    let mut planar = Vec::with_capacity(channels * samples);
    for channel in 0..channels {
        let base = channel * stride;
        for sample in 0..samples {
            let offset = base + sample * 4;
            planar.push(f32::from_ne_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]));
        }
    }

    handle.push_planar(raw.sample_rate.max(0) as u32, channels, samples, &planar);
}

fn copy_metadata(raw: &sys::NDIlib_metadata_frame_t) -> Option<String> {
    if raw.p_data.is_null() {
        return None;
    }
    // SAFETY: metadata buffers are NUL-terminated.
    let text = unsafe { CStr::from_ptr(raw.p_data) }
        .to_string_lossy()
        .into_owned();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let start = Instant::now();
    while start.elapsed() < duration {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Validate that the runtime exposes the receiver API we need.
pub fn check_runtime(runtime: &NdiRuntime) -> Result<()> {
    let api = runtime.api();
    if api.recv_create_v3.is_none() {
        bail!("NDI runtime does not provide recv_create_v3 (NDI 5 or newer required)");
    }
    if api.recv_capture_v3.is_none() {
        bail!("NDI runtime does not provide recv_capture_v3 (NDI 5 or newer required)");
    }
    Ok(())
}
