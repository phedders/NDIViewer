//! A tiny NDI test-pattern sender used to exercise the viewer.
//!
//! ```text
//! cargo run --release --example send_pattern -- --name "NDI Viewer Test"
//! ```
//!
//! This sends full NDI (not HX); use a hardware/software HX encoder if you want
//! to test the HX2/HX3 receive path specifically.

use std::ffi::CString;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::Parser;
use ndi_viewer::ndi::bindings as sys;
use ndi_viewer::ndi::NdiRuntime;

#[derive(Parser, Debug)]
#[command(about = "Send an NDI colour-bar test pattern with a stereo tone")]
struct Args {
    #[arg(long, default_value = "NDI Viewer Test")]
    name: String,
    #[arg(long, default_value_t = 1280)]
    width: usize,
    #[arg(long, default_value_t = 720)]
    height: usize,
    #[arg(long, default_value_t = 60.0)]
    fps: f32,
    /// Stop after this many seconds (0 = run forever).
    #[arg(long, default_value_t = 0.0)]
    seconds: f32,
    #[arg(long)]
    no_audio: bool,
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    if args.width < 16 || args.height < 16 || args.width % 2 != 0 {
        bail!("width must be even and at least 16");
    }

    let runtime = NdiRuntime::load(None)?;
    let api = runtime.api();
    let Some(send_create) = api.send_create else {
        bail!("this NDI runtime has no send_create entry");
    };
    let Some(send_video) = api.send_send_video_v2 else {
        bail!("this NDI runtime has no send_send_video_v2 entry");
    };
    let Some(send_destroy) = api.send_destroy else {
        bail!("this NDI runtime has no send_destroy entry");
    };

    let name = CString::new(args.name.clone()).context("name contains NUL")?;
    let settings = sys::NDIlib_send_create_t {
        p_ndi_name: name.as_ptr(),
        p_groups: std::ptr::null(),
        // Video drives the clock; audio is submitted in step with it.
        clock_video: true,
        clock_audio: false,
    };
    // SAFETY: settings and the name string outlive the sender.
    let sender = unsafe { send_create(&settings) };
    if sender.is_null() {
        bail!("NDIlib_send_create() returned null");
    }
    log::info!(
        "sending {:?} as {}x{} @ {:.2} fps",
        args.name,
        args.width,
        args.height,
        args.fps
    );

    let frame_period = Duration::from_secs_f32(1.0 / args.fps);
    let samples_per_frame = (48_000.0 / args.fps).round().max(1.0) as usize;
    let start = Instant::now();
    let mut frame_index: u64 = 0;
    let mut video = vec![0u8; args.width * args.height * 2];
    let mut audio = vec![0f32; samples_per_frame * 2];

    loop {
        if args.seconds > 0.0 && start.elapsed().as_secs_f32() >= args.seconds {
            break;
        }

        fill_bars(&mut video, args.width, args.height, frame_index);

        let video_frame = sys::NDIlib_video_frame_v2_t {
            xres: args.width as i32,
            yres: args.height as i32,
            FourCC: sys::NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_UYVY,
            frame_rate_N: (args.fps * 1000.0).round() as i32,
            frame_rate_D: 1000,
            picture_aspect_ratio: args.width as f32 / args.height as f32,
            frame_format_type: sys::NDIlib_frame_format_type_e_NDIlib_frame_format_type_progressive,
            timecode: sys::NDIlib_send_timecode_synthesize,
            p_data: video.as_mut_ptr(),
            line_stride_in_bytes: (args.width * 2) as i32,
            p_metadata: std::ptr::null(),
            timestamp: 0,
        };
        // SAFETY: sender is valid; frame describes `video` which outlives the call.
        unsafe { send_video(sender, &video_frame) };

        if !args.no_audio {
            if let Some(send_audio) = api.send_send_audio_v3 {
                fill_tone(&mut audio, samples_per_frame, frame_index);
                let audio_frame = sys::NDIlib_audio_frame_v3_t {
                    sample_rate: 48_000,
                    no_channels: 2,
                    no_samples: samples_per_frame as i32,
                    timecode: sys::NDIlib_send_timecode_synthesize,
                    FourCC: sys::NDIlib_FourCC_audio_type_e_NDIlib_FourCC_audio_type_FLTP,
                    p_data: audio.as_mut_ptr() as *mut u8,
                    channel_stride_in_bytes: (samples_per_frame * 4) as i32,
                    p_metadata: std::ptr::null(),
                    timestamp: 0,
                };
                // SAFETY: same as above; planar L/R planes are adjacent.
                unsafe { send_audio(sender, &audio_frame) };
            }
        }

        frame_index += 1;
        let target = frame_period.mul_f64(frame_index as f64);
        let elapsed = start.elapsed();
        if target > elapsed {
            thread::sleep(target - elapsed);
        }
    }

    // SAFETY: sender was created once and is destroyed once.
    unsafe { send_destroy(sender) };
    Ok(())
}

/// 8 vertical SMPTE-like bars plus a moving marker and a luma ramp.
fn fill_bars(buffer: &mut [u8], width: usize, height: usize, frame: u64) {
    // (Y, U, V) for 75% bars in limited range.
    const BARS: [(u8, u8, u8); 8] = [
        (235, 128, 128), // white
        (210, 16, 146),  // yellow
        (170, 166, 16),  // cyan
        (145, 54, 34),   // green
        (106, 202, 222), // magenta
        (81, 90, 240),   // red
        (41, 240, 110),  // blue
        (16, 128, 128),  // black
    ];

    let bar_width = (width / BARS.len()).max(2);
    let marker_x = ((frame as usize * 9) % width) & !1;

    for y in 0..height {
        let row = &mut buffer[y * width * 2..(y + 1) * width * 2];
        for x in (0..width).step_by(2) {
            let bar = (x / bar_width).min(BARS.len() - 1);
            let (base_y, u, v) = BARS[bar];

            // A subtle vertical luma ramp keeps the test pattern from being flat.
            let ramp = ((y as i32 * 48 / height.max(1) as i32) - 24) as i16;
            let y0 = (base_y as i16 + ramp).clamp(16, 235) as u8;
            let y1 = y0;

            // Moving white marker, 2 pixels wide.
            let (y0, y1) = if x.abs_diff(marker_x) < 2 {
                (235, 235)
            } else {
                (y0, y1)
            };

            let i = x * 2;
            row[i] = u;
            row[i + 1] = y0;
            row[i + 2] = v;
            row[i + 3] = y1;
        }
    }
}

fn fill_tone(buffer: &mut [f32], samples: usize, frame: u64) {
    let (left, right) = buffer.split_at_mut(samples);
    let phase = (frame as f32 * samples as f32) / 48_000.0;
    for i in 0..samples {
        let t = phase + i as f32 / 48_000.0;
        left[i] = (t * 440.0 * std::f32::consts::TAU).sin() * 0.18;
        right[i] = (t * 880.0 * std::f32::consts::TAU).sin() * 0.18;
    }
}
