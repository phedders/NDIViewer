//! Microbenchmark for the CPU conversion and scaling paths.
//!
//! ```text
//! cargo run --release --example bench
//! ```

use std::time::{Duration, Instant};

use ndi_viewer::render::{self, ScaleFilter};
use ndi_viewer::video::{ConvertOptions, Frame, PixelFormat};

fn main() {
    let width = 1920;
    let height = 1080;
    let stride = width * 2;
    let frame = Frame {
        width,
        height,
        format: PixelFormat::Uyvy,
        stride,
        data: vec![100; stride * height],
        fps_n: 60,
        fps_d: 1,
        aspect: 16.0 / 9.0,
        timestamp: 0,
        metadata: None,
        received: Instant::now(),
    };

    let mut rgb = Vec::new();
    let iterations = 50;
    let start = Instant::now();
    for _ in 0..iterations {
        frame.to_rgb(&mut rgb, &ConvertOptions::default()).unwrap();
    }
    report("UYVY 1080p -> RGB", start, iterations);

    let mut dst = vec![0u32; 1280 * 720];
    let mut scratch = Vec::new();
    let rect = render::fit_rect(width, height, 16.0 / 9.0, 1280, 720);
    let start = Instant::now();
    for _ in 0..iterations {
        render::draw_scaled(
            &rgb,
            width,
            height,
            &mut dst,
            1280,
            720,
            rect,
            ScaleFilter::Bilinear,
            &mut scratch,
        );
    }
    report("bilinear 1080p -> 720p", start, iterations);

    let start = Instant::now();
    for _ in 0..iterations {
        render::draw_scaled(
            &rgb,
            width,
            height,
            &mut dst,
            1280,
            720,
            rect,
            ScaleFilter::Nearest,
            &mut scratch,
        );
    }
    report("nearest 1080p -> 720p", start, iterations);
}

fn report(label: &str, start: Instant, iterations: u32) {
    let elapsed: Duration = start.elapsed();
    println!(
        "{label}: {:.2} ms/frame ({} iterations in {:.2?})",
        elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        iterations,
        elapsed
    );
}
