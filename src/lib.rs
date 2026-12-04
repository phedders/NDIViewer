//! `ndi-viewer` — a native Wayland/X11 viewer for NDI streams.
//!
//! The library is split into small modules so that the NDI receive path and the
//! pixel conversion code can be used independently of the window (see the
//! `probe` and `send_pattern` examples).

pub mod app;
pub mod audio;
pub mod cli;
pub mod hud;
pub mod ndi;
pub mod render;
pub mod scan;
pub mod transport;
pub mod video;

/// Version from `VERSION.txt`, validated against `Cargo.toml` by `build.rs`.
pub const VERSION: &str = env!("NDI_VIEWER_VERSION");

/// Number of worker threads to use for CPU-heavy per-pixel work.
pub(crate) fn worker_count(pixels: usize) -> usize {
    if pixels < 200_000 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4)
}
