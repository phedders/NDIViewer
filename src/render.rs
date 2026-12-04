//! Aspect-ratio fitting and software scaling to the window surface.

use std::thread;

/// Which resampling filter to use when the video does not exactly match the
/// window size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScaleFilter {
    #[default]
    Bilinear,
    Nearest,
}

impl ScaleFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::Nearest => "nearest",
        }
    }
}

/// Destination rectangle inside the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rect {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Compute the largest centered rectangle with `aspect` that fits the window.
pub fn fit_rect(
    frame_width: usize,
    frame_height: usize,
    aspect: f32,
    dst_width: usize,
    dst_height: usize,
) -> Rect {
    if dst_width == 0 || dst_height == 0 || frame_width == 0 || frame_height == 0 {
        return Rect::default();
    }

    let aspect = if aspect.is_finite() && aspect > 0.01 {
        aspect as f64
    } else {
        frame_width as f64 / frame_height as f64
    };
    let window_aspect = dst_width as f64 / dst_height as f64;

    let (width, height) = if window_aspect > aspect {
        // Window is wider than the video: pillarbox.
        let height = dst_height;
        let width = (height as f64 * aspect).round() as usize;
        (width.max(1), height.max(1))
    } else {
        // Window is taller than the video: letterbox.
        let width = dst_width;
        let height = (width as f64 / aspect).round() as usize;
        (width.max(1), height.max(1))
    };
    let width = width.min(dst_width);
    let height = height.min(dst_height);

    Rect {
        x: (dst_width - width) / 2,
        y: (dst_height - height) / 2,
        width,
        height,
    }
}

/// Scale `src` (tightly packed `0RGB`, `sw` x `sh`) into the destination
/// rectangle of `dst` (`dw` x `dh`). The rest of the destination is cleared to
/// black. `scratch` is reused between frames to avoid allocations.
pub fn draw_scaled(
    src: &[u32],
    sw: usize,
    sh: usize,
    dst: &mut [u32],
    dw: usize,
    dh: usize,
    rect: Rect,
    filter: ScaleFilter,
    scratch: &mut Vec<u32>,
) {
    if dst.len() < dw * dh {
        return;
    }
    dst[..dw * dh].fill(0);
    if rect.is_empty() || sw == 0 || sh == 0 || src.len() < sw * sh {
        return;
    }

    let rect = Rect {
        x: rect.x.min(dw.saturating_sub(1)),
        y: rect.y.min(dh.saturating_sub(1)),
        width: rect.width.min(dw - rect.x),
        height: rect.height.min(dh - rect.y),
    };
    if rect.is_empty() {
        return;
    }

    // Exact size: a straight row copy is both faster and pixel-perfect.
    if rect.width == sw && rect.height == sh && rect.x + rect.width <= dw {
        for y in 0..sh {
            let src_row = &src[y * sw..(y + 1) * sw];
            let dst_row = &mut dst[(rect.y + y) * dw + rect.x..][..sw];
            dst_row.copy_from_slice(src_row);
        }
        return;
    }

    match filter {
        ScaleFilter::Nearest => draw_nearest(src, sw, sh, dst, dw, rect),
        ScaleFilter::Bilinear => draw_bilinear(src, sw, sh, dst, dw, rect, scratch),
    }
}

fn draw_nearest(src: &[u32], sw: usize, sh: usize, dst: &mut [u32], dw: usize, rect: Rect) {
    // Precompute the source column for each destination column.
    let xmap: Vec<usize> = (0..rect.width)
        .map(|x| ((x as u64 * sw as u64) / rect.width as u64) as usize)
        .map(|x| x.min(sw - 1))
        .collect();

    for y in 0..rect.height {
        let sy = ((y as u64 * sh as u64) / rect.height as u64) as usize;
        let sy = sy.min(sh - 1);
        let src_row = &src[sy * sw..(sy + 1) * sw];
        let dst_row = &mut dst[(rect.y + y) * dw + rect.x..][..rect.width];
        for (out, &sx) in dst_row.iter_mut().zip(xmap.iter()) {
            *out = src_row[sx];
        }
    }
}

fn draw_bilinear(
    src: &[u32],
    sw: usize,
    sh: usize,
    dst: &mut [u32],
    dw: usize,
    rect: Rect,
    scratch: &mut Vec<u32>,
) {
    let rw = rect.width;
    let rh = rect.height;

    // Horizontal map: (x0, x1, fraction 0..=256)
    let xmap: Vec<(usize, usize, u32)> = (0..rw)
        .map(|x| {
            let pos = (x as u64 * (sw - 1) as u64 * 256) / (rw.max(2) - 1) as u64;
            let x0 = (pos / 256) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            (x0, x1, (pos % 256) as u32)
        })
        .collect();

    // Vertical map: (y0, y1, fraction 0..=256)
    let ymap: Vec<(usize, usize, u32)> = (0..rh)
        .map(|y| {
            let pos = (y as u64 * (sh - 1) as u64 * 256) / (rh.max(2) - 1) as u64;
            let y0 = (pos / 256) as usize;
            let y1 = (y0 + 1).min(sh - 1);
            (y0, y1, (pos % 256) as u32)
        })
        .collect();

    scratch.clear();
    scratch.resize(rw * sh, 0);

    // Horizontal scaling of every source row. This is the bulk of the work, so
    // it is split over a few threads for large frames.
    let workers = crate::worker_count(rw * sh + rw * rh);
    if workers > 1 {
        horizontal_parallel(src, sw, sh, scratch, rw, &xmap, workers);
        vertical_parallel(dst, dw, rect, scratch, rw, &ymap, workers);
    } else {
        horizontal_serial(src, sw, sh, scratch, rw, &xmap);
        vertical_serial(dst, dw, rect, scratch, rw, &ymap);
    }
}

fn horizontal_serial(
    src: &[u32],
    sw: usize,
    sh: usize,
    scratch: &mut [u32],
    rw: usize,
    xmap: &[(usize, usize, u32)],
) {
    for y in 0..sh {
        let src_row = &src[y * sw..(y + 1) * sw];
        let out_row = &mut scratch[y * rw..(y + 1) * rw];
        for (out, &(x0, x1, fx)) in out_row.iter_mut().zip(xmap.iter()) {
            *out = lerp_pixel(src_row[x0], src_row[x1], fx);
        }
    }
}

fn horizontal_parallel(
    src: &[u32],
    sw: usize,
    sh: usize,
    scratch: &mut [u32],
    rw: usize,
    xmap: &[(usize, usize, u32)],
    workers: usize,
) {
    let band = sh.div_ceil(workers);
    thread::scope(|scope| {
        for (index, band_slice) in scratch.chunks_mut(rw * band).enumerate() {
            let src = &src;
            let xmap = &xmap;
            scope.spawn(move || {
                let first_row = index * band;
                for (local, out_row) in band_slice.chunks_mut(rw).enumerate() {
                    let y = first_row + local;
                    if y >= sh {
                        break;
                    }
                    let src_row = &src[y * sw..(y + 1) * sw];
                    for (out, &(x0, x1, fx)) in out_row.iter_mut().zip(xmap.iter()) {
                        *out = lerp_pixel(src_row[x0], src_row[x1], fx);
                    }
                }
            });
        }
    });
}

fn vertical_serial(
    dst: &mut [u32],
    dw: usize,
    rect: Rect,
    scratch: &[u32],
    rw: usize,
    ymap: &[(usize, usize, u32)],
) {
    for (y, &(y0, y1, fy)) in ymap.iter().enumerate() {
        let top = &scratch[y0 * rw..(y0 + 1) * rw];
        let bottom = &scratch[y1 * rw..(y1 + 1) * rw];
        let out_row = &mut dst[(rect.y + y) * dw + rect.x..][..rw];
        for ((out, &a), &b) in out_row.iter_mut().zip(top.iter()).zip(bottom.iter()) {
            *out = lerp_pixel(a, b, fy);
        }
    }
}

fn vertical_parallel(
    dst: &mut [u32],
    dw: usize,
    rect: Rect,
    scratch: &[u32],
    rw: usize,
    ymap: &[(usize, usize, u32)],
    workers: usize,
) {
    let rows_start = rect.y * dw;
    let rows_end = (rect.y + rect.height) * dw;
    let rows = &mut dst[rows_start..rows_end];
    let band = rect.height.div_ceil(workers);

    thread::scope(|scope| {
        for (index, band_slice) in rows.chunks_mut(dw * band).enumerate() {
            let scratch = &scratch;
            let ymap = &ymap;
            scope.spawn(move || {
                let first_row = index * band;
                for (local, out_row) in band_slice.chunks_mut(dw).enumerate() {
                    let y = first_row + local;
                    if y >= ymap.len() {
                        break;
                    }
                    let (y0, y1, fy) = ymap[y];
                    let top = &scratch[y0 * rw..(y0 + 1) * rw];
                    let bottom = &scratch[y1 * rw..(y1 + 1) * rw];
                    let visible = &mut out_row[rect.x..rect.x + rw];
                    for ((out, &a), &b) in visible.iter_mut().zip(top.iter()).zip(bottom.iter()) {
                        *out = lerp_pixel(a, b, fy);
                    }
                }
            });
        }
    });
}

#[inline(always)]
fn lerp_pixel(a: u32, b: u32, t: u32) -> u32 {
    // t is 0..=256. The result of an interpolation is always in 0..=255, so
    // no clamping is needed; this keeps the inner loop branch-free.
    let t = t as i32;
    let ar = ((a >> 16) & 0xff) as i32;
    let ag = ((a >> 8) & 0xff) as i32;
    let ab = (a & 0xff) as i32;
    let r = ar + (((((b >> 16) & 0xff) as i32) - ar) * t >> 8);
    let g = ag + (((((b >> 8) & 0xff) as i32) - ag) * t >> 8);
    let bl = ab + ((((b & 0xff) as i32) - ab) * t >> 8);
    ((r as u32) << 16) | ((g as u32) << 8) | bl as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_wide_video_with_letterbox() {
        let r = fit_rect(1920, 1080, 16.0 / 9.0, 1600, 1000);
        assert_eq!(r.width, 1600);
        assert_eq!(r.height, 900);
        assert_eq!(r.x, 0);
        assert_eq!(r.y, 50);
    }

    #[test]
    fn fits_tall_video_with_pillarbox() {
        let r = fit_rect(1080, 1920, 1080.0 / 1920.0, 1600, 1000);
        assert_eq!(r.height, 1000);
        assert_eq!(r.width, 563);
        assert_eq!(r.x, 518);
        assert_eq!(r.y, 0);
    }

    #[test]
    fn exact_copy_preserves_pixels() {
        let src = vec![0x0011_2233, 0x0044_5566, 0x0077_8899, 0x00aa_bbcc];
        let mut dst = vec![0xffff_ffff; 4];
        let mut scratch = Vec::new();
        draw_scaled(
            &src,
            2,
            2,
            &mut dst,
            2,
            2,
            Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            ScaleFilter::Bilinear,
            &mut scratch,
        );
        assert_eq!(src, dst);
    }
}
