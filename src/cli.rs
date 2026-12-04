//! Command line interface.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, ValueEnum};
use log::info;

use crate::ndi::bindings as sys;
use crate::ndi::find::{DiscoveryOptions, Finder};
use crate::ndi::loader::NdiRuntime;
use crate::render::ScaleFilter;
use crate::scan;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "ndi-viewer",
    version = env!("NDI_VIEWER_VERSION"),
    about = "Low-latency NDI viewer for Wayland and X11",
    long_about = "A native Wayland/X11 viewer for NDI video streams.\n\n\
                  Uses the installed NDI runtime (5 or 6) and therefore supports full NDI, \
                  NDI|HX2 and NDI|HX3 sources, including alpha and 10-bit formats."
)]
pub struct Args {
    /// NDI source to connect to (exact name or case-insensitive substring).
    #[arg(short, long)]
    pub source: Option<String>,

    /// List discoverable NDI sources and exit.
    #[arg(long)]
    pub list: bool,

    /// Actively scan local IPv4 networks for NDI devices and discovery servers, then exit.
    #[arg(long)]
    pub scan: bool,

    /// TCP connect timeout used by --scan, in milliseconds.
    #[arg(long, value_name = "MS", default_value_t = 150)]
    pub scan_timeout_ms: u64,

    /// Print NDI runtime / API information and exit.
    #[arg(long)]
    pub info: bool,

    /// Explicit path to libndi.so (or libndi.dylib).
    #[arg(long, value_name = "PATH")]
    pub ndi_lib: Option<PathBuf>,

    /// Do not include sources that run on this machine.
    #[arg(long)]
    pub no_local: bool,

    /// NDI discovery groups (comma separated).
    #[arg(long, value_name = "GROUPS")]
    pub groups: Option<String>,

    /// Extra IP addresses/hostnames to query for sources.
    #[arg(long, value_name = "IPS")]
    pub extra_ips: Option<String>,

    /// NDI Discovery Server address(es), comma separated (host[:port], default 5959).
    #[arg(long, value_name = "HOSTS")]
    pub discovery_server: Option<String>,

    /// Receiver colour format.
    #[arg(long, value_enum, default_value_t = ColorFormatArg::Fastest)]
    pub color_format: ColorFormatArg,

    /// Receiver bandwidth mode.
    #[arg(long, value_enum, default_value_t = BandwidthArg::Highest)]
    pub bandwidth: BandwidthArg,

    /// Disable audio output.
    #[arg(long)]
    pub no_audio: bool,

    /// Audio output device (name substring).
    #[arg(long, value_name = "NAME")]
    pub audio_device: Option<String>,

    /// Initial audio gain in dB (-60..+24).
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pub gain: f32,

    /// Start in fullscreen mode.
    #[arg(long)]
    pub fullscreen: bool,

    /// Scaling filter used when the video does not match the window size.
    #[arg(long, value_enum, default_value_t = ScaleArg::Bilinear)]
    pub scale: ScaleArg,

    /// Treat YUV input as full range (default: limited range).
    #[arg(long)]
    pub full_range: bool,

    /// Force the BT.709 matrix (default: auto by resolution).
    #[arg(long, conflicts_with = "bt601")]
    pub bt709: bool,

    /// Force the BT.601 matrix (default: auto by resolution).
    #[arg(long)]
    pub bt601: bool,

    /// Initial window size in pixels, e.g. 1280x720.
    #[arg(long, value_name = "WxH", default_value = "1280x720")]
    pub window_size: String,

    /// Seconds to wait for sources before opening the window.
    #[arg(long, default_value_t = 2)]
    pub discover_timeout: u64,

    /// Do not send program tally to the source while viewing.
    #[arg(long)]
    pub no_tally: bool,

    /// Start with the on-screen HUD visible (hidden by default).
    #[arg(long, conflicts_with = "no_hud")]
    pub hud: bool,

    /// Start with the HUD hidden; retained for compatibility (the default).
    #[arg(long, hide = true)]
    pub no_hud: bool,

    /// Increase log verbosity (-v, -vv).
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ColorFormatArg {
    /// Let the runtime choose the fastest format (UYVY or BGRA).
    Fastest,
    /// Prefer the highest quality format the source can provide (may be P216/PA16).
    Best,
    /// 8-bit 4:2:2 (UYVY), or RGBA for sources with alpha.
    Uyvy,
    /// 8-bit BGRA, or BGRX when the source has no alpha.
    Bgra,
    /// 8-bit RGBA, or RGBX when the source has no alpha.
    Rgba,
}

impl ColorFormatArg {
    pub fn to_ndi(self) -> u32 {
        match self {
            Self::Fastest => sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_fastest,
            Self::Best => sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_best,
            Self::Uyvy => sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_UYVY_RGBA,
            Self::Bgra => sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_BGRX_BGRA,
            Self::Rgba => sys::NDIlib_recv_color_format_e_NDIlib_recv_color_format_RGBX_RGBA,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BandwidthArg {
    Highest,
    Lowest,
    AudioOnly,
    MetadataOnly,
}

impl BandwidthArg {
    pub fn to_ndi(self) -> i32 {
        match self {
            Self::Highest => sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_highest,
            Self::Lowest => sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_lowest,
            Self::AudioOnly => sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_audio_only,
            Self::MetadataOnly => sys::NDIlib_recv_bandwidth_e_NDIlib_recv_bandwidth_metadata_only,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScaleArg {
    Bilinear,
    Nearest,
}

impl From<ScaleArg> for ScaleFilter {
    fn from(value: ScaleArg) -> Self {
        match value {
            ScaleArg::Bilinear => ScaleFilter::Bilinear,
            ScaleArg::Nearest => ScaleFilter::Nearest,
        }
    }
}

impl Args {
    pub fn discovery_options(&self) -> DiscoveryOptions {
        DiscoveryOptions {
            show_local_sources: !self.no_local,
            groups: self.groups.clone(),
            extra_ips: self.extra_ips.clone(),
        }
    }

    pub fn scale_filter(&self) -> ScaleFilter {
        self.scale.into()
    }

    pub fn parse_window_size(&self) -> (u32, u32) {
        parse_size(&self.window_size).unwrap_or_else(|_| {
            log::warn!(
                "invalid --window-size {:?}, using 1280x720",
                self.window_size
            );
            (1280, 720)
        })
    }
}

fn parse_size(text: &str) -> Result<(u32, u32)> {
    let (w, h) = text
        .split_once(['x', 'X'])
        .ok_or_else(|| anyhow::anyhow!("expected WxH"))?;
    let w: u32 = w.trim().parse()?;
    let h: u32 = h.trim().parse()?;
    if w < 64 || h < 64 {
        anyhow::bail!("window size must be at least 64x64");
    }
    Ok((w, h))
}

pub fn print_info(runtime: &NdiRuntime) {
    println!("ndi-viewer {}", env!("NDI_VIEWER_VERSION"));
    println!("NDI runtime : {}", runtime.version());
    println!("Runtime API : {}", runtime.era());
    println!("Library     : {}", runtime.lib_path().display());
    println!("Decoding    : {}", runtime.hx_support());
    println!(
        "Receiver    : {}",
        if runtime.era().has_native_hx3() {
            "recv_create_v3 / recv_capture_v3 (NDI 5+ compatible, HX2/HX3 native)"
        } else {
            "recv_create_v3 / recv_capture_v3"
        }
    );
}

pub fn list_sources(
    runtime: Arc<NdiRuntime>,
    options: DiscoveryOptions,
    timeout: Duration,
) -> Result<()> {
    println!(
        "Searching for NDI sources ({:.1} s)...",
        timeout.as_secs_f32()
    );
    let finder = Finder::new(runtime, &options)?;
    finder.wait_for_sources(timeout.as_millis().min(u32::MAX as u128) as u32);
    // The finder's source list is updated asynchronously by the NDI runtime;
    // give it a moment to publish everything that is already visible.
    std::thread::sleep(Duration::from_millis(300));
    let sources = finder.sources();

    if sources.is_empty() {
        println!("No NDI sources found.");
        println!(
            "Tip: check that the sender is on the same network/VLAN, use --extra-ips HOST,\n     point --discovery-server at the NDI Discovery Server, or use --groups GROUP\n     if the source is in a non-Public NDI group."
        );
    } else {
        println!("{} source(s):", sources.len());
        for (index, source) in sources.iter().enumerate() {
            match &source.url {
                Some(url) => println!("  {:2}. {}  [{}]", index + 1, source.name, url),
                None => println!("  {:2}. {}", index + 1, source.name),
            }
        }
    }
    Ok(())
}

/// Active scan of the local IPv4 networks for unicast NDI devices and
/// discovery servers. Unlike `--list`, this does not need the NDI runtime.
pub fn scan_local(timeout_ms: u64) -> Result<()> {
    let networks = scan::local_networks();
    if networks.is_empty() {
        anyhow::bail!("no local IPv4 networks found");
    }

    println!("Local networks:");
    for network in &networks {
        println!("  {:<18} {}", network.label(), network.interface);
    }

    let timeout = Duration::from_millis(timeout_ms.clamp(20, 5000));
    let cancel = Arc::new(AtomicBool::new(false));
    println!("Scanning hosts on TCP 5960/5961 (NDI) and TCP 5959 (discovery server)...");
    let result = scan::scan(&networks, timeout, cancel, |_| {});

    let ndi: Vec<_> = result.ndi_hosts().collect();
    let servers: Vec<_> = result.discovery_servers().collect();

    println!(
        "Scanned {} host(s) in {:.1}s.",
        result.scanned,
        result.elapsed.as_secs_f32()
    );
    if ndi.is_empty() {
        println!("No unicast NDI devices found.");
    } else {
        println!("NDI devices ({}):", ndi.len());
        for host in ndi {
            println!("  {:<15} TCP {}", host.ip, host.ports_label());
        }
    }
    if servers.is_empty() {
        println!("No NDI Discovery Servers found.");
    } else {
        println!("Discovery servers ({}):", servers.len());
        for host in servers {
            println!("  {}:{}", host.ip, scan::NDI_SERVER_PORT);
        }
    }
    if result.cancelled {
        println!("Scan stopped early.");
    }
    Ok(())
}

pub fn log_version(runtime: &NdiRuntime) {
    info!(
        "NDI runtime {} ({}) from {}",
        runtime.version(),
        runtime.era(),
        runtime.lib_path().display()
    );
    info!("decoding: {}", runtime.hx_support());
}
