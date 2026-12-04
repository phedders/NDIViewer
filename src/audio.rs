//! NDI audio playback through CPAL.
//!
//! NDI 5/6 receivers deliver planar `f32` audio (`FLTP`) at the source's sample
//! rate. We mix it to the output device's channel count, linearly resample to
//! the device rate and push it through a small lock-protected ring buffer. The
//! buffer is deliberately short (a few hundred milliseconds) so that audio
//! stays in sync with video.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample, StreamConfig};
use log::info;

/// How much decoded audio we allow to queue before dropping the oldest samples.
const MAX_BUFFER_SECONDS: f32 = 0.5;

/// Thread-safe producer side of the audio output.
#[derive(Clone)]
pub struct AudioHandle {
    inner: Arc<Mutex<Queue>>,
}

impl std::fmt::Debug for AudioHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioHandle").finish_non_exhaustive()
    }
}

impl AudioHandle {
    /// Push one planar float audio frame (`data` is channel-major:
    /// `[ch0 samples..., ch1 samples..., ...]`).
    pub fn push_planar(&self, rate: u32, channels: usize, samples: usize, data: &[f32]) {
        if rate == 0 || channels == 0 || samples == 0 || data.len() < channels * samples {
            return;
        }
        let mut queue = match self.inner.lock() {
            Ok(queue) => queue,
            Err(poisoned) => poisoned.into_inner(),
        };
        queue.push_planar(rate, channels, samples, data);
    }

    pub fn set_muted(&self, muted: bool) {
        if let Ok(mut q) = self.inner.lock() {
            q.muted = muted;
        }
    }

    pub fn toggle_mute(&self) -> bool {
        match self.inner.lock() {
            Ok(mut q) => {
                q.muted = !q.muted;
                q.muted
            }
            Err(_) => false,
        }
    }

    pub fn is_muted(&self) -> bool {
        self.inner.lock().map(|q| q.muted).unwrap_or(false)
    }

    /// Adjust volume by `delta_db`, clamped to [-60, +24] dB.
    pub fn adjust_gain_db(&self, delta_db: f32) -> f32 {
        match self.inner.lock() {
            Ok(mut q) => {
                q.gain_db = (q.gain_db + delta_db).clamp(-60.0, 24.0);
                q.gain = db_to_linear(q.gain_db);
                q.gain_db
            }
            Err(_) => 0.0,
        }
    }

    pub fn gain_db(&self) -> f32 {
        self.inner.lock().map(|q| q.gain_db).unwrap_or(0.0)
    }

    /// Buffered audio in milliseconds.
    pub fn latency_ms(&self) -> f32 {
        match self.inner.lock() {
            Ok(q) => q.latency_ms(),
            Err(_) => 0.0,
        }
    }

    pub fn take_counters(&self) -> (u64, u64) {
        match self.inner.lock() {
            Ok(mut q) => (
                std::mem::take(&mut q.underruns),
                std::mem::take(&mut q.dropped),
            ),
            Err(_) => (0, 0),
        }
    }
}

/// A running audio output stream.
pub struct AudioSink {
    _stream: cpal::Stream,
    handle: AudioHandle,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioSink {
    pub fn open(device_name: Option<&str>, gain_db: f32) -> Result<Self> {
        let host = cpal::default_host();
        let device = select_device(&host, device_name)?;
        let name = device.name().unwrap_or_else(|_| "unknown".to_string());

        let supported = device
            .default_output_config()
            .or_else(|_| first_output_config(&device))
            .with_context(|| format!("no usable output configuration for {name}"))?;

        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let sample_rate = config.sample_rate.0;
        let channels = config.channels;

        let queue = Arc::new(Mutex::new(Queue::new(
            sample_rate,
            channels as usize,
            gain_db.clamp(-60.0, 24.0),
        )));
        let handle = AudioHandle {
            inner: Arc::clone(&queue),
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => build_stream::<f32>(&device, &config, queue)?,
            cpal::SampleFormat::I16 => build_stream::<i16>(&device, &config, queue)?,
            cpal::SampleFormat::U16 => build_stream::<u16>(&device, &config, queue)?,
            cpal::SampleFormat::I32 => build_stream::<i32>(&device, &config, queue)?,
            cpal::SampleFormat::F64 => build_stream::<f64>(&device, &config, queue)?,
            other => bail!("unsupported output sample format {other:?}"),
        };

        // Keep the error callback alive for the lifetime of the stream.
        stream.play().context("starting audio output stream")?;

        info!(
            "audio output: {name} ({} Hz, {} ch, {:?})",
            sample_rate, channels, sample_format
        );

        Ok(Self {
            _stream: stream,
            handle,
            device_name: name,
            sample_rate,
            channels,
        })
    }

    pub fn handle(&self) -> AudioHandle {
        self.handle.clone()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    queue: Arc<Mutex<Queue>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
                let mut queue = match queue.lock() {
                    Ok(queue) => queue,
                    Err(poisoned) => poisoned.into_inner(),
                };
                for sample in data.iter_mut() {
                    *sample = T::from_sample(queue.next_sample());
                }
            },
            |err| log::error!("audio output error: {err}"),
            None,
        )
        .context("creating audio output stream")?;
    Ok(stream)
}

fn select_device(host: &cpal::Host, needle: Option<&str>) -> Result<cpal::Device> {
    if let Some(needle) = needle {
        let needle_lower = needle.to_ascii_lowercase();
        let devices = host
            .output_devices()
            .context("enumerating audio output devices")?;
        let mut available = Vec::new();
        for device in devices {
            let name = device.name().unwrap_or_default();
            if name.to_ascii_lowercase().contains(&needle_lower) {
                return Ok(device);
            }
            available.push(name);
        }
        bail!(
            "no audio output device matches {needle:?}. Available: {}",
            if available.is_empty() {
                "(none)".to_string()
            } else {
                available.join(", ")
            }
        );
    }

    host.default_output_device()
        .ok_or_else(|| anyhow!("no default audio output device (use --no-audio to disable audio)"))
}

fn first_output_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig> {
    let mut configs = device
        .supported_output_configs()
        .context("querying audio output configurations")?;
    match configs.next() {
        Some(config) => Ok(config.with_max_sample_rate()),
        None => bail!("device reports no output configurations"),
    }
}

#[inline]
fn db_to_linear(db: f32) -> f32 {
    if db <= -60.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// Mixing, resampling and jitter buffer shared with the audio callback.
struct Queue {
    ring: VecDeque<f32>,
    target_rate: u32,
    target_channels: usize,
    gain_db: f32,
    gain: f32,
    muted: bool,
    /// Fractional source sample position carried between NDI audio frames.
    pos: f64,
    underruns: u64,
    dropped: u64,
}

impl Queue {
    fn new(target_rate: u32, target_channels: usize, gain_db: f32) -> Self {
        Self {
            ring: VecDeque::new(),
            target_rate,
            target_channels: target_channels.max(1),
            gain_db,
            gain: db_to_linear(gain_db),
            muted: false,
            pos: 0.0,
            underruns: 0,
            dropped: 0,
        }
    }

    fn latency_ms(&self) -> f32 {
        if self.target_rate == 0 || self.target_channels == 0 {
            return 0.0;
        }
        self.ring.len() as f32 * 1000.0 / (self.target_rate as f32 * self.target_channels as f32)
    }

    #[inline]
    fn next_sample(&mut self) -> f32 {
        match self.ring.pop_front() {
            Some(sample) if !self.muted => sample,
            Some(_) => 0.0,
            None => {
                self.underruns = self.underruns.saturating_add(1);
                0.0
            }
        }
    }

    fn push_planar(&mut self, rate: u32, channels: usize, samples: usize, data: &[f32]) {
        let tch = self.target_channels;

        // 1. Mix to the output channel layout.
        let mut interleaved = Vec::with_capacity(samples * tch);
        if tch == 1 && channels > 1 {
            let inv = 1.0 / channels as f32;
            for i in 0..samples {
                let mut sum = 0.0;
                for c in 0..channels {
                    sum += data[c * samples + i];
                }
                interleaved.push(sum * inv);
            }
        } else {
            for i in 0..samples {
                for c in 0..tch {
                    let value = if channels == 1 {
                        data[i]
                    } else if c < channels {
                        data[c * samples + i]
                    } else {
                        // More outputs than inputs: duplicate the last source channel.
                        data[(channels - 1) * samples + i]
                    };
                    interleaved.push(value);
                }
            }
        }

        // 2. Resample to the output rate (linear interpolation).
        let gain = self.gain;
        if rate == self.target_rate {
            self.ring.reserve(samples * tch);
            for sample in interleaved {
                self.ring.push_back(sample * gain);
            }
            self.pos = 0.0;
        } else {
            let step = rate as f64 / self.target_rate as f64;
            let n = samples as f64;
            let mut pos = self.pos;
            self.ring
                .reserve(((samples as f64 / step).ceil() as usize + 2) * tch);
            while pos < n {
                let index = pos.floor() as usize;
                let frac = (pos - index as f64) as f32;
                let next = (index + 1).min(samples - 1);
                for c in 0..tch {
                    let a = interleaved[index * tch + c];
                    let b = interleaved[next * tch + c];
                    self.ring.push_back((a + (b - a) * frac) * gain);
                }
                pos += step;
            }
            self.pos = pos - n;
        }

        // 3. Bound latency. Drop the oldest audio if the producer runs ahead.
        let max_samples =
            (self.target_rate as f32 * self.target_channels as f32 * MAX_BUFFER_SECONDS) as usize;
        if self.ring.len() > max_samples {
            let excess = self.ring.len() - max_samples;
            self.ring.drain(..excess);
            self.dropped = self.dropped.saturating_add(excess as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_when_rates_match() {
        let mut q = Queue::new(48_000, 2, 0.0);
        let data = vec![0.5, 0.25, 0.5, 0.25]; // ch0: .5,.25  ch1: .5,.25
        q.push_planar(48_000, 2, 2, &data);
        assert_eq!(q.ring.len(), 4);
        assert!((q.next_sample() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn mono_is_duplicated_to_stereo() {
        let mut q = Queue::new(48_000, 2, 0.0);
        q.push_planar(48_000, 1, 2, &[0.1, 0.2]);
        assert_eq!(q.ring.len(), 4);
        assert!((q.next_sample() - 0.1).abs() < 1e-6);
        assert!((q.next_sample() - 0.1).abs() < 1e-6);
        assert!((q.next_sample() - 0.2).abs() < 1e-6);
    }

    #[test]
    fn downmixes_stereo_to_mono() {
        let mut q = Queue::new(48_000, 1, 0.0);
        q.push_planar(48_000, 2, 2, &[0.4, 0.2, 0.4, 0.2]);
        assert_eq!(q.ring.len(), 2);
        assert!((q.next_sample() - 0.4).abs() < 1e-6);
    }

    #[test]
    fn resampling_produces_expected_count() {
        let mut q = Queue::new(48_000, 1, 0.0);
        // 44100 -> 48000 for 441 samples should yield ~480 samples.
        q.push_planar(44_100, 1, 441, &vec![0.0; 441]);
        assert!(
            (q.ring.len() as i32 - 480).abs() <= 2,
            "len={}",
            q.ring.len()
        );
    }

    #[test]
    fn buffer_is_bounded() {
        let mut q = Queue::new(48_000, 2, 0.0);
        let data = vec![0.0; 48_000 * 2];
        for _ in 0..4 {
            q.push_planar(48_000, 2, 48_000, &data);
        }
        assert!(q.latency_ms() <= MAX_BUFFER_SECONDS * 1000.0 + 1.0);
        assert!(q.dropped > 0);
    }
}
