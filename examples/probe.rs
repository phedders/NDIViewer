//! Headless NDI receive probe: verifies the receiver and pixel conversion
//! without opening a window.
//!
//! ```text
//! cargo run --release --example probe -- --source "NDI Viewer Test" --save /tmp/frame.ppm
//! ```

use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Parser;
use ndi_viewer::ndi::find::{DiscoveryOptions, Finder, Source};
use ndi_viewer::ndi::recv::{self, ReceiverConfig, ReceiverEvent};
use ndi_viewer::ndi::NdiRuntime;
use ndi_viewer::video::ConvertOptions;

#[derive(Parser, Debug)]
#[command(about = "Receive one NDI frame and print/save it")]
struct Args {
    /// Source name (exact or substring), resolved through discovery.
    #[arg(short, long, required_unless_present = "url")]
    source: Option<String>,
    /// Direct NDI endpoint (host:port), bypassing discovery.
    #[arg(long, conflicts_with = "source")]
    url: Option<String>,
    /// Seconds to wait for a frame.
    #[arg(long, default_value_t = 10.0)]
    timeout: f32,
    /// Where to write the first frame as binary PPM (P6).
    #[arg(long)]
    save: Option<String>,
    /// Measure receive rate and conversion time for this many seconds.
    #[arg(long, default_value_t = 0.0)]
    measure: f32,
    #[arg(long, default_value_t = false)]
    full_range: bool,
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    let runtime = NdiRuntime::load(None)?;

    let source = if let Some(url) = args.url.clone() {
        log::info!("using direct endpoint {url}");
        Source {
            name: String::new(),
            url: Some(url),
        }
    } else {
        let wanted = args.source.clone().unwrap_or_default();
        // Resolve partial names against discovery so that `--source "Camera"`
        // works even though NDI's real source name includes the machine name.
        // Discovery is asynchronous, so poll until the source shows up.
        let resolved = {
            let finder = Finder::new(Arc::clone(&runtime), &DiscoveryOptions::default())?;
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut found = None;
            while Instant::now() < deadline {
                finder.wait_for_sources(200);
                found = finder
                    .sources()
                    .into_iter()
                    .find(|source| source.matches(&wanted));
                if found.is_some() {
                    break;
                }
            }
            found
        };
        match resolved {
            Some(source) => {
                log::info!("resolved {:?} to {:?}", wanted, source.name);
                source
            }
            None => {
                log::warn!(
                    "{:?} not found in discovery; trying it as an exact name",
                    wanted
                );
                Source {
                    name: wanted,
                    url: None,
                }
            }
        }
    };

    let sink: recv::EventSink = Arc::new(|event| match event {
        ReceiverEvent::Connected { source } => log::info!("connected: {source}"),
        ReceiverEvent::VideoFormat {
            width,
            height,
            format,
            fps,
        } => log::info!("video: {width}x{height} {} @ {fps:.2} fps", format.name()),
        ReceiverEvent::AudioFormat {
            sample_rate,
            channels,
        } => log::info!("audio: {sample_rate} Hz {channels} ch"),
        ReceiverEvent::ConnectionState { connections, .. } => {
            log::info!("connections: {connections}")
        }
        ReceiverEvent::Error(message) => log::warn!("receiver: {message}"),
        _ => {}
    });

    let config = ReceiverConfig {
        audio: None,
        receiver_name: Some("ndi-viewer probe".to_string()),
        ..ReceiverConfig::default()
    };
    let handle = recv::spawn(runtime, source, config, sink)?;

    let deadline = Instant::now() + Duration::from_secs_f32(args.timeout.max(0.1));
    let frame = loop {
        if let Some(frame) = handle.take_frame() {
            break frame;
        }
        if Instant::now() >= deadline {
            bail!("no video frame received within {:?}", args.timeout);
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    log::info!(
        "frame: {}x{} {} stride {} bytes {} fps {:.2}",
        frame.width,
        frame.height,
        frame.format.name(),
        frame.stride,
        frame.data.len(),
        frame.fps()
    );

    let mut rgb = Vec::new();
    frame.to_rgb(
        &mut rgb,
        &ConvertOptions {
            full_range: args.full_range,
            ..ConvertOptions::default()
        },
    )?;

    let mut sum = [0u64; 3];
    for pixel in &rgb {
        sum[0] += ((pixel >> 16) & 0xff) as u64;
        sum[1] += ((pixel >> 8) & 0xff) as u64;
        sum[2] += (pixel & 0xff) as u64;
    }
    let count = rgb.len().max(1) as u64;
    log::info!(
        "mean RGB: ({:.1}, {:.1}, {:.1})",
        sum[0] as f64 / count as f64,
        sum[1] as f64 / count as f64,
        sum[2] as f64 / count as f64
    );

    if let Some(path) = &args.save {
        let file = File::create(path).with_context(|| format!("creating {path}"))?;
        let mut out = BufWriter::new(file);
        write!(out, "P6\n{} {}\n255\n", frame.width, frame.height)?;
        let mut bytes = Vec::with_capacity(rgb.len() * 3);
        for pixel in &rgb {
            bytes.push(((pixel >> 16) & 0xff) as u8);
            bytes.push(((pixel >> 8) & 0xff) as u8);
            bytes.push((pixel & 0xff) as u8);
        }
        out.write_all(&bytes)?;
        out.flush()?;
        log::info!("wrote {path}");
    }

    if args.measure > 0.0 {
        let measure_start = Instant::now();
        let duration = Duration::from_secs_f32(args.measure);
        let mut frames = 0u64;
        let mut convert_total = Duration::ZERO;
        while measure_start.elapsed() < duration {
            if let Some(frame) = handle.take_frame() {
                frames += 1;
                let before = Instant::now();
                let mut rgb = Vec::new();
                if frame.to_rgb(&mut rgb, &ConvertOptions::default()).is_ok() {
                    convert_total += before.elapsed();
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let elapsed = measure_start.elapsed().as_secs_f32();
        log::info!(
            "measured {:.1} fps over {:.1}s; average conversion {:.2} ms",
            frames as f32 / elapsed,
            elapsed,
            convert_total.as_secs_f64() * 1000.0 / frames.max(1) as f64
        );
    }

    Ok(())
}
