//! NDI video frame storage and YUV/RGB conversion.
//!
//! The NDI SDK hands out a pointer into its internal buffers which is only
//! valid until the next capture call, so the receiver copies each frame into a
//! [`Frame`]. Conversion to the `0RGB` pixel format used by the window surface
//! happens on the UI thread, only for frames that are actually displayed.

use std::time::Instant;

use anyhow::{bail, Result};

use crate::ndi::bindings as sys;

/// Pixel layout of an NDI video frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 8-bit 4:2:2, `U Y0 V Y1`.
    Uyvy,
    /// 8-bit 4:2:2 with a trailing 8-bit alpha plane.
    Uyva,
    /// 16-bit semi-planar 4:2:2 (10/12-bit sources).
    P216,
    /// 16-bit semi-planar 4:2:2 with a trailing 16-bit alpha plane.
    Pa16,
    /// 8-bit planar 4:2:0, Y Cr Cb.
    Yv12,
    /// 8-bit planar 4:2:0, Y Cb Cr.
    I420,
    /// 8-bit semi-planar 4:2:0, Y then interleaved CbCr.
    Nv12,
    /// 8-bit BGRA.
    Bgra,
    /// 8-bit BGRX (alpha assumed opaque).
    Bgrx,
    /// 8-bit RGBA.
    Rgba,
    /// 8-bit RGBX (alpha assumed opaque).
    Rgbx,
    /// Anything else (compressed HX payloads, new FourCCs, ...).
    Unknown(u32),
}

impl Default for PixelFormat {
    fn default() -> Self {
        Self::Unknown(0)
    }
}

impl PixelFormat {
    pub fn from_fourcc(fourcc: u32) -> Self {
        use sys::*;
        match fourcc {
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_UYVY => Self::Uyvy,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_UYVA => Self::Uyva,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_P216 => Self::P216,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_PA16 => Self::Pa16,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_YV12 => Self::Yv12,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_I420 => Self::I420,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_NV12 => Self::Nv12,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_BGRA => Self::Bgra,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_BGRX => Self::Bgrx,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_RGBA => Self::Rgba,
            v if v == NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_RGBX => Self::Rgbx,
            other => Self::Unknown(other),
        }
    }

    pub fn fourcc(self) -> u32 {
        use sys::*;
        match self {
            Self::Uyvy => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_UYVY,
            Self::Uyva => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_UYVA,
            Self::P216 => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_P216,
            Self::Pa16 => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_PA16,
            Self::Yv12 => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_YV12,
            Self::I420 => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_I420,
            Self::Nv12 => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_NV12,
            Self::Bgra => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_BGRA,
            Self::Bgrx => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_BGRX,
            Self::Rgba => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_RGBA,
            Self::Rgbx => NDIlib_FourCC_video_type_e_NDIlib_FourCC_video_type_RGBX,
            Self::Unknown(v) => v,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Uyvy => "UYVY",
            Self::Uyva => "UYVA",
            Self::P216 => "P216",
            Self::Pa16 => "PA16",
            Self::Yv12 => "YV12",
            Self::I420 => "I420",
            Self::Nv12 => "NV12",
            Self::Bgra => "BGRA",
            Self::Bgrx => "BGRX",
            Self::Rgba => "RGBA",
            Self::Rgbx => "RGBX",
            Self::Unknown(_) => "unknown",
        }
    }

    /// Number of bytes NDI allocates for one frame, given the line stride.
    pub fn buffer_size(self, stride: usize, height: usize) -> Option<usize> {
        let stride = stride.max(1);
        let chroma_rows = height.div_ceil(2);
        match self {
            Self::Uyvy | Self::Bgra | Self::Bgrx | Self::Rgba | Self::Rgbx => {
                stride.checked_mul(height)
            }
            Self::Uyva => {
                let luma = stride.checked_mul(height)?;
                let alpha = (stride / 2).checked_mul(height)?;
                luma.checked_add(alpha)
            }
            Self::P216 => stride.checked_mul(height)?.checked_mul(2),
            Self::Pa16 => stride.checked_mul(height)?.checked_mul(3),
            Self::Yv12 | Self::I420 => {
                let luma = stride.checked_mul(height)?;
                let chroma = (stride / 2).checked_mul(chroma_rows)?.checked_mul(2)?;
                luma.checked_add(chroma)
            }
            Self::Nv12 => {
                let luma = stride.checked_mul(height)?;
                let chroma = stride.checked_mul(chroma_rows)?;
                luma.checked_add(chroma)
            }
            Self::Unknown(_) => None,
        }
    }

    pub fn is_yuv(self) -> bool {
        matches!(
            self,
            Self::Uyvy
                | Self::Uyva
                | Self::P216
                | Self::Pa16
                | Self::Yv12
                | Self::I420
                | Self::Nv12
        )
    }
}

/// One copied NDI video frame.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub format: PixelFormat,
    pub stride: usize,
    pub data: Vec<u8>,
    pub fps_n: u32,
    pub fps_d: u32,
    /// Display aspect ratio reported by the source (0 = square pixels).
    pub aspect: f32,
    pub timestamp: i64,
    pub metadata: Option<String>,
    pub received: Instant,
}

impl Frame {
    pub fn display_aspect(&self) -> f32 {
        if self.aspect.is_finite() && self.aspect > 0.01 {
            self.aspect
        } else if self.height > 0 {
            self.width as f32 / self.height as f32
        } else {
            16.0 / 9.0
        }
    }

    pub fn fps(&self) -> f32 {
        if self.fps_d == 0 {
            0.0
        } else {
            self.fps_n as f32 / self.fps_d as f32
        }
    }

    /// Convert the frame to packed `0RGB` pixels (as expected by softbuffer).
    pub fn to_rgb(&self, out: &mut Vec<u32>, options: &ConvertOptions) -> Result<()> {
        let pixels = self.width.checked_mul(self.height).unwrap_or(0);
        if pixels == 0 {
            bail!("empty video frame ({}x{})", self.width, self.height);
        }
        if self.stride == 0 {
            bail!("video frame has a zero line stride");
        }
        if matches!(self.format, PixelFormat::Unknown(_)) {
            bail!(
                "unsupported/compressed video format FourCC 0x{:08x}",
                self.format.fourcc()
            );
        }
        if self.format.is_yuv() && self.width % 2 != 0 {
            // NDI's 4:2:2 and 4:2:0 layouts address pixels in pairs.
            bail!(
                "{} frame has an odd width ({})",
                self.format.name(),
                self.width
            );
        }

        self.validate()?;

        out.clear();
        out.resize(pixels, 0);

        let tables = YuvTables::new(
            options.effective_color_space(self.height),
            options.full_range,
        );
        let workers = crate::worker_count(pixels);
        if workers <= 1 || self.height < workers * 8 {
            self.convert_rows(out, &tables, 0, self.height);
        } else {
            // Rows are independent, so split them over a few scoped threads.
            let width = self.width;
            let band = self.height.div_ceil(workers);
            std::thread::scope(|scope| {
                for (index, band_out) in out.chunks_mut(width * band).enumerate() {
                    let rows = band_out.len() / width;
                    if rows == 0 {
                        continue;
                    }
                    let y_start = index * band;
                    let tables = &tables;
                    let frame = &*self;
                    scope.spawn(move || frame.convert_rows(band_out, tables, y_start, rows));
                }
            });
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        let needed = self
            .format
            .buffer_size(self.stride, self.height)
            .unwrap_or(0);
        self.ensure(needed)?;

        match self.format {
            PixelFormat::Uyvy | PixelFormat::Uyva if self.stride < self.width * 2 => {
                bail!(
                    "{} stride {} is smaller than {} pixels",
                    self.format.name(),
                    self.stride,
                    self.width
                );
            }
            PixelFormat::P216 | PixelFormat::Pa16 if self.stride < self.width * 2 => {
                bail!(
                    "{} stride {} is smaller than {} 16-bit pixels",
                    self.format.name(),
                    self.stride,
                    self.width
                );
            }
            PixelFormat::Bgra | PixelFormat::Bgrx | PixelFormat::Rgba | PixelFormat::Rgbx
                if self.stride < self.width * 4 =>
            {
                bail!(
                    "{} stride {} is smaller than {} packed pixels",
                    self.format.name(),
                    self.stride,
                    self.width
                );
            }
            _ => {}
        }
        Ok(())
    }

    fn ensure(&self, needed: usize) -> Result<()> {
        if self.data.len() < needed {
            bail!(
                "truncated {} frame: have {} bytes, need {} (stride {}, {}x{})",
                self.format.name(),
                self.data.len(),
                needed,
                self.stride,
                self.width,
                self.height
            );
        }
        Ok(())
    }

    fn convert_rows(&self, out: &mut [u32], tables: &YuvTables, y_start: usize, rows: usize) {
        match self.format {
            PixelFormat::Uyvy => self.convert_uyvy(out, tables, false, y_start, rows),
            PixelFormat::Uyva => self.convert_uyvy(out, tables, true, y_start, rows),
            PixelFormat::P216 => self.convert_p216(out, tables, false, y_start, rows),
            PixelFormat::Pa16 => self.convert_p216(out, tables, true, y_start, rows),
            PixelFormat::Yv12 => self.convert_420(out, tables, ChromaOrder::CrCb, y_start, rows),
            PixelFormat::I420 => self.convert_420(out, tables, ChromaOrder::CbCr, y_start, rows),
            PixelFormat::Nv12 => self.convert_nv12(out, tables, y_start, rows),
            PixelFormat::Bgra => self.convert_rgba_like(out, true, true, y_start, rows),
            PixelFormat::Bgrx => self.convert_rgba_like(out, true, false, y_start, rows),
            PixelFormat::Rgba => self.convert_rgba_like(out, false, true, y_start, rows),
            PixelFormat::Rgbx => self.convert_rgba_like(out, false, false, y_start, rows),
            PixelFormat::Unknown(_) => unreachable!(),
        }
    }

    fn convert_uyvy(
        &self,
        out: &mut [u32],
        tables: &YuvTables,
        alpha: bool,
        y_start: usize,
        rows: usize,
    ) {
        let w = self.width;
        let stride = self.stride;
        let alpha_stride = (stride / 2).max(w);
        let alpha_plane = stride * self.height;

        for y in y_start..y_start + rows {
            let local = y - y_start;
            let row = &self.data[y * stride..y * stride + w * 2];
            let dst = &mut out[local * w..(local + 1) * w];

            if !alpha {
                // Fast path: one UYVY macro-pixel (4 bytes) -> two RGB pixels.
                for (pair, out_pair) in row.chunks_exact(4).zip(dst.chunks_exact_mut(2)) {
                    let u = pair[0];
                    let y0 = pair[1];
                    let v = pair[2];
                    let y1 = pair[3];
                    out_pair[0] = tables.rgb(y0, u, v);
                    out_pair[1] = tables.rgb(y1, u, v);
                }
            } else {
                let alpha_row =
                    &self.data[alpha_plane + y * alpha_stride..alpha_plane + y * alpha_stride + w];
                for ((pair, out_pair), &a) in row
                    .chunks_exact(4)
                    .zip(dst.chunks_exact_mut(2))
                    .zip(alpha_row.iter())
                {
                    let u = pair[0];
                    let y0 = pair[1];
                    let v = pair[2];
                    let y1 = pair[3];
                    out_pair[0] = premultiply(tables.rgb(y0, u, v), a);
                    out_pair[1] = premultiply(tables.rgb(y1, u, v), a);
                }
            }
        }
    }

    fn convert_p216(
        &self,
        out: &mut [u32],
        tables: &YuvTables,
        alpha: bool,
        y_start: usize,
        rows: usize,
    ) {
        let w = self.width;
        let stride = self.stride;
        let luma = &self.data[..stride * self.height];
        let uv = &self.data[stride * self.height..];
        let alpha_plane = stride * self.height * 2;

        for y in y_start..y_start + rows {
            let local = y - y_start;
            let yrow = &luma[y * stride..y * stride + stride];
            let uvrow = &uv[y * stride..y * stride + stride];
            let dst = &mut out[local * w..(local + 1) * w];
            for x in 0..w {
                let y16 = u16::from_ne_bytes([yrow[x * 2], yrow[x * 2 + 1]]) >> 8;
                let uvx = (x / 2) * 4;
                let u16v = u16::from_ne_bytes([uvrow[uvx], uvrow[uvx + 1]]) >> 8;
                let v16v = u16::from_ne_bytes([uvrow[uvx + 2], uvrow[uvx + 3]]) >> 8;
                let mut p = tables.rgb(y16 as u8, u16v as u8, v16v as u8);
                if alpha {
                    let off = alpha_plane + y * stride + x * 2;
                    let a = (u16::from_ne_bytes([self.data[off], self.data[off + 1]]) >> 8) as u8;
                    p = premultiply(p, a);
                }
                dst[x] = p;
            }
        }
    }

    fn convert_420(
        &self,
        out: &mut [u32],
        tables: &YuvTables,
        order: ChromaOrder,
        y_start: usize,
        rows: usize,
    ) {
        let w = self.width;
        let h = self.height;
        let stride = self.stride;
        let cstride = stride / 2;
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let luma = &self.data[..stride * h];
        let (plane0, plane1) = match order {
            ChromaOrder::CbCr => (
                &self.data[stride * h..stride * h + cstride * ch],
                &self.data[stride * h + cstride * ch..],
            ),
            ChromaOrder::CrCb => (
                &self.data[stride * h + cstride * ch..],
                &self.data[stride * h..stride * h + cstride * ch],
            ),
        };

        for y in y_start..y_start + rows {
            let local = y - y_start;
            let yrow = &luma[y * stride..y * stride + stride];
            let cbrow = &plane0[(y / 2) * cstride..(y / 2) * cstride + cstride];
            let crrow = &plane1[(y / 2) * cstride..(y / 2) * cstride + cstride];
            let dst = &mut out[local * w..(local + 1) * w];
            for x in 0..w {
                let cx = x / 2;
                if cx >= cw || cx >= cstride {
                    break;
                }
                dst[x] = tables.rgb(yrow[x], cbrow[cx], crrow[cx]);
            }
        }
    }

    fn convert_nv12(&self, out: &mut [u32], tables: &YuvTables, y_start: usize, rows: usize) {
        let w = self.width;
        let h = self.height;
        let stride = self.stride;
        let cw = w.div_ceil(2);
        let luma = &self.data[..stride * h];
        let uv = &self.data[stride * h..];

        for y in y_start..y_start + rows {
            let local = y - y_start;
            let yrow = &luma[y * stride..y * stride + stride];
            let uvrow = &uv[(y / 2) * stride..(y / 2) * stride + stride];
            let dst = &mut out[local * w..(local + 1) * w];
            for x in 0..w {
                let cx = x / 2;
                if cx >= cw || cx * 2 + 1 >= stride {
                    break;
                }
                let u = uvrow[cx * 2];
                let v = uvrow[cx * 2 + 1];
                dst[x] = tables.rgb(yrow[x], u, v);
            }
        }
    }

    fn convert_rgba_like(
        &self,
        out: &mut [u32],
        bgra: bool,
        has_alpha: bool,
        y_start: usize,
        rows: usize,
    ) {
        let w = self.width;
        let stride = self.stride;

        for y in y_start..y_start + rows {
            let local = y - y_start;
            let row = &self.data[y * stride..y * stride + stride];
            let dst = &mut out[local * w..(local + 1) * w];
            for x in 0..w {
                let i = x * 4;
                let (r, g, b) = if bgra {
                    (row[i + 2], row[i + 1], row[i])
                } else {
                    (row[i], row[i + 1], row[i + 2])
                };
                let mut p = (r as u32) << 16 | (g as u32) << 8 | b as u32;
                if has_alpha {
                    p = premultiply(p, row[i + 3]);
                }
                dst[x] = p;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ChromaOrder {
    CbCr,
    CrCb,
}

/// Colour matrix. NDI does not signal this, so we use resolution as a heuristic
/// (HD and above: BT.709, SD: BT.601) unless the user overrides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorSpace {
    #[default]
    Auto,
    Bt601,
    Bt709,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ConvertOptions {
    pub color_space: ColorSpace,
    pub full_range: bool,
}

impl ConvertOptions {
    fn effective_color_space(&self, height: usize) -> ColorSpace {
        match self.color_space {
            ColorSpace::Auto => {
                if height >= 720 {
                    ColorSpace::Bt709
                } else {
                    ColorSpace::Bt601
                }
            }
            other => other,
        }
    }
}

#[inline]
fn premultiply(rgb: u32, alpha: u8) -> u32 {
    if alpha == 255 {
        return rgb;
    }
    let a = alpha as u32;
    let r = ((rgb >> 16) & 0xff) * a / 255;
    let g = ((rgb >> 8) & 0xff) * a / 255;
    let b = (rgb & 0xff) * a / 255;
    (r << 16) | (g << 8) | b
}

/// Fixed-point YCbCr -> RGB lookup tables.
struct YuvTables {
    y: [i32; 256],
    rv: [i32; 256],
    gu: [i32; 256],
    gv: [i32; 256],
    bu: [i32; 256],
}

impl YuvTables {
    fn new(space: ColorSpace, full_range: bool) -> Self {
        let (rv_c, gu_c, gv_c, bu_c) = match space {
            ColorSpace::Bt709 => (1.5748, -0.187_324, -0.468_124, 1.8556),
            _ => (1.402, -0.344_136, -0.714_136, 1.772),
        };
        let y_scale = if full_range { 1.0 } else { 255.0 / 219.0 };
        let c_scale = if full_range { 1.0 } else { 255.0 / 224.0 };

        let mut tables = Self {
            y: [0; 256],
            rv: [0; 256],
            gu: [0; 256],
            gv: [0; 256],
            bu: [0; 256],
        };
        for i in 0..256 {
            let y = if full_range {
                i as f32
            } else {
                (i as f32 - 16.0) * y_scale
            };
            tables.y[i] = y.round().clamp(0.0, 255.0) as i32;
            let c = (i as f32 - 128.0) * c_scale;
            tables.rv[i] = (rv_c * c).round() as i32;
            tables.gu[i] = (gu_c * c).round() as i32;
            tables.gv[i] = (gv_c * c).round() as i32;
            tables.bu[i] = (bu_c * c).round() as i32;
        }
        tables
    }

    #[inline]
    fn rgb(&self, y: u8, u: u8, v: u8) -> u32 {
        let y = self.y[y as usize];
        let r = (y + self.rv[v as usize]).clamp(0, 255) as u32;
        let g = (y + self.gu[u as usize] + self.gv[v as usize]).clamp(0, 255) as u32;
        let b = (y + self.bu[u as usize]).clamp(0, 255) as u32;
        (r << 16) | (g << 8) | b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(format: PixelFormat, w: usize, h: usize, stride: usize, data: Vec<u8>) -> Frame {
        Frame {
            width: w,
            height: h,
            format,
            stride,
            data,
            fps_n: 60,
            fps_d: 1,
            aspect: 0.0,
            timestamp: 0,
            metadata: None,
            received: Instant::now(),
        }
    }

    #[test]
    fn uyvy_grey_white_black() {
        // 4 pixels: two YUV pairs. Limited-range white Y=235 U=V=128.
        let data = vec![128, 16, 128, 16, 128, 235, 128, 235];
        let f = frame(PixelFormat::Uyvy, 4, 1, 8, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        assert_eq!(out[0], 0);
        assert_eq!(out[1], 0);
        assert!(out[2] > 0xf0f0f0, "got {:06x}", out[2]);
        assert!(out[3] > 0xf0f0f0, "got {:06x}", out[3]);
    }

    #[test]
    fn uyva_alpha_is_applied() {
        // 2x1 white UYVA (limited range), alpha 128 on both pixels.
        let stride = 4;
        let mut data = vec![128, 235, 128, 235];
        data.extend_from_slice(&[128, 128]);
        let f = frame(PixelFormat::Uyva, 2, 1, stride, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        // 235 -> ~255, premultiplied by 128/255 -> ~128.
        for pixel in out {
            let r = (pixel >> 16) & 0xff;
            assert!((100..=160).contains(&r), "got {pixel:06x}");
        }
    }

    #[test]
    fn p216_white_and_black() {
        // 2x1: white 16-bit (0xEB00), black 16-bit (0x1000).
        let stride = 4;
        let mut data = vec![0x00, 0xeb, 0x00, 0x10];
        // Cb=Cr=0x8000 for both pixels.
        data.extend_from_slice(&[0x00, 0x80, 0x00, 0x80]);
        let f = frame(PixelFormat::P216, 2, 1, stride, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        assert!(out[0] > 0xf0f0f0, "got {:06x}", out[0]);
        assert_eq!(out[1], 0);
    }

    #[test]
    fn bgra_is_swizzled() {
        let data = vec![1, 2, 3, 255, 10, 20, 30, 255];
        let f = frame(PixelFormat::Bgra, 2, 1, 8, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        assert_eq!(out[0], 0x0003_0201);
        assert_eq!(out[1], 0x001e_140a);
    }

    #[test]
    fn i420_dimensions_and_no_panic() {
        // 2x2 black: Y=16, U=V=128.
        let data = vec![16, 16, 16, 16, 128, 128];
        let f = frame(PixelFormat::I420, 2, 2, 2, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        assert_eq!(out, vec![0, 0, 0, 0]);
    }

    #[test]
    fn yv12_and_i420_chroma_order() {
        // 2x2 red: limited-range BT.601 Y=81, Cb=90, Cr=240.
        let mut yv12 = vec![81u8, 81, 81, 81];
        yv12.extend_from_slice(&[240, 90]); // YV12 stores Cr then Cb.
        let f = frame(PixelFormat::Yv12, 2, 2, 2, yv12);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        for pixel in out {
            assert!((pixel >> 16) & 0xff > 200, "red={pixel:06x}");
            assert!((pixel >> 8) & 0xff < 60, "red={pixel:06x}");
            assert!(pixel & 0xff < 60, "red={pixel:06x}");
        }

        let mut i420 = vec![81u8, 81, 81, 81];
        i420.extend_from_slice(&[90, 240]); // I420 stores Cb then Cr.
        let f = frame(PixelFormat::I420, 2, 2, 2, i420);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        for pixel in out {
            assert!((pixel >> 16) & 0xff > 200, "red={pixel:06x}");
        }
    }

    #[test]
    fn nv12_red() {
        let mut data = vec![81u8, 81, 81, 81];
        data.extend_from_slice(&[90, 240]);
        let f = frame(PixelFormat::Nv12, 2, 2, 2, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        for pixel in out {
            assert!((pixel >> 16) & 0xff > 200, "red={pixel:06x}");
        }
    }

    #[test]
    fn pa16_alpha_is_applied() {
        // 2x1 P216 white plus a 16-bit alpha plane at 128/255.
        let stride = 4;
        let mut data = vec![0x00, 0xeb, 0x00, 0xeb];
        data.extend_from_slice(&[0x00, 0x80, 0x00, 0x80]);
        data.extend_from_slice(&[0x00, 0x80, 0x00, 0x80]);
        let f = frame(PixelFormat::Pa16, 2, 1, stride, data);
        let mut out = Vec::new();
        f.to_rgb(&mut out, &ConvertOptions::default()).unwrap();
        for pixel in out {
            let r = (pixel >> 16) & 0xff;
            assert!((100..=160).contains(&r), "got {pixel:06x}");
        }
    }

    #[test]
    fn buffer_sizes_follow_ndi_layouts() {
        let w = 1920;
        let h = 1080;
        let uyvy = w * 2;
        assert_eq!(PixelFormat::Uyvy.buffer_size(uyvy, h), Some(uyvy * h));
        assert_eq!(
            PixelFormat::Uyva.buffer_size(uyvy, h),
            Some(uyvy * h + (uyvy / 2) * h)
        );
        assert_eq!(PixelFormat::P216.buffer_size(w * 2, h), Some(w * 2 * h * 2));
        assert_eq!(PixelFormat::Pa16.buffer_size(w * 2, h), Some(w * 2 * h * 3));
        assert_eq!(PixelFormat::I420.buffer_size(w, h), Some(w * h * 3 / 2));
        assert_eq!(PixelFormat::Nv12.buffer_size(w, h), Some(w * h * 3 / 2));
        assert_eq!(PixelFormat::Bgra.buffer_size(w * 4, h), Some(w * 4 * h));
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let f = frame(PixelFormat::Uyvy, 4, 2, 8, vec![0; 4]);
        let mut out = Vec::new();
        assert!(f.to_rgb(&mut out, &ConvertOptions::default()).is_err());
    }
}
