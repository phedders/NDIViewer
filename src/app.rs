//! The winit/softbuffer viewer application.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use log::{debug, info, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{
    ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle,
};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::audio::{AudioHandle, AudioSink};
use crate::cli::Args;
use crate::hud;
use crate::ndi::bindings as sys;
use crate::ndi::find::{DiscoveryOptions, Finder, Source};
use crate::ndi::loader::NdiRuntime;
use crate::ndi::recv::{self, ReceiverConfig, ReceiverEvent, ReceiverHandle, ReceiverStats};
use crate::render::{self, ScaleFilter};
use crate::scan::{self, ScanProgress, ScanResult};
use crate::transport::TransportMonitor;
use crate::video::{ColorSpace, ConvertOptions, Frame, PixelFormat};

#[derive(Debug)]
pub enum UserEvent {
    Sources(Vec<Source>),
    FrameReady,
    Receiver(ReceiverEvent),
    DiscoveryError(String),
    ScanProgress(u64, ScanProgress),
    ScanDone(u64, ScanResult),
}

pub fn run(
    runtime: Arc<NdiRuntime>,
    args: Args,
    transport: Option<Arc<TransportMonitor>>,
) -> Result<()> {
    recv::check_runtime(&runtime)?;

    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .context("creating the window event loop")?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = ViewerApp::new(runtime, args, proxy, transport);
    event_loop
        .run_app(&mut app)
        .context("running the window event loop")?;
    Ok(())
}

#[derive(Clone, Default)]
struct StreamInfo {
    width: usize,
    height: usize,
    format: PixelFormat,
    fps: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolutionChoice {
    Source,
    LowBandwidth,
    Display1080,
    Display720,
    Display540,
    Display360,
}

impl ResolutionChoice {
    const ALL: [Self; 6] = [
        Self::Source,
        Self::LowBandwidth,
        Self::Display1080,
        Self::Display720,
        Self::Display540,
        Self::Display360,
    ];

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|choice| *choice == self)
            .unwrap_or(0)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Source => "Source / native",
            Self::LowBandwidth => "NDI low bandwidth (proxy)",
            Self::Display1080 => "Display 1920x1080",
            Self::Display720 => "Display 1280x720",
            Self::Display540 => "Display 960x540",
            Self::Display360 => "Display 640x360",
        }
    }

    fn cap(self) -> Option<(u32, u32)> {
        match self {
            Self::Source | Self::LowBandwidth => None,
            Self::Display1080 => Some((1920, 1080)),
            Self::Display720 => Some((1280, 720)),
            Self::Display540 => Some((960, 540)),
            Self::Display360 => Some((640, 360)),
        }
    }
}

#[derive(Debug)]
enum ScanUi {
    Hidden,
    Prompt {
        networks: Vec<scan::Network>,
    },
    Running {
        progress: ScanProgress,
        total: usize,
    },
    Result {
        result: ScanResult,
        note: Vec<String>,
    },
    Error {
        message: String,
    },
}

impl ScanUi {
    fn is_visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }
}

#[derive(Clone, Copy)]
struct AudioInfo {
    rate: u32,
    channels: u16,
}

#[derive(Clone, Default)]
struct Status {
    source: Option<String>,
    connected: bool,
    stream: Option<StreamInfo>,
    audio: Option<AudioInfo>,
    message: Option<String>,
    error: Option<String>,
}

struct FpsMeter {
    window_start: Instant,
    frames: u32,
    fps: f32,
}

impl FpsMeter {
    fn new() -> Self {
        Self {
            window_start: Instant::now(),
            frames: 0,
            fps: 0.0,
        }
    }

    fn tick(&mut self) {
        self.frames += 1;
        let elapsed = self.window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.fps = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.window_start = Instant::now();
        }
    }
}

struct DiscoveryHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for DiscoveryHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn spawn_discovery(
    runtime: Arc<NdiRuntime>,
    options: DiscoveryOptions,
    proxy: EventLoopProxy<UserEvent>,
) -> DiscoveryHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);

    let join = thread::Builder::new()
        .name("ndi-discovery".into())
        .spawn(move || {
            let finder = match Finder::new(runtime, &options) {
                Ok(finder) => finder,
                Err(err) => {
                    let _ = proxy.send_event(UserEvent::DiscoveryError(format!("{err:#}")));
                    return;
                }
            };

            let mut last_names: Vec<String> = Vec::new();
            while !thread_stop.load(Ordering::Relaxed) {
                finder.wait_for_sources(500);
                let sources = finder.sources();
                let names: Vec<String> = sources.iter().map(|s| s.name.clone()).collect();
                if names != last_names {
                    last_names = names;
                    if proxy.send_event(UserEvent::Sources(sources)).is_err() {
                        break;
                    }
                }
            }
        })
        .ok();

    DiscoveryHandle { stop, join }
}

struct ViewerApp {
    runtime: Arc<NdiRuntime>,
    args: Args,
    proxy: EventLoopProxy<UserEvent>,
    transport: Option<Arc<TransportMonitor>>,

    // Graphics: surface is declared before window/context so it is dropped first.
    surface: Option<softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>>,
    window: Option<Arc<Window>>,
    context: Option<softbuffer::Context<OwnedDisplayHandle>>,
    size: (u32, u32),
    scale_filter: ScaleFilter,
    convert: ConvertOptions,

    sources: Vec<Source>,
    selected: Option<String>,
    pending_source: Option<String>,
    auto_connect_done: bool,
    receiver: Option<ReceiverHandle>,
    discovery: Option<DiscoveryHandle>,

    current_frame: Option<Frame>,
    frame_rgb: Vec<u32>,
    frame_rgb_valid: bool,
    scratch: Vec<u32>,

    audio: Option<AudioSink>,
    audio_handle: Option<AudioHandle>,
    muted: bool,

    status: Status,
    stats: ReceiverStats,
    received_fps: FpsMeter,
    last_frame_at: Option<Instant>,
    last_input_at: Instant,
    cursor_hidden: bool,
    modifiers: ModifiersState,

    hud_visible: bool,
    fullscreen: bool,
    initial_fullscreen_applied: bool,
    menu_open: bool,
    menu_index: usize,
    menu_scroll: usize,
    menu_wheel_accum: f32,
    cursor_pos: (f64, f64),
    scan_ui: ScanUi,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_generation: u64,
    scan_extra_ips: Vec<String>,
    current_source: Option<Source>,
    bandwidth_fallback: bool,
    receiver_started_at: Option<Instant>,
    resolution_menu_open: bool,
    resolution_index: usize,
    resolution_choice: ResolutionChoice,
    resolution_cap: Option<(u32, u32)>,
    output_frame: Vec<u32>,
}

impl ViewerApp {
    fn new(
        runtime: Arc<NdiRuntime>,
        args: Args,
        proxy: EventLoopProxy<UserEvent>,
        transport: Option<Arc<TransportMonitor>>,
    ) -> Self {
        let (width, height) = args.parse_window_size();
        let convert = ConvertOptions {
            color_space: if args.bt709 {
                ColorSpace::Bt709
            } else if args.bt601 {
                ColorSpace::Bt601
            } else {
                ColorSpace::Auto
            },
            full_range: args.full_range,
        };
        let pending_source = args.source.clone();
        let hud_visible = args.hud && !args.no_hud;

        Self {
            runtime,
            scale_filter: args.scale_filter(),
            convert,
            args,
            proxy,
            transport,
            surface: None,
            window: None,
            context: None,
            size: (width, height),
            sources: Vec::new(),
            selected: None,
            pending_source,
            auto_connect_done: false,
            receiver: None,
            discovery: None,
            current_frame: None,
            frame_rgb: Vec::new(),
            frame_rgb_valid: false,
            scratch: Vec::new(),
            audio: None,
            audio_handle: None,
            muted: false,
            status: Status::default(),
            stats: ReceiverStats::default(),
            received_fps: FpsMeter::new(),
            last_frame_at: None,
            last_input_at: Instant::now(),
            cursor_hidden: false,
            modifiers: ModifiersState::empty(),
            hud_visible,
            fullscreen: false,
            initial_fullscreen_applied: false,
            menu_open: false,
            menu_index: 0,
            menu_scroll: 0,
            menu_wheel_accum: 0.0,
            cursor_pos: (0.0, 0.0),
            scan_ui: ScanUi::Hidden,
            scan_cancel: None,
            scan_generation: 0,
            scan_extra_ips: Vec::new(),
            current_source: None,
            bandwidth_fallback: false,
            receiver_started_at: None,
            resolution_menu_open: false,
            resolution_index: 0,
            resolution_choice: ResolutionChoice::Source,
            resolution_cap: None,
            output_frame: Vec::new(),
        }
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn update_title(&self) {
        let Some(window) = &self.window else {
            return;
        };
        let source = self
            .status
            .source
            .as_deref()
            .or(self.selected.as_deref())
            .unwrap_or("ndi-viewer");
        let stream = match &self.status.stream {
            Some(stream) => format!(
                " — {}x{} {} @ {:.2} fps",
                stream.width,
                stream.height,
                stream.format.name(),
                stream.fps
            ),
            None => String::new(),
        };
        let state = if let Some(error) = &self.status.error {
            format!(" — {error}")
        } else if self.status.connected {
            if self.bandwidth_fallback {
                " — low bandwidth".to_string()
            } else {
                String::new()
            }
        } else if let Some(message) = &self.status.message {
            format!(" — {message}")
        } else {
            " — searching".to_string()
        };
        window.set_title(&format!("{source}{stream}{state} — ndi-viewer"));
    }

    fn resize_surface(&mut self) {
        let (Some(width), Some(height)) =
            (NonZeroU32::new(self.size.0), NonZeroU32::new(self.size.1))
        else {
            return;
        };
        if let Some(surface) = &mut self.surface {
            if let Err(err) = surface.resize(width, height) {
                warn!("resizing surface failed: {err}");
            }
        }
    }

    fn connect(&mut self, source: Source) {
        let bandwidth = self.args.bandwidth.to_ndi();
        self.bandwidth_fallback =
            bandwidth == sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_lowest;
        self.connect_internal(source, bandwidth);
    }

    fn connect_low_bandwidth(&mut self, source: Source) {
        self.bandwidth_fallback = true;
        self.connect_internal(
            source,
            sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_lowest,
        );
    }

    fn connect_internal(&mut self, source: Source, bandwidth: i32) {
        self.menu_open = false;
        self.disconnect();
        self.current_source = Some(source.clone());
        self.receiver_started_at = Some(Instant::now());

        let config = ReceiverConfig {
            color_format: self.args.color_format.to_ndi(),
            bandwidth,
            allow_video_fields: false,
            receiver_name: Some("ndi-viewer".to_string()),
            tally: !self.args.no_tally,
            audio: self.audio_handle.clone(),
        };

        let proxy = self.proxy.clone();
        let sink: recv::EventSink = Arc::new(move |event| {
            let _ = proxy.send_event(UserEvent::Receiver(event));
        });

        info!(
            "connecting to {}{}",
            source.name,
            if self.bandwidth_fallback {
                " (low-bandwidth fallback)"
            } else {
                ""
            }
        );
        self.status = Status {
            source: Some(source.name.clone()),
            connected: false,
            message: Some(if self.bandwidth_fallback {
                "connecting at low bandwidth".to_string()
            } else {
                "connecting".to_string()
            }),
            ..Status::default()
        };
        self.selected = Some(source.name.clone());
        self.current_frame = None;
        self.frame_rgb_valid = false;
        self.last_frame_at = None;

        match recv::spawn(self.runtime.clone(), source, config, sink) {
            Ok(handle) => self.receiver = Some(handle),
            Err(err) => {
                let message = format!("{err:#}");
                warn!("could not start receiver: {message}");
                self.status.error = Some(message);
            }
        }

        self.update_title();
        self.request_redraw();
    }

    fn try_low_bandwidth_fallback(&mut self, reason: &str) {
        if self.bandwidth_fallback || self.pending_source.is_some() {
            return;
        }
        let Some(source) = self.current_source.clone() else {
            return;
        };
        warn!("{reason}; retrying {} at low bandwidth", source.name);
        self.connect_low_bandwidth(source);
    }

    fn maybe_fallback_on_stall(&mut self) {
        if self.bandwidth_fallback || self.receiver.is_none() || !self.status.connected {
            return;
        }
        let stalled = self
            .last_frame_at
            .map(|instant| instant.elapsed() > Duration::from_secs(5))
            .unwrap_or(false);
        if stalled {
            self.try_low_bandwidth_fallback("video stalled");
        }
    }

    fn maybe_fallback_on_connection_loss(&mut self, was_connected: bool) {
        if self.bandwidth_fallback {
            return;
        }
        let startup_grace_over = self
            .receiver_started_at
            .map(|instant| instant.elapsed() > Duration::from_secs(3))
            .unwrap_or(false);
        if was_connected || startup_grace_over {
            self.try_low_bandwidth_fallback("source connection lost");
        }
    }

    fn disconnect(&mut self) {
        if let Some(receiver) = self.receiver.take() {
            debug!("disconnecting from {}", receiver.source_name);
        }
        self.current_frame = None;
        self.frame_rgb_valid = false;
        self.last_frame_at = None;
        self.status.stream = None;
        self.status.audio = None;
        self.status.connected = false;
        self.stats = ReceiverStats::default();
    }

    fn on_sources(&mut self, sources: Vec<Source>) {
        self.sources = sources;
        if self.menu_open {
            self.clamp_menu();
            self.request_redraw();
        }

        if !self.sources.is_empty() {
            info!(
                "sources: {}",
                self.sources
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            );
        }

        // Resolve a --source substring once discovery knows about the source.
        if let Some(pending) = self.pending_source.clone() {
            if let Some(matched) = self
                .sources
                .iter()
                .find(|source| source.matches(&pending))
                .cloned()
            {
                if self.selected.as_deref() != Some(matched.name.as_str()) {
                    self.pending_source = None;
                    self.connect(matched);
                    return;
                }
                self.pending_source = None;
            }
        }

        if self.receiver.is_none() && self.pending_source.is_none() && !self.auto_connect_done {
            if let Some(first) = self.sources.first().cloned() {
                self.auto_connect_done = true;
                self.connect(first);
                return;
            }
        }

        self.update_title();
        self.request_redraw();
    }

    fn on_receiver_event(&mut self, event: ReceiverEvent) {
        let mut title = true;
        match event {
            ReceiverEvent::Connected { source } => {
                self.status.source = Some(source);
                self.status.connected = true;
                self.status.message = None;
                self.status.error = None;
            }
            ReceiverEvent::Disconnected { reason } => {
                self.status.connected = false;
                self.status.message = Some(reason.clone());
                self.try_low_bandwidth_fallback(&reason);
            }
            ReceiverEvent::VideoFormat {
                width,
                height,
                format,
                fps,
            } => {
                self.status.stream = Some(StreamInfo {
                    width,
                    height,
                    format,
                    fps,
                });
            }
            ReceiverEvent::AudioFormat {
                sample_rate,
                channels,
            } => {
                self.status.audio = Some(AudioInfo {
                    rate: sample_rate,
                    channels,
                });
            }
            ReceiverEvent::FrameReady => {
                self.received_fps.tick();
                self.request_redraw();
                title = false;
            }
            ReceiverEvent::Metadata(text) => {
                debug!("NDI metadata: {text}");
                title = false;
            }
            ReceiverEvent::ConnectionState {
                has_connection,
                connections,
            } => {
                let was_connected = self.status.connected;
                self.status.connected = has_connection;
                if has_connection {
                    self.status.message = None;
                } else {
                    self.status.message = Some("waiting for source".to_string());
                    self.maybe_fallback_on_connection_loss(was_connected);
                }
                self.stats.connections = connections;
            }
            ReceiverEvent::Stats(stats) => {
                self.stats = stats;
            }
            ReceiverEvent::Error(message) => {
                warn!("receiver: {message}");
                self.status.error = Some(message);
            }
        }
        if title {
            self.update_title();
        }
    }

    fn cycle_source(&mut self, delta: isize) {
        if self.sources.is_empty() {
            info!("no NDI sources discovered yet");
            return;
        }
        let current = self
            .selected
            .as_deref()
            .and_then(|name| self.sources.iter().position(|s| s.name == name))
            .unwrap_or(0) as isize;
        let count = self.sources.len() as isize;
        let next = ((current + delta) % count + count) % count;
        let source = self.sources[next as usize].clone();
        self.pending_source = None;
        self.auto_connect_done = true;
        self.connect(source);
    }

    fn handle_key(&mut self, event_loop: &ActiveEventLoop, event: &KeyEvent) {
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }

        if self.scan_ui.is_visible() {
            self.handle_scan_key(event_loop, &event.logical_key);
            return;
        }

        if self.resolution_menu_open {
            self.handle_resolution_key(event_loop, &event.logical_key);
            return;
        }

        if self.menu_open {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => self.close_source_menu(),
                Key::Named(NamedKey::ArrowUp) => self.move_menu(-1),
                Key::Named(NamedKey::ArrowDown) => self.move_menu(1),
                Key::Named(NamedKey::PageUp) => {
                    let step = self.menu_visible_rows() as isize;
                    self.move_menu(-step);
                }
                Key::Named(NamedKey::PageDown) => {
                    let step = self.menu_visible_rows() as isize;
                    self.move_menu(step);
                }
                Key::Named(NamedKey::Home) => {
                    self.menu_index = 0;
                    self.clamp_menu();
                    self.request_redraw();
                }
                Key::Named(NamedKey::End) => {
                    if !self.sources.is_empty() {
                        self.menu_index = self.sources.len() - 1;
                        self.clamp_menu();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => self.activate_menu(),
                Key::Character(text) if text.eq_ignore_ascii_case("m") => self.close_source_menu(),
                Key::Character(text) if text.eq_ignore_ascii_case("r") => {
                    self.close_source_menu();
                    self.open_resolution_menu();
                }
                Key::Character(text) if text.eq_ignore_ascii_case("s") => {
                    self.close_source_menu();
                    self.prompt_scan();
                }
                Key::Character(text) if text.eq_ignore_ascii_case("q") => event_loop.exit(),
                _ => {}
            }
            return;
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.fullscreen {
                    self.toggle_fullscreen();
                } else {
                    event_loop.exit();
                }
            }
            Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
            Key::Named(NamedKey::Tab) => {
                if self.modifiers.shift_key() {
                    self.cycle_source(-1);
                } else {
                    self.cycle_source(1);
                }
            }
            Key::Named(NamedKey::ArrowRight) | Key::Named(NamedKey::PageDown) => {
                self.cycle_source(1)
            }
            Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::PageUp) => self.cycle_source(-1),
            Key::Character(text) => {
                let text = text.to_lowercase();
                match text.as_str() {
                    "f" => self.toggle_fullscreen(),
                    "s" => self.prompt_scan(),
                    "m" => self.open_source_menu(),
                    "r" => self.open_resolution_menu(),
                    "c" => {
                        self.scale_filter = match self.scale_filter {
                            ScaleFilter::Bilinear => ScaleFilter::Nearest,
                            ScaleFilter::Nearest => ScaleFilter::Bilinear,
                        };
                        info!("scaling: {}", self.scale_filter.label());
                        self.request_redraw();
                    }
                    "h" | "?" => {
                        self.hud_visible = !self.hud_visible;
                        self.request_redraw();
                    }
                    "u" => {
                        if let Some(handle) = &self.audio_handle {
                            self.muted = handle.toggle_mute();
                            info!("audio {}", if self.muted { "muted" } else { "unmuted" });
                            self.update_title();
                        }
                    }
                    "+" | "=" => self.adjust_volume(1.5),
                    "-" | "_" => self.adjust_volume(-1.5),
                    "n" | "]" => self.cycle_source(1),
                    "p" | "[" => self.cycle_source(-1),
                    "q" => event_loop.exit(),
                    "i" => self.log_info(),
                    s if s.len() == 1 && s.as_bytes()[0].is_ascii_digit() => {
                        let index = (s.as_bytes()[0] - b'1') as usize;
                        if let Some(source) = self.sources.get(index).cloned() {
                            self.pending_source = None;
                            self.auto_connect_done = true;
                            self.connect(source);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn adjust_volume(&mut self, delta_db: f32) {
        if let Some(handle) = &self.audio_handle {
            let gain = handle.adjust_gain_db(delta_db);
            self.muted = handle.is_muted();
            info!("volume: {gain:+.1} dB");
            self.update_title();
        }
    }

    fn log_info(&self) {
        info!(
            "{} | {}x{} | stream {:?} | fps {:.1} | {}",
            self.selected.as_deref().unwrap_or("no source"),
            self.size.0,
            self.size.1,
            self.status
                .stream
                .as_ref()
                .map(|s| (s.width, s.height, s.format.name(), s.fps)),
            self.received_fps.fps,
            self.scale_filter.label()
        );
    }

    fn toggle_fullscreen(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if self.fullscreen {
            window.set_fullscreen(None);
            self.fullscreen = false;
        } else {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            self.fullscreen = true;
        }
        self.last_input_at = Instant::now();
    }

    fn discovery_options_with_scan(&self) -> DiscoveryOptions {
        let mut extra_ips = self.args.extra_ips.clone().unwrap_or_default();
        for ip in &self.scan_extra_ips {
            if !extra_ips
                .split(',')
                .any(|existing| existing.trim() == ip.as_str())
            {
                if !extra_ips.trim().is_empty() {
                    extra_ips.push(',');
                }
                extra_ips.push_str(ip);
            }
        }
        DiscoveryOptions {
            show_local_sources: !self.args.no_local,
            groups: self.args.groups.clone(),
            extra_ips: if extra_ips.trim().is_empty() {
                None
            } else {
                Some(extra_ips)
            },
        }
    }

    fn restart_discovery(&mut self) {
        self.discovery = None;
        self.discovery = Some(spawn_discovery(
            Arc::clone(&self.runtime),
            self.discovery_options_with_scan(),
            self.proxy.clone(),
        ));
        debug!(
            "discovery restarted with {} scanned host(s)",
            self.scan_extra_ips.len()
        );
    }

    fn open_resolution_menu(&mut self) {
        self.menu_open = false;
        self.resolution_menu_open = true;
        self.resolution_index = self.resolution_choice.index();
        self.show_cursor();
        self.last_input_at = Instant::now();
        self.request_redraw();
    }

    fn close_resolution_menu(&mut self) {
        if self.resolution_menu_open {
            self.resolution_menu_open = false;
            self.request_redraw();
        }
    }

    fn move_resolution(&mut self, delta: isize) {
        let last = ResolutionChoice::ALL.len() as isize - 1;
        let next = (self.resolution_index as isize + delta).clamp(0, last) as usize;
        if next != self.resolution_index {
            self.resolution_index = next;
            self.request_redraw();
        }
    }

    fn apply_resolution(&mut self) {
        let choice = ResolutionChoice::ALL
            .get(self.resolution_index)
            .copied()
            .unwrap_or(ResolutionChoice::Source);
        self.resolution_choice = choice;
        self.resolution_cap = choice.cap();

        match choice {
            ResolutionChoice::Source => {
                if self.bandwidth_fallback {
                    if let Some(source) = self.current_source.clone() {
                        self.connect(source);
                    }
                }
            }
            ResolutionChoice::LowBandwidth => {
                if !self.bandwidth_fallback {
                    if let Some(source) = self.current_source.clone() {
                        self.connect_low_bandwidth(source);
                    }
                }
            }
            _ => {}
        }

        self.close_resolution_menu();
        self.update_title();
        self.request_redraw();
    }

    fn handle_resolution_key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        match key {
            Key::Named(NamedKey::ArrowUp) => self.move_resolution(-1),
            Key::Named(NamedKey::ArrowDown) => self.move_resolution(1),
            Key::Named(NamedKey::Home) => {
                self.resolution_index = 0;
                self.request_redraw();
            }
            Key::Named(NamedKey::End) => {
                self.resolution_index = ResolutionChoice::ALL.len() - 1;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => self.apply_resolution(),
            Key::Named(NamedKey::Escape) => self.close_resolution_menu(),
            Key::Character(text) if text.eq_ignore_ascii_case("r") => self.close_resolution_menu(),
            Key::Character(text) if text.eq_ignore_ascii_case("m") => {
                self.close_resolution_menu();
                self.open_source_menu();
            }
            Key::Character(text) if text.eq_ignore_ascii_case("q") => event_loop.exit(),
            _ => {}
        }
    }

    fn prompt_scan(&mut self) {
        if matches!(self.scan_ui, ScanUi::Running { .. }) {
            return;
        }
        let networks = scan::local_networks();
        self.menu_open = false;
        self.scan_ui = if networks.is_empty() {
            ScanUi::Error {
                message: "No local IPv4 networks found".to_string(),
            }
        } else {
            ScanUi::Prompt { networks }
        };
        self.show_cursor();
        self.last_input_at = Instant::now();
        self.request_redraw();
    }

    fn start_scan(&mut self, networks: Vec<scan::Network>) {
        let generation = self.scan_generation.wrapping_add(1);
        self.scan_generation = generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.scan_cancel = Some(Arc::clone(&cancel));
        let total = scan::host_count(&networks);
        self.scan_ui = ScanUi::Running {
            progress: ScanProgress {
                total,
                ..ScanProgress::default()
            },
            total,
        };
        self.menu_open = false;
        self.show_cursor();
        self.last_input_at = Instant::now();
        self.request_redraw();

        let proxy = self.proxy.clone();
        let spawn = thread::Builder::new()
            .name("ndi-scan".into())
            .spawn(move || {
                let progress_proxy = proxy.clone();
                let result = scan::scan(
                    &networks,
                    Duration::from_millis(150),
                    cancel,
                    move |progress| {
                        let _ = progress_proxy
                            .send_event(UserEvent::ScanProgress(generation, progress));
                    },
                );
                let _ = proxy.send_event(UserEvent::ScanDone(generation, result));
            });
        if let Err(err) = spawn {
            self.scan_cancel = None;
            self.scan_ui = ScanUi::Error {
                message: format!("could not start scan: {err}"),
            };
            self.request_redraw();
        }
    }

    fn cancel_scan(&mut self) {
        if let Some(cancel) = self.scan_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.scan_ui = ScanUi::Hidden;
        self.request_redraw();
    }

    fn close_scan(&mut self) {
        self.scan_ui = ScanUi::Hidden;
        self.request_redraw();
    }

    fn on_scan_progress(&mut self, generation: u64, progress: ScanProgress) {
        if generation != self.scan_generation {
            return;
        }
        if let ScanUi::Running {
            progress: current, ..
        } = &mut self.scan_ui
        {
            *current = progress;
            self.request_redraw();
        }
    }

    fn on_scan_done(&mut self, generation: u64, result: ScanResult) {
        if generation != self.scan_generation || !matches!(self.scan_ui, ScanUi::Running { .. }) {
            return;
        }
        self.scan_cancel = None;

        let mut added = 0usize;
        for host in result.ndi_hosts() {
            let ip = host.ip.to_string();
            if !self.scan_extra_ips.contains(&ip) {
                self.scan_extra_ips.push(ip);
                added += 1;
            }
        }
        if added > 0 {
            self.restart_discovery();
        }

        let mut servers: Vec<std::net::Ipv4Addr> =
            result.discovery_servers().map(|host| host.ip).collect();
        servers.sort();
        servers.dedup();

        let mut note = Vec::new();
        if result.cancelled {
            note.push("Scan stopped early.".to_string());
        }
        if added > 0 {
            note.push(format!("Added {added} host(s) to unicast NDI discovery."));
        } else if !result.cancelled {
            note.push("No new unicast NDI hosts.".to_string());
        }
        if let Some(server) = servers.first() {
            note.push(format!(
                "Discovery server: {server}:{}",
                scan::NDI_SERVER_PORT
            ));
            if self.args.discovery_server.is_none() {
                note.push(format!(
                    "Use --discovery-server {server}:{} to query it.",
                    scan::NDI_SERVER_PORT
                ));
            }
        }
        self.scan_ui = ScanUi::Result { result, note };
        self.request_redraw();
    }

    fn handle_scan_key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        match &self.scan_ui {
            ScanUi::Prompt { networks } => match key {
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                    let networks = networks.clone();
                    self.start_scan(networks);
                }
                Key::Named(NamedKey::Escape) => self.close_scan(),
                Key::Character(text) if text.eq_ignore_ascii_case("q") => event_loop.exit(),
                _ => {}
            },
            ScanUi::Running { .. } => {
                if matches!(key, Key::Named(NamedKey::Escape)) {
                    self.cancel_scan();
                } else if let Key::Character(text) = key {
                    if text.eq_ignore_ascii_case("q") {
                        event_loop.exit();
                    }
                }
            }
            ScanUi::Result { .. } | ScanUi::Error { .. } => match key {
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Escape) => self.close_scan(),
                Key::Character(text) if text.eq_ignore_ascii_case("s") => self.prompt_scan(),
                Key::Character(text) if text.eq_ignore_ascii_case("m") => {
                    self.close_scan();
                    self.open_source_menu();
                }
                Key::Character(text) if text.eq_ignore_ascii_case("q") => event_loop.exit(),
                _ => {}
            },
            ScanUi::Hidden => {}
        }
    }

    fn menu_scale(&self) -> usize {
        if self.size.0 >= 1400 && self.size.1 >= 800 {
            3
        } else if self.size.0 >= 760 && self.size.1 >= 430 {
            2
        } else {
            1
        }
    }

    fn menu_visible_rows(&self) -> usize {
        let scale = self.menu_scale();
        let margin = 10 * scale;
        let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;
        let row_height = line_height * 2 + 4 * scale;
        let header_height = line_height + 14 * scale;
        let footer_height = line_height + 12 * scale;
        let available =
            (self.size.1 as usize).saturating_sub(2 * margin + header_height + footer_height);
        (available / row_height).max(1)
    }

    fn menu_layout(&self) -> Option<MenuLayout> {
        if !self.menu_open {
            return None;
        }
        let width = self.size.0 as usize;
        let height = self.size.1 as usize;
        if width < 200 || height < 160 {
            return None;
        }

        let scale = self.menu_scale();
        let margin = 10 * scale;
        let padding = 8 * scale;
        let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;
        let row_height = line_height * 2 + 4 * scale;
        let header_height = line_height + 14 * scale;
        let footer_height = line_height + 12 * scale;

        let count = self.sources.len().max(1);
        let visible = self.menu_visible_rows().min(count).max(1);
        let panel_width = width.saturating_sub(2 * margin).min(1100).max(1);
        let panel_height = (header_height + visible * row_height + footer_height)
            .min(height.saturating_sub(2 * margin));
        let panel_x = (width - panel_width) / 2;
        let panel_y = (height.saturating_sub(panel_height)) / 2;
        let max_scroll = self.sources.len().saturating_sub(visible);
        let scroll = self.menu_scroll.min(max_scroll);

        Some(MenuLayout {
            panel_x,
            panel_y,
            panel_width,
            panel_height,
            row_x: panel_x + padding,
            row_y: panel_y + header_height,
            row_width: panel_width.saturating_sub(2 * padding).max(1),
            row_height,
            visible,
            scroll,
            scale,
            padding,
        })
    }

    fn clamp_menu(&mut self) {
        let count = self.sources.len();
        if count == 0 {
            self.menu_index = 0;
            self.menu_scroll = 0;
            return;
        }
        self.menu_index = self.menu_index.min(count - 1);
        let visible = self.menu_visible_rows().min(count).max(1);
        let max_scroll = count.saturating_sub(visible);
        self.menu_scroll = self.menu_scroll.min(max_scroll);
        if self.menu_index < self.menu_scroll {
            self.menu_scroll = self.menu_index;
        } else if self.menu_index >= self.menu_scroll + visible {
            self.menu_scroll = self.menu_index + 1 - visible;
        }
    }

    fn open_source_menu(&mut self) {
        self.menu_open = true;
        let active = self.status.source.as_deref().or(self.selected.as_deref());
        self.menu_index = active
            .and_then(|name| self.sources.iter().position(|source| source.name == name))
            .unwrap_or(0);
        self.menu_scroll = 0;
        self.menu_wheel_accum = 0.0;
        self.clamp_menu();
        self.show_cursor();
        self.last_input_at = Instant::now();
        self.request_redraw();
    }

    fn close_source_menu(&mut self) {
        if self.menu_open {
            self.menu_open = false;
            self.menu_wheel_accum = 0.0;
            self.request_redraw();
        }
    }

    fn move_menu(&mut self, delta: isize) {
        if self.sources.is_empty() {
            return;
        }
        let last = self.sources.len() as isize - 1;
        let next = (self.menu_index as isize + delta).clamp(0, last) as usize;
        if next != self.menu_index {
            self.menu_index = next;
            self.clamp_menu();
            self.request_redraw();
        }
    }

    fn activate_menu(&mut self) {
        let Some(source) = self.sources.get(self.menu_index).cloned() else {
            self.close_source_menu();
            return;
        };
        self.menu_open = false;
        self.pending_source = None;
        self.auto_connect_done = true;
        self.connect(source);
        self.request_redraw();
    }

    fn show_cursor(&mut self) {
        if self.cursor_hidden {
            if let Some(window) = &self.window {
                window.set_cursor_visible(true);
            }
            self.cursor_hidden = false;
        }
    }

    fn menu_hover(&mut self, x: f64, y: f64) {
        let Some(layout) = self.menu_layout() else {
            return;
        };
        let x = x.max(0.0) as usize;
        let y = y.max(0.0) as usize;
        if x < layout.row_x
            || x >= layout.row_x + layout.row_width
            || y < layout.row_y
            || y >= layout.row_y + layout.visible * layout.row_height
        {
            return;
        }
        let slot = (y - layout.row_y) / layout.row_height;
        let index = layout.scroll + slot;
        if index < self.sources.len() && index != self.menu_index {
            self.menu_index = index;
            self.clamp_menu();
            self.request_redraw();
        }
    }

    fn menu_click(&mut self, x: f64, y: f64) {
        let Some(layout) = self.menu_layout() else {
            return;
        };
        let x = x.max(0.0) as usize;
        let y = y.max(0.0) as usize;
        let inside_panel = x >= layout.panel_x
            && x < layout.panel_x + layout.panel_width
            && y >= layout.panel_y
            && y < layout.panel_y + layout.panel_height;
        if !inside_panel {
            self.close_source_menu();
            return;
        }
        if x >= layout.row_x
            && x < layout.row_x + layout.row_width
            && y >= layout.row_y
            && y < layout.row_y + layout.visible * layout.row_height
        {
            let slot = (y - layout.row_y) / layout.row_height;
            let index = layout.scroll + slot;
            if index < self.sources.len() {
                self.menu_index = index;
                self.clamp_menu();
                self.activate_menu();
            }
        }
    }

    fn menu_wheel(&mut self, delta: MouseScrollDelta) {
        // A high-resolution wheel sends many small pixel events per detent.
        // Accumulate them and move one row per two wheel notches.
        let amount = match delta {
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(position) => position.y as f32 / 40.0,
        };
        if amount == 0.0 {
            return;
        }
        if self.menu_wheel_accum != 0.0 && amount.signum() != self.menu_wheel_accum.signum() {
            self.menu_wheel_accum = 0.0;
        }
        self.menu_wheel_accum += amount;
        let sign = self.menu_wheel_accum.signum();
        let steps = (self.menu_wheel_accum.abs() / 2.0).floor() as isize;
        if steps == 0 {
            return;
        }
        self.menu_wheel_accum = sign * (self.menu_wheel_accum.abs() - steps as f32 * 2.0);
        self.move_menu(-sign as isize * steps);
    }

    fn build_overlay(&self) -> Overlay {
        let scale = if self.size.0 >= 1400 && self.size.1 >= 800 {
            3
        } else if self.size.0 >= 760 && self.size.1 >= 430 {
            2
        } else {
            1
        };

        let source = self
            .status
            .source
            .clone()
            .or_else(|| self.selected.clone())
            .unwrap_or_else(|| "NDI viewer".to_string());

        let mut detail = match &self.status.stream {
            Some(stream) => format!(
                "{}x{}  {}  {:.2} fps",
                stream.width,
                stream.height,
                stream.format.name(),
                stream.fps
            ),
            None if self.status.connected => "connected, waiting for video".to_string(),
            None => "searching for NDI sources".to_string(),
        };
        if let Some((cap_width, cap_height)) = self.resolution_cap {
            detail.push_str(&format!("  display {cap_width}x{cap_height}"));
        }

        let recent_frame = self
            .last_frame_at
            .map(|instant| instant.elapsed() < Duration::from_secs(3))
            .unwrap_or(false);

        let (state, state_color) = if let Some(error) = &self.status.error {
            (format!("ERROR  {error}"), hud::RED)
        } else if self.status.connected && recent_frame {
            (
                if self.bandwidth_fallback {
                    "LIVE  LOW BW".to_string()
                } else {
                    "LIVE".to_string()
                },
                hud::GREEN,
            )
        } else if self.status.connected {
            ("NO VIDEO".to_string(), hud::AMBER)
        } else {
            (
                self.status
                    .message
                    .clone()
                    .unwrap_or_else(|| "DISCONNECTED".to_string()),
                hud::AMBER,
            )
        };

        let runtime = format!(
            "NDI {}  {}",
            self.runtime.version_short(),
            if self.runtime.era().has_native_hx3() {
                "HX2/HX3"
            } else {
                "HX2, HX3 needs NDI 6"
            }
        );

        let stats = format!(
            "{:.1} fps  drop {}  queue {}",
            self.received_fps.fps, self.stats.dropped_video, self.stats.queue_video
        );

        let transport = self
            .transport
            .as_ref()
            .map(|monitor| monitor.label())
            .unwrap_or("NDI");
        let data = format!(
            "{}  •  {}  •  {} in",
            transport,
            format_data_rate(self.stats.data_rate_mbps),
            format_data_size(self.stats.total_bytes)
        );

        let audio = if self.args.no_audio {
            "audio: off".to_string()
        } else if let Some(info) = &self.status.audio {
            let latency = self
                .audio_handle
                .as_ref()
                .map(|handle| handle.latency_ms())
                .unwrap_or(0.0);
            let mute = if self.muted { "  MUTED" } else { "" };
            format!(
                "audio: {} Hz {} ch  {:.0} ms{}",
                info.rate, info.channels, latency, mute
            )
        } else {
            "audio: waiting".to_string()
        };

        let center = if self.status.error.is_some() {
            None
        } else if self.last_frame_at.is_none() {
            Some(if self.status.connected {
                ("WAITING FOR VIDEO".to_string(), hud::WHITE)
            } else if self.receiver.is_some() {
                ("CONNECTING...".to_string(), hud::AMBER)
            } else {
                ("NO NDI SOURCE".to_string(), hud::AMBER)
            })
        } else if self
            .last_frame_at
            .map(|instant| instant.elapsed() > Duration::from_secs(5))
            .unwrap_or(false)
        {
            Some(("SIGNAL LOST".to_string(), hud::RED))
        } else {
            None
        };

        Overlay {
            source,
            detail,
            state,
            state_color,
            runtime,
            stats,
            audio,
            data,
            help: if self.size.0 < 700 {
                "M menu  S scan  R res  U mute  C scale  F  H/? hud  Esc".to_string()
            } else {
                "1-9 src  Tab  M menu  S scan  R res  F full  U mute  +/-  C scale  H/? hud  Esc"
                    .to_string()
            },
            center,
            scale,
        }
    }

    fn redraw(&mut self) {
        if self.size.0 == 0 || self.size.1 == 0 {
            return;
        }

        if let Some(receiver) = &self.receiver {
            if let Some(frame) = receiver.take_frame() {
                self.last_frame_at = Some(Instant::now());
                self.status.connected = true;
                self.status.message = None;
                self.current_frame = Some(frame);
                self.frame_rgb_valid = false;
            }
        }

        if !self.frame_rgb_valid {
            if let Some(frame) = &self.current_frame {
                match frame.to_rgb(&mut self.frame_rgb, &self.convert) {
                    Ok(()) => self.frame_rgb_valid = true,
                    Err(err) => {
                        warn!("video conversion failed: {err:#}");
                        self.status.error = Some(format!("{err:#}"));
                        // Do not retry the same unsupported frame forever.
                        self.current_frame = None;
                        self.frame_rgb_valid = false;
                    }
                }
            }
        }

        let frame_geometry = self
            .current_frame
            .as_ref()
            .map(|frame| (frame.width, frame.height, frame.display_aspect()));
        let rect = frame_geometry.map(|(width, height, aspect)| {
            render::fit_rect(
                width,
                height,
                aspect,
                self.size.0 as usize,
                self.size.1 as usize,
            )
        });
        let output_target = match (frame_geometry, self.resolution_cap) {
            (Some((sw, sh, aspect)), Some((cap_w, cap_h))) => {
                let cap = render::fit_rect(sw, sh, aspect, cap_w as usize, cap_h as usize);
                if cap.width < sw || cap.height < sh {
                    Some((cap.width, cap.height))
                } else {
                    None
                }
            }
            _ => None,
        };
        let scan_visible = self.scan_ui.is_visible();
        let resolution_visible = self.resolution_menu_open;
        let overlay = if self.menu_open || scan_visible || resolution_visible {
            None
        } else {
            Some(self.build_overlay())
        };
        let menu_layout = if self.menu_open && !scan_visible && !resolution_visible {
            self.menu_layout()
        } else {
            None
        };
        let scan_scale = self.menu_scale();
        let active_name = self.status.source.clone().or_else(|| self.selected.clone());
        let stream = self.status.stream.clone();

        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(err) => {
                warn!("could not acquire window buffer: {err}");
                return;
            }
        };

        let width = self.size.0 as usize;
        let height = self.size.1 as usize;
        let dst = &mut buffer[..];
        if dst.len() < width * height {
            return;
        }

        if self.frame_rgb_valid {
            if let (Some(rect), Some((sw, sh, _))) = (rect, frame_geometry) {
                if let Some((tw, th)) = output_target {
                    self.output_frame.resize(tw * th, 0);
                    render::draw_scaled(
                        &self.frame_rgb,
                        sw,
                        sh,
                        &mut self.output_frame,
                        tw,
                        th,
                        render::Rect {
                            x: 0,
                            y: 0,
                            width: tw,
                            height: th,
                        },
                        self.scale_filter,
                        &mut self.scratch,
                    );
                    render::draw_scaled(
                        &self.output_frame,
                        tw,
                        th,
                        dst,
                        width,
                        height,
                        rect,
                        self.scale_filter,
                        &mut self.scratch,
                    );
                } else {
                    render::draw_scaled(
                        &self.frame_rgb,
                        sw,
                        sh,
                        dst,
                        width,
                        height,
                        rect,
                        self.scale_filter,
                        &mut self.scratch,
                    );
                }
            } else {
                dst[..width * height].fill(0);
            }
        } else {
            dst[..width * height].fill(0);
        }

        if scan_visible {
            draw_scan_overlay(dst, width, height, &self.scan_ui, scan_scale);
        } else if resolution_visible {
            draw_resolution_menu(
                dst,
                width,
                height,
                self.resolution_index,
                self.resolution_choice,
                scan_scale,
            );
        } else if let Some(layout) = menu_layout {
            draw_source_menu(
                dst,
                width,
                height,
                &self.sources,
                self.menu_index,
                active_name.as_deref(),
                stream.as_ref(),
                &layout,
            );
        } else if let Some(overlay) = &overlay {
            if self.hud_visible {
                draw_overlay(dst, width, height, overlay);
            }
        }

        if let Err(err) = buffer.present() {
            debug!("present failed: {err}");
        }
    }
}

impl ApplicationHandler<UserEvent> for ViewerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = Window::default_attributes()
            .with_title("ndi-viewer")
            .with_inner_size(LogicalSize::new(self.size.0 as f64, self.size.1 as f64))
            .with_min_inner_size(LogicalSize::new(320.0, 180.0));

        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                log::error!("could not create window: {err}");
                event_loop.exit();
                return;
            }
        };

        if self.args.fullscreen {
            // Re-applied after the window has been mapped; some Wayland
            // compositors ignore set_fullscreen() during initial mapping.
            self.initial_fullscreen_applied = false;
        }

        let physical = window.inner_size();
        self.size = (physical.width.max(1), physical.height.max(1));

        let display_handle = event_loop.owned_display_handle();
        let context = match softbuffer::Context::new(display_handle) {
            Ok(context) => context,
            Err(err) => {
                log::error!("could not create software rendering context: {err}");
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&context, Arc::clone(&window)) {
            Ok(surface) => surface,
            Err(err) => {
                log::error!("could not create window surface: {err}");
                event_loop.exit();
                return;
            }
        };

        self.surface = Some(surface);
        self.context = Some(context);
        self.window = Some(Arc::clone(&window));
        self.resize_surface();

        if !self.args.no_audio {
            match AudioSink::open(self.args.audio_device.as_deref(), self.args.gain) {
                Ok(sink) => {
                    self.muted = sink.handle().is_muted();
                    self.audio_handle = Some(sink.handle());
                    self.audio = Some(sink);
                }
                Err(err) => {
                    warn!("audio output disabled: {err:#}");
                    if self.status.message.is_none() {
                        self.status.message = Some("audio unavailable".to_string());
                    }
                }
            }
        }

        self.discovery = Some(spawn_discovery(
            Arc::clone(&self.runtime),
            self.discovery_options_with_scan(),
            self.proxy.clone(),
        ));

        // If the user asked for a specific (possibly partial) name, start
        // connecting immediately: NDI keeps looking for the source by name.
        if let Some(name) = self.args.source.clone() {
            self.connect(Source { name, url: None });
        }

        info!(
            "window {}x{} using {}",
            self.size.0,
            self.size.1,
            self.scale_filter.label()
        );
        self.update_title();
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.size = (size.width.max(1), size.height.max(1));
                self.resize_surface();
                if self.menu_open {
                    self.clamp_menu();
                }
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    self.size = (size.width.max(1), size.height.max(1));
                }
                self.resize_surface();
                if self.menu_open {
                    self.clamp_menu();
                }
                self.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if self.args.fullscreen && !self.initial_fullscreen_applied {
                    self.initial_fullscreen_applied = true;
                    if !self.fullscreen {
                        self.toggle_fullscreen();
                    }
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.last_input_at = Instant::now();
                self.handle_key(event_loop, &event);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.last_input_at = Instant::now();
                self.cursor_pos = (position.x, position.y);
                self.show_cursor();
                if self.menu_open {
                    self.menu_hover(position.x, position.y);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.last_input_at = Instant::now();
                self.show_cursor();
                if self.menu_open && state == ElementState::Pressed && button == MouseButton::Left {
                    self.menu_click(self.cursor_pos.0, self.cursor_pos.1);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.last_input_at = Instant::now();
                if self.menu_open {
                    self.menu_wheel(delta);
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Sources(sources) => self.on_sources(sources),
            UserEvent::FrameReady => {
                self.received_fps.tick();
                self.request_redraw();
            }
            UserEvent::Receiver(event) => self.on_receiver_event(event),
            UserEvent::ScanProgress(generation, progress) => {
                self.on_scan_progress(generation, progress)
            }
            UserEvent::ScanDone(generation, result) => self.on_scan_done(generation, result),
            UserEvent::DiscoveryError(message) => {
                warn!("discovery: {message}");
                self.status.error = Some(message);
                self.update_title();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut deadline: Option<Instant> = None;

        self.maybe_fallback_on_stall();

        let overlay_open = self.menu_open || self.scan_ui.is_visible() || self.resolution_menu_open;
        if overlay_open {
            self.show_cursor();
        }

        if let Some(window) = &self.window {
            let no_recent_frame = self
                .last_frame_at
                .map(|instant| now.duration_since(instant) > Duration::from_millis(750))
                .unwrap_or(true);
            if no_recent_frame {
                window.request_redraw();
                deadline = Some(now + Duration::from_millis(500));
            }

            if !overlay_open
                && !self.cursor_hidden
                && now.duration_since(self.last_input_at) >= Duration::from_secs(2)
            {
                window.set_cursor_visible(false);
                self.cursor_hidden = true;
            } else if !overlay_open && !self.cursor_hidden {
                let hide_at = self.last_input_at + Duration::from_secs(2);
                if deadline.map_or(true, |current| hide_at < current) {
                    deadline = Some(hide_at);
                }
            }
        }

        event_loop.set_control_flow(match deadline {
            Some(deadline) => ControlFlow::WaitUntil(deadline),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(cancel) = self.scan_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.receiver.take();
        self.discovery.take();
        self.audio.take();
        self.surface.take();
        self.window.take();
        self.context.take();
    }
}

struct Overlay {
    source: String,
    detail: String,
    state: String,
    state_color: u32,
    runtime: String,
    stats: String,
    audio: String,
    data: String,
    help: String,
    center: Option<(String, u32)>,
    scale: usize,
}

#[derive(Clone, Copy)]
struct MenuLayout {
    panel_x: usize,
    panel_y: usize,
    panel_width: usize,
    panel_height: usize,
    row_x: usize,
    row_y: usize,
    row_width: usize,
    row_height: usize,
    visible: usize,
    scroll: usize,
    scale: usize,
    padding: usize,
}

fn fit_text(text: &str, max_width: usize, scale: usize) -> String {
    if hud::text_width(text, scale) <= max_width {
        return text.to_string();
    }
    let ellipsis = "...";
    let budget = max_width.saturating_sub(hud::text_width(ellipsis, scale));
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        if hud::text_width(&candidate, scale) > budget {
            break;
        }
        out = candidate;
    }
    out.push_str(ellipsis);
    out
}

fn draw_resolution_menu(
    dst: &mut [u32],
    width: usize,
    height: usize,
    selected_index: usize,
    current: ResolutionChoice,
    scale: usize,
) {
    let scale = scale.max(1);
    let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;
    let margin = 10 * scale;
    let padding = 10 * scale;
    let row_height = line_height + 6 * scale;
    let header_height = line_height * 2 + 12 * scale;
    let footer_height = line_height + 8 * scale;
    let rows = ResolutionChoice::ALL.len();
    let panel_width = width.saturating_sub(2 * margin).min(900).max(1);
    let panel_height = (header_height + rows * row_height + footer_height)
        .min(height.saturating_sub(2 * margin))
        .max(1);
    let panel_x = (width.saturating_sub(panel_width)) / 2;
    let panel_y = (height.saturating_sub(panel_height)) / 2;
    let max_text = panel_width.saturating_sub(2 * padding);

    hud::darken_rect(dst, width, height, 0, 0, width, height);
    hud::fill_rect(
        dst,
        width,
        height,
        panel_x,
        panel_y,
        panel_width,
        panel_height,
        0x00151c23,
    );
    hud::fill_rect(
        dst,
        width,
        height,
        panel_x,
        panel_y,
        panel_width,
        2 * scale,
        0x003b7a4a,
    );

    hud::draw_text(
        dst,
        width,
        height,
        panel_x + padding,
        panel_y + padding,
        scale,
        "VIDEO RESOLUTION",
        hud::GREEN,
    );
    hud::draw_text(
        dst,
        width,
        height,
        panel_x + padding,
        panel_y + padding + line_height,
        scale,
        "Source changes network mode; Display caps local scaling.",
        hud::GREY,
    );

    for (index, choice) in ResolutionChoice::ALL.iter().enumerate() {
        let y = panel_y + header_height + index * row_height;
        if y + row_height > panel_y + panel_height - footer_height {
            break;
        }
        let selected = index == selected_index;
        let current_choice = *choice == current;
        if selected {
            hud::fill_rect(
                dst,
                width,
                height,
                panel_x,
                y,
                panel_width,
                row_height,
                0x00212e27,
            );
            hud::fill_rect(
                dst,
                width,
                height,
                panel_x,
                y,
                3 * scale,
                row_height,
                hud::GREEN,
            );
        }
        let marker = if current_choice {
            "*"
        } else if selected {
            ">"
        } else {
            " "
        };
        let label = fit_text(
            &format!("{marker} {}. {}", index + 1, choice.label()),
            max_text,
            scale,
        );
        hud::draw_text(
            dst,
            width,
            height,
            panel_x + padding,
            y + 3 * scale,
            scale,
            &label,
            if current_choice {
                hud::GREEN
            } else if selected {
                hud::WHITE
            } else {
                hud::GREY
            },
        );
    }

    let footer_y = panel_y + header_height + rows * row_height;
    hud::draw_text(
        dst,
        width,
        height,
        panel_x + padding,
        footer_y,
        scale,
        "Up/Down select   Enter apply   Esc close",
        hud::GREY,
    );
}

fn draw_scan_overlay(dst: &mut [u32], width: usize, height: usize, ui: &ScanUi, scale: usize) {
    let scale = scale.max(1);
    let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;
    let mut lines: Vec<(String, u32)> = Vec::new();

    match ui {
        ScanUi::Hidden => return,
        ScanUi::Prompt { networks } => {
            lines.push(("ACTIVE LAN SCAN".to_string(), hud::GREEN));
            lines.push((String::new(), hud::WHITE));
            lines.push((
                "Scan local IPv4 networks for unicast NDI devices".to_string(),
                hud::WHITE,
            ));
            lines.push((
                "(TCP 5960/5961) and discovery servers (TCP 5959)?".to_string(),
                hud::WHITE,
            ));
            lines.push((String::new(), hud::WHITE));
            lines.push(("Networks to scan:".to_string(), hud::GREY));
            for network in networks.iter().take(8) {
                lines.push((
                    format!("  {:<18} {}", network.label(), network.interface),
                    hud::GREY,
                ));
            }
            if networks.len() > 8 {
                lines.push((format!("  ... {} more", networks.len() - 8), hud::GREY));
            }
            lines.push((String::new(), hud::WHITE));
            lines.push(("Enter: start scan     Esc: cancel".to_string(), hud::GREEN));
        }
        ScanUi::Running { progress, total } => {
            lines.push(("ACTIVE LAN SCAN".to_string(), hud::GREEN));
            lines.push((String::new(), hud::WHITE));
            lines.push(("Scanning local networks...".to_string(), hud::WHITE));
            lines.push((
                format!(
                    "{} / {} hosts",
                    progress.scanned,
                    (*total).max(progress.total)
                ),
                hud::WHITE,
            ));
            lines.push((
                format!("NDI devices found: {}", progress.ndi_hosts),
                hud::WHITE,
            ));
            lines.push((
                format!("Discovery servers found: {}", progress.discovery_servers),
                hud::WHITE,
            ));
            lines.push((String::new(), hud::WHITE));
            lines.push(("Esc: cancel".to_string(), hud::GREY));
        }
        ScanUi::Result { result, note } => {
            lines.push((
                if result.cancelled {
                    "SCAN STOPPED".to_string()
                } else {
                    "SCAN COMPLETE".to_string()
                },
                if result.cancelled {
                    hud::AMBER
                } else {
                    hud::GREEN
                },
            ));
            lines.push((
                format!(
                    "{} host(s) scanned in {:.1}s",
                    result.scanned,
                    result.elapsed.as_secs_f32()
                ),
                hud::GREY,
            ));
            lines.push((String::new(), hud::WHITE));

            let ndi: Vec<_> = result.ndi_hosts().take(10).collect();
            lines.push(("NDI devices:".to_string(), hud::WHITE));
            if ndi.is_empty() {
                lines.push(("  none".to_string(), hud::GREY));
            } else {
                for host in &ndi {
                    lines.push((
                        format!("  {:<15} ports {}", host.ip, host.ports_label()),
                        hud::GREY,
                    ));
                }
            }
            let total_ndi = result.ndi_hosts().count();
            if total_ndi > ndi.len() {
                lines.push((format!("  ... {} more", total_ndi - ndi.len()), hud::GREY));
            }

            lines.push((String::new(), hud::WHITE));
            lines.push(("Discovery servers:".to_string(), hud::WHITE));
            let mut servers: Vec<std::net::Ipv4Addr> =
                result.discovery_servers().map(|host| host.ip).collect();
            servers.sort();
            servers.dedup();
            if servers.is_empty() {
                lines.push(("  none".to_string(), hud::GREY));
            } else {
                for server in servers.iter().take(10) {
                    lines.push((format!("  {}:{}", server, scan::NDI_SERVER_PORT), hud::GREY));
                }
                if servers.len() > 10 {
                    lines.push((format!("  ... {} more", servers.len() - 10), hud::GREY));
                }
            }

            if !note.is_empty() {
                lines.push((String::new(), hud::WHITE));
                for line in note.iter().take(3) {
                    lines.push((line.clone(), hud::AMBER));
                }
            }

            lines.push((String::new(), hud::WHITE));
            lines.push(("Enter/Esc: close     S: scan again".to_string(), hud::GREEN));
        }
        ScanUi::Error { message } => {
            lines.push(("SCAN ERROR".to_string(), hud::RED));
            lines.push((String::new(), hud::WHITE));
            lines.push((message.clone(), hud::WHITE));
            lines.push((String::new(), hud::WHITE));
            lines.push(("Enter/Esc: close     S: try again".to_string(), hud::GREY));
        }
    }

    let margin = 10 * scale;
    let padding = 10 * scale;
    let panel_width = width.saturating_sub(2 * margin).min(1000).max(1);
    let max_text = panel_width.saturating_sub(2 * padding);
    let max_lines = ((height.saturating_sub(2 * margin + 2 * padding)) / line_height).max(1);
    lines.truncate(max_lines);
    let panel_height = (lines.len() * line_height + 2 * padding)
        .min(height.saturating_sub(2 * margin))
        .max(1);
    let panel_x = (width.saturating_sub(panel_width)) / 2;
    let panel_y = (height.saturating_sub(panel_height)) / 2;

    hud::darken_rect(dst, width, height, 0, 0, width, height);
    hud::fill_rect(
        dst,
        width,
        height,
        panel_x,
        panel_y,
        panel_width,
        panel_height,
        0x00151c23,
    );
    hud::fill_rect(
        dst,
        width,
        height,
        panel_x,
        panel_y,
        panel_width,
        2 * scale,
        0x003b7a4a,
    );

    for (index, (text, color)) in lines.iter().enumerate() {
        let y = panel_y + padding + index * line_height;
        if y + line_height > panel_y + panel_height {
            break;
        }
        let text = fit_text(text, max_text, scale);
        hud::draw_text(
            dst,
            width,
            height,
            panel_x + padding,
            y,
            scale,
            &text,
            *color,
        );
    }
}

fn draw_source_menu(
    dst: &mut [u32],
    width: usize,
    height: usize,
    sources: &[Source],
    selected_index: usize,
    active_name: Option<&str>,
    stream: Option<&StreamInfo>,
    layout: &MenuLayout,
) {
    let scale = layout.scale.max(1);
    let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;
    let padding = layout.padding;

    // Dim the video and draw the modal panel.
    hud::darken_rect(dst, width, height, 0, 0, width, height);
    hud::fill_rect(
        dst,
        width,
        height,
        layout.panel_x,
        layout.panel_y,
        layout.panel_width,
        layout.panel_height,
        0x00151c23,
    );
    hud::fill_rect(
        dst,
        width,
        height,
        layout.panel_x,
        layout.panel_y,
        layout.panel_width,
        2 * scale,
        0x003b7a4a,
    );

    let header = format!("NDI SOURCES   {} discovered", sources.len());
    hud::draw_text(
        dst,
        width,
        height,
        layout.panel_x + padding,
        layout.panel_y + 7 * scale,
        scale,
        &header,
        hud::WHITE,
    );

    if sources.is_empty() {
        hud::draw_text(
            dst,
            width,
            height,
            layout.panel_x + padding,
            layout.row_y + padding,
            scale,
            "No NDI sources discovered yet",
            hud::AMBER,
        );
    } else {
        let max_text = layout.row_width.saturating_sub(padding * 2);
        let visible = layout.visible.min(sources.len());
        for slot in 0..visible {
            let index = layout.scroll + slot;
            if index >= sources.len() {
                break;
            }
            let source = &sources[index];
            let y = layout.row_y + slot * layout.row_height;
            let selected = index == selected_index;
            let current = active_name == Some(source.name.as_str());

            if selected {
                hud::fill_rect(
                    dst,
                    width,
                    height,
                    layout.panel_x,
                    y,
                    layout.panel_width,
                    layout.row_height,
                    0x00212e27,
                );
                hud::fill_rect(
                    dst,
                    width,
                    height,
                    layout.panel_x,
                    y,
                    3 * scale,
                    layout.row_height,
                    hud::GREEN,
                );
            }

            let marker = if current {
                "*"
            } else if selected {
                ">"
            } else {
                " "
            };
            let name = fit_text(
                &format!("{marker} {:2}. {}", index + 1, source.name),
                max_text,
                scale,
            );
            let name_color = if current { hud::GREEN } else { hud::WHITE };
            hud::draw_text(
                dst,
                width,
                height,
                layout.panel_x + padding,
                y + 3 * scale,
                scale,
                &name,
                name_color,
            );

            let mut info = match &source.url {
                Some(url) if !url.is_empty() => url.clone(),
                _ => "NDI source".to_string(),
            };
            if current {
                if let Some(stream) = stream {
                    info.push_str(&format!(
                        "  |  {}x{} {} @ {:.1} fps",
                        stream.width,
                        stream.height,
                        stream.format.name(),
                        stream.fps
                    ));
                } else {
                    info.push_str("  |  connected");
                }
            }
            let info = fit_text(&info, max_text, scale);
            hud::draw_text(
                dst,
                width,
                height,
                layout.panel_x + padding,
                y + 3 * scale + line_height,
                scale,
                &info,
                hud::GREY,
            );
        }
    }

    let footer_y = layout.row_y + layout.visible * layout.row_height + 4 * scale;
    let help = if width < 800 {
        "Up/Down  Enter  Esc  Wheel"
    } else {
        "Up/Down select   Enter open   Esc close   Wheel scroll"
    };
    hud::draw_text(
        dst,
        width,
        height,
        layout.panel_x + padding,
        footer_y,
        scale,
        help,
        hud::GREY,
    );

    if sources.len() > layout.visible {
        let first = layout.scroll + 1;
        let last = (layout.scroll + layout.visible).min(sources.len());
        let range = format!("{first}-{last} of {}", sources.len());
        let range_width = hud::text_width(&range, scale);
        hud::draw_text(
            dst,
            width,
            height,
            layout
                .panel_x
                .saturating_add(layout.panel_width)
                .saturating_sub(padding + range_width),
            footer_y,
            scale,
            &range,
            hud::WHITE,
        );
    }
}

fn format_data_rate(mbps: f32) -> String {
    if mbps >= 1000.0 {
        format!("{:.2} Gbit/s", mbps / 1000.0)
    } else if mbps >= 1.0 {
        format!("{:.1} Mbit/s", mbps)
    } else {
        format!("{:.0} kbit/s", mbps * 1000.0)
    }
}

fn format_data_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

fn draw_overlay(dst: &mut [u32], width: usize, height: usize, overlay: &Overlay) {
    let scale = overlay.scale.max(1);
    let margin = 10 * scale;
    let padding = 6 * scale;
    let line_height = (hud::font::GLYPH_HEIGHT + 2) * scale;

    // Top-left information block.
    let lines = [
        (overlay.source.as_str(), hud::WHITE),
        (overlay.detail.as_str(), hud::GREY),
        (overlay.state.as_str(), overlay.state_color),
        (overlay.data.as_str(), hud::WHITE),
    ];
    let panel_width = lines
        .iter()
        .map(|(text, _)| hud::text_width(text, scale))
        .max()
        .unwrap_or(0)
        + padding * 2;
    let panel_height = lines.len() * line_height + padding * 2;
    hud::darken_rect(
        dst,
        width,
        height,
        margin,
        margin,
        panel_width,
        panel_height,
    );

    let mut y = margin + padding;
    for (text, color) in lines {
        hud::draw_text(dst, width, height, margin + padding, y, scale, text, color);
        y += line_height;
    }

    // Top-right runtime badge. If it would collide with the info block,
    // place it underneath instead.
    let runtime_width = hud::text_width(&overlay.runtime, scale) + padding * 2;
    let runtime_x = width.saturating_sub(runtime_width + margin);
    let runtime_y = if runtime_x >= margin + panel_width + margin / 2 {
        margin
    } else {
        margin + panel_height + margin / 2
    };
    if runtime_y + line_height + padding * 2 <= height {
        hud::darken_rect(
            dst,
            width,
            height,
            runtime_x,
            runtime_y,
            runtime_width,
            line_height + padding * 2,
        );
        hud::draw_text(
            dst,
            width,
            height,
            runtime_x + padding,
            runtime_y + padding,
            scale,
            &overlay.runtime,
            hud::GREY,
        );
    }

    // Bottom-left key help.
    let help_width = hud::text_width(&overlay.help, scale) + padding * 2;
    let help_height = line_height + padding * 2;
    let help_y = height.saturating_sub(help_height + margin);
    hud::darken_rect(
        dst,
        width,
        height,
        margin,
        help_y,
        help_width.min(width),
        help_height,
    );
    hud::draw_text(
        dst,
        width,
        height,
        margin + padding,
        help_y + padding,
        scale,
        &overlay.help,
        hud::GREY,
    );

    // Bottom-right stream stats. If there is no room next to the help text,
    // stack the stats above it instead of overlapping.
    let stats_width = hud::text_width(&overlay.stats, scale)
        .max(hud::text_width(&overlay.audio, scale))
        + padding * 2;
    let stats_height = line_height * 2 + padding * 2;
    let stats_x = width.saturating_sub(stats_width + margin);
    let help_right = margin + help_width.min(width);
    let stats_y = if stats_x >= help_right + margin / 2 {
        height.saturating_sub(stats_height + margin)
    } else {
        help_y.saturating_sub(stats_height + margin / 2)
    };
    hud::darken_rect(
        dst,
        width,
        height,
        stats_x,
        stats_y,
        stats_width.min(width),
        stats_height,
    );
    hud::draw_text(
        dst,
        width,
        height,
        stats_x + padding,
        stats_y + padding,
        scale,
        &overlay.stats,
        hud::WHITE,
    );
    hud::draw_text(
        dst,
        width,
        height,
        stats_x + padding,
        stats_y + padding + line_height,
        scale,
        &overlay.audio,
        hud::GREY,
    );

    // Centre status message.
    if let Some((text, color)) = &overlay.center {
        let center_scale = (scale + 1).max(2);
        let text_width = hud::text_width(text, center_scale);
        let text_height = hud::text_height(text, center_scale);
        let x = width.saturating_sub(text_width) / 2;
        let y = height.saturating_sub(text_height) / 2;
        hud::darken_rect(
            dst,
            width,
            height,
            x.saturating_sub(padding * 2),
            y.saturating_sub(padding * 2),
            text_width + padding * 4,
            text_height + padding * 4,
        );
        hud::draw_text(dst, width, height, x, y, center_scale, text, *color);
    }
}
