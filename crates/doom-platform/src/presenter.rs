// SPDX-License-Identifier: GPL-2.0-only

//! Indexed-to-RGBA presentation and `softbuffer` window surface wrapper.
//!
//! The software renderer always produces 8-bit palette-indexed pixels. This
//! module converts them through the active 768-byte palette and scales them
//! with nearest-neighbor sampling into the window, preserving aspect ratio
//! (4:3 for the classic 320x200 / 640x400 modes, raw aspect otherwise) with
//! black letterbox/pillarbox bars. The conversion/scaling math is pure and
//! unit-tested; the winit event loop is intentionally not required by tests.

use std::num::NonZeroU32;
use std::sync::Arc;

use softbuffer::{Context, Surface};
use winit::window::Window;

use crate::window::PlatformError;

/// How the indexed image is fitted into the destination window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FitMode {
    /// Fill the entire window, ignoring aspect ratio.
    Stretch,
    /// Scale uniformly to fit, adding black letterbox/pillarbox bars.
    ///
    /// The classic 320x200 and 640x400 buffers use Doom's 4:3 display aspect
    /// (non-square pixels); all other sizes preserve `src_w:src_h`.
    #[default]
    Fit,
    /// Like [`FitMode::Fit`] but prefer integer source-pixel multiples
    /// (falling back to `Fit` when the window is too small).
    Integer,
}

impl FitMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stretch => "stretch",
            Self::Fit => "fit",
            Self::Integer => "integer",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "stretch" | "fill" | "0" => Some(Self::Stretch),
            "fit" | "aspect" | "letterbox" | "1" => Some(Self::Fit),
            "integer" | "int" | "pixel" | "2" => Some(Self::Integer),
            _ => None,
        }
    }
}

/// Destination rectangle selected for a source image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaleRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

fn source_display_aspect(src_w: usize, src_h: usize) -> (u64, u64) {
    // Doom's 320x200 framebuffer has 1.2:1 pixels displayed at 4:3. The
    // 640x400 preset is the same classic pixel aspect doubled.
    if (src_w == 320 && src_h == 200) || (src_w == 640 && src_h == 400) {
        (4, 3)
    } else {
        (src_w as u64, src_h as u64)
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn fit_rect(src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> ScaleRect {
    let (an, ad) = source_display_aspect(src_w, src_h);
    let dw = dst_w as u64;
    let dh = dst_h as u64;
    let (rw, rh) = if dw * ad > dh * an {
        // Destination is wider than the source: pillarbox.
        ((dh * an / ad).max(1).min(dw), dh)
    } else {
        // Destination is narrower or equal: letterbox.
        (dw, (dw * ad / an).max(1).min(dh))
    };
    let rw = rw as usize;
    let rh = rh as usize;
    ScaleRect {
        x: (dst_w - rw) / 2,
        y: (dst_h - rh) / 2,
        width: rw,
        height: rh,
    }
}

/// Compute where the source image lands inside a destination buffer.
pub fn compute_scale_rect(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    fit: FitMode,
) -> Option<ScaleRect> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    match fit {
        FitMode::Stretch => Some(ScaleRect {
            x: 0,
            y: 0,
            width: dst_w,
            height: dst_h,
        }),
        FitMode::Fit => Some(fit_rect(src_w, src_h, dst_w, dst_h)),
        FitMode::Integer => {
            let (an, ad) = source_display_aspect(src_w, src_h);
            let sw = src_w as u64;
            let sh = src_h as u64;
            // Desired pixel scale ratio sx/sy = (an * sh) / (ad * sw) = p/q.
            let num = an * sh;
            let den = ad * sw;
            let divisor = gcd(num, den).max(1);
            let p = (num / divisor).max(1);
            let q = (den / divisor).max(1);
            // Largest t with (sw*p*t, sh*q*t) fitting the destination.
            let unit_w = sw.saturating_mul(p);
            let unit_h = sh.saturating_mul(q);
            let t = (dst_w as u64 / unit_w).min(dst_h as u64 / unit_h);
            if t >= 1 {
                let rw = (unit_w * t) as usize;
                let rh = (unit_h * t) as usize;
                Some(ScaleRect {
                    x: (dst_w - rw) / 2,
                    y: (dst_h - rh) / 2,
                    width: rw,
                    height: rh,
                })
            } else {
                Some(fit_rect(src_w, src_h, dst_w, dst_h))
            }
        }
    }
}

/// Precomputed nearest-neighbor sampling maps for one source/destination/fit
/// configuration. Building this once removes two integer divisions per output
/// pixel from the presentation hot path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScalePlan {
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    fit: FitMode,
    rect: ScaleRect,
    /// Source column for every destination column inside `rect`.
    x_map: Vec<usize>,
    /// Source row offset (`src_y * src_w`) for every destination row.
    src_row_offsets: Vec<usize>,
}

impl ScalePlan {
    fn new(src_w: usize, src_h: usize, dst_w: usize, dst_h: usize, fit: FitMode) -> Option<Self> {
        let rect = compute_scale_rect(src_w, src_h, dst_w, dst_h, fit)?;
        let x_map = (0..rect.width)
            .map(|dst_x| (dst_x * src_w) / rect.width)
            .collect();
        let src_row_offsets = (0..rect.height)
            .map(|dst_y| ((dst_y * src_h) / rect.height) * src_w)
            .collect();
        Some(Self {
            src_w,
            src_h,
            dst_w,
            dst_h,
            fit,
            rect,
            x_map,
            src_row_offsets,
        })
    }

    fn matches(
        &self,
        src_w: usize,
        src_h: usize,
        dst_w: usize,
        dst_h: usize,
        fit: FitMode,
    ) -> bool {
        self.src_w == src_w
            && self.src_h == src_h
            && self.dst_w == dst_w
            && self.dst_h == dst_h
            && self.fit == fit
    }
}

fn clear_black_rgba(out: &mut [u8]) {
    let (chunks, remainder) = out.as_chunks_mut::<4>();
    for px in chunks {
        *px = [0, 0, 0, 255];
    }
    for byte in remainder {
        *byte = 0;
    }
}

/// Scale and palette-expand into an existing RGBA buffer (`dst_w*dst_h*4`).
#[allow(clippy::too_many_arguments)]
fn scale_indexed_to_rgba_into(
    pixels: &[u8],
    src_w: usize,
    src_h: usize,
    palette: &[u8; 768],
    dst_w: usize,
    dst_h: usize,
    fit: FitMode,
    out: &mut [u8],
) {
    clear_black_rgba(out);
    if pixels.len() < src_w.saturating_mul(src_h) {
        return;
    }
    let Some(plan) = ScalePlan::new(src_w, src_h, dst_w, dst_h, fit) else {
        return;
    };
    for (dst_y, &src_row) in plan.src_row_offsets.iter().enumerate() {
        let out_row = (plan.rect.y + dst_y) * dst_w + plan.rect.x;
        let src_row_pixels = &pixels[src_row..src_row + src_w];
        for (dst_x, &src_x) in plan.x_map.iter().enumerate() {
            let index = usize::from(src_row_pixels[src_x]);
            let palette_offset = index * 3;
            let out_offset = (out_row + dst_x) * 4;
            out[out_offset] = palette[palette_offset];
            out[out_offset + 1] = palette[palette_offset + 1];
            out[out_offset + 2] = palette[palette_offset + 2];
            out[out_offset + 3] = 255;
        }
    }
}

/// Convert palette-indexed pixels to RGBA and scale them into `dst_w x dst_h`
/// with nearest-neighbor sampling, black bars for non-stretch fit modes, and
/// opaque alpha.
pub fn scale_indexed_to_rgba(
    pixels: &[u8],
    src_w: usize,
    src_h: usize,
    palette: &[u8; 768],
    dst_w: usize,
    dst_h: usize,
    fit: FitMode,
) -> Vec<u8> {
    let len = dst_w.saturating_mul(dst_h).saturating_mul(4);
    let mut out = vec![0u8; len];
    if dst_w == 0 || dst_h == 0 {
        return out;
    }
    scale_indexed_to_rgba_into(pixels, src_w, src_h, palette, dst_w, dst_h, fit, &mut out);
    out
}

/// Build the 256-entry `0x00RRGGBB` palette lookup table used by softbuffer.
fn palette_to_u32_lut(palette: &[u8; 768]) -> [u32; 256] {
    let mut lut = [0u32; 256];
    for (index, entry) in lut.iter_mut().enumerate() {
        let offset = index * 3;
        *entry = (u32::from(palette[offset]) << 16)
            | (u32::from(palette[offset + 1]) << 8)
            | u32::from(palette[offset + 2]);
    }
    lut
}

/// Scale and palette-expand directly into packed softbuffer pixels
/// (`0x00RRGGBB`, black bars opaque black `0x000000`) using `plan`.
fn scale_indexed_to_u32_into(
    pixels: &[u8],
    palette: &[u8; 768],
    plan: &ScalePlan,
    out: &mut [u32],
) {
    out.fill(0);
    if pixels.len() < plan.src_w.saturating_mul(plan.src_h) {
        return;
    }
    if out.len() < plan.dst_w.saturating_mul(plan.dst_h) {
        return;
    }
    let lut = palette_to_u32_lut(palette);
    for (dst_y, &src_row) in plan.src_row_offsets.iter().enumerate() {
        let src_row_pixels = &pixels[src_row..src_row + plan.src_w];
        let out_start = (plan.rect.y + dst_y) * plan.dst_w + plan.rect.x;
        let out_row = &mut out[out_start..out_start + plan.rect.width];
        for (out_px, &src_x) in out_row.iter_mut().zip(plan.x_map.iter()) {
            *out_px = lut[usize::from(src_row_pixels[src_x])];
        }
    }
}

/// Convert palette-indexed pixels directly to packed softbuffer pixels
/// (`0x00RRGGBB`, matching [`scale_indexed_to_rgba`] with opaque alpha and
/// black bars `0x000000`), scaling with nearest-neighbor sampling.
pub fn scale_indexed_to_u32(
    pixels: &[u8],
    src_w: usize,
    src_h: usize,
    palette: &[u8; 768],
    dst_w: usize,
    dst_h: usize,
    fit: FitMode,
) -> Vec<u32> {
    let len = dst_w.saturating_mul(dst_h);
    let mut out = vec![0u32; len];
    if dst_w == 0 || dst_h == 0 {
        return out;
    }
    let Some(plan) = ScalePlan::new(src_w, src_h, dst_w, dst_h, fit) else {
        return out;
    };
    scale_indexed_to_u32_into(pixels, palette, &plan, &mut out);
    out
}

/// Native window presenter backed by `softbuffer`.
///
/// `present_indexed` reads the current physical window size (including HiDPI
/// scale factor), resizes the softbuffer surface when needed, converts/scales
/// the indexed frame, and presents it. Zero-sized (minimized) windows are
/// skipped.
pub struct Presenter {
    window: Arc<Window>,
    _context: Context<Arc<Window>>,
    surface: Surface<Arc<Window>, Arc<Window>>,
    surface_size: (u32, u32),
    pixel_scratch: Vec<u32>,
    /// Cached sampling maps for the current surface size, source size, and
    /// fit mode; invalidated on resize/zero-size/fit-or-source change.
    plan: Option<ScalePlan>,
}

impl Presenter {
    pub(crate) fn new(window: Arc<Window>) -> Result<Self, PlatformError> {
        let context =
            Context::new(window.clone()).map_err(|err| PlatformError::Present(err.to_string()))?;
        let surface = Surface::new(&context, window.clone())
            .map_err(|err| PlatformError::Present(err.to_string()))?;
        Ok(Self {
            window,
            _context: context,
            surface,
            surface_size: (0, 0),
            pixel_scratch: Vec::new(),
            plan: None,
        })
    }

    /// Physical window size in pixels (including HiDPI scaling).
    pub fn physical_size(&self) -> (u32, u32) {
        let size = self.window.inner_size();
        (size.width, size.height)
    }

    /// Current HiDPI scale factor (e.g. `2.0` on Retina displays).
    pub fn scale_factor(&self) -> f64 {
        self.window.scale_factor()
    }

    /// Ensure the softbuffer surface matches the current window size.
    fn sync_surface_size(&mut self) -> Result<(u32, u32), PlatformError> {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.surface_size = (0, 0);
            self.plan = None;
            return Ok((0, 0));
        }
        if (size.width, size.height) != self.surface_size {
            let width = NonZeroU32::new(size.width).expect("checked non-zero");
            let height = NonZeroU32::new(size.height).expect("checked non-zero");
            self.surface
                .resize(width, height)
                .map_err(|err| PlatformError::Present(err.to_string()))?;
            self.surface_size = (size.width, size.height);
            self.plan = None;
        }
        Ok(self.surface_size)
    }

    /// Present one indexed frame using `palette` (768 bytes, RGB triples).
    ///
    /// Returns `Ok(())` without presenting if the window is currently
    /// zero-sized (e.g. minimized). Source sampling maps are computed once per
    /// source/surface/fit configuration and reused across frames; pixels are
    /// expanded directly into packed `0x00RRGGBB` softbuffer values.
    pub fn present_indexed(
        &mut self,
        pixels: &[u8],
        src_w: usize,
        src_h: usize,
        palette: &[u8; 768],
        fit: FitMode,
    ) -> Result<(), PlatformError> {
        let (width, height) = self.sync_surface_size()?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let dst_w = width as usize;
        let dst_h = height as usize;
        let count = dst_w * dst_h;

        let plan_is_current = self
            .plan
            .as_ref()
            .is_some_and(|plan| plan.matches(src_w, src_h, dst_w, dst_h, fit));
        if !plan_is_current {
            self.plan = ScalePlan::new(src_w, src_h, dst_w, dst_h, fit);
        }
        self.pixel_scratch.resize(count, 0);
        if let Some(plan) = self.plan.as_ref() {
            scale_indexed_to_u32_into(pixels, palette, plan, &mut self.pixel_scratch);
        } else {
            self.pixel_scratch.fill(0);
        }

        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|err| PlatformError::Present(err.to_string()))?;
        if buffer.len() != count {
            return Err(PlatformError::Present(format!(
                "softbuffer size mismatch: buffer has {} pixels, expected {count}",
                buffer.len()
            )));
        }
        buffer.copy_from_slice(&self.pixel_scratch);
        buffer
            .present()
            .map_err(|err| PlatformError::Present(err.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> [u8; 768] {
        let mut palette = [0u8; 768];
        for i in 1..256 {
            palette[i * 3] = i as u8;
            palette[i * 3 + 1] = 255 - i as u8;
            palette[i * 3 + 2] = (i as u8).wrapping_mul(3);
        }
        palette
    }

    fn rgba_at(buf: &[u8], dst_w: usize, x: usize, y: usize) -> [u8; 4] {
        let offset = (y * dst_w + x) * 4;
        [
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]
    }

    #[test]
    fn scale_rect_modes_and_aspect_ratios() {
        // Classic 320x200 displayed as 4:3.
        assert_eq!(
            compute_scale_rect(320, 200, 640, 480, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 640,
                height: 480
            })
        );
        // 16:9 window -> pillarbox (960x720 centered in 1280x720).
        assert_eq!(
            compute_scale_rect(320, 200, 1280, 720, FitMode::Fit),
            Some(ScaleRect {
                x: 160,
                y: 0,
                width: 960,
                height: 720
            })
        );
        // Tall window -> letterbox (640x480 centered in 640x800).
        assert_eq!(
            compute_scale_rect(320, 200, 640, 800, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 160,
                width: 640,
                height: 480
            })
        );
        // Square-pixel high-res 4:3 mode.
        assert_eq!(
            compute_scale_rect(800, 600, 1024, 768, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 1024,
                height: 768
            })
        );
        // 16:9 source in 4:3 window -> letterbox (1024x576 centered y=96).
        assert_eq!(
            compute_scale_rect(1280, 720, 1024, 768, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 96,
                width: 1024,
                height: 576
            })
        );
        // Stretch ignores aspect.
        assert_eq!(
            compute_scale_rect(320, 200, 100, 100, FitMode::Stretch),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 100,
                height: 100
            })
        );
        // Integer: classic 4:3 pixels scale as 5x6 blocks at 1600x1200.
        assert_eq!(
            compute_scale_rect(320, 200, 1920, 1440, FitMode::Integer),
            Some(ScaleRect {
                x: 160,
                y: 120,
                width: 1600,
                height: 1200
            })
        );
        assert_eq!(
            compute_scale_rect(320, 200, 3200, 2400, FitMode::Integer),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 3200,
                height: 2400
            })
        );
        // Square pixels: 800x600 fits 2x in 1600x1200.
        assert_eq!(
            compute_scale_rect(800, 600, 1600, 1200, FitMode::Integer),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 1600,
                height: 1200
            })
        );
        // Too small for one integer block -> fall back to fractional Fit.
        assert_eq!(
            compute_scale_rect(320, 200, 1280, 720, FitMode::Integer),
            Some(ScaleRect {
                x: 160,
                y: 0,
                width: 960,
                height: 720
            })
        );
        assert_eq!(compute_scale_rect(0, 200, 640, 480, FitMode::Fit), None);
        assert_eq!(compute_scale_rect(320, 200, 0, 480, FitMode::Fit), None);
    }

    #[test]
    fn scale_indexed_to_rgba_expands_palette_and_bars() {
        let palette = test_palette();
        // 2x1 source: index 1, index 2.
        let pixels = [1u8, 2u8];
        // Fit into 8x8 -> source aspect 2:1 letterboxed to 8x4 at y=2.
        let out = scale_indexed_to_rgba(&pixels, 2, 1, &palette, 8, 8, FitMode::Fit);
        assert_eq!(out.len(), 8 * 8 * 4);
        assert_eq!(rgba_at(&out, 8, 0, 0), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 8, 0, 1), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 8, 0, 2), [1, 254, 3, 255]);
        assert_eq!(rgba_at(&out, 8, 3, 5), [1, 254, 3, 255]);
        assert_eq!(rgba_at(&out, 8, 4, 2), [2, 253, 6, 255]);
        assert_eq!(rgba_at(&out, 8, 7, 5), [2, 253, 6, 255]);
        assert_eq!(rgba_at(&out, 8, 0, 6), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 8, 7, 7), [0, 0, 0, 255]);

        // Stretch fills the whole destination.
        let out = scale_indexed_to_rgba(&pixels, 2, 1, &palette, 8, 8, FitMode::Stretch);
        for y in 0..8 {
            assert_eq!(rgba_at(&out, 8, 0, y), [1, 254, 3, 255]);
            assert_eq!(rgba_at(&out, 8, 3, y), [1, 254, 3, 255]);
            assert_eq!(rgba_at(&out, 8, 4, y), [2, 253, 6, 255]);
            assert_eq!(rgba_at(&out, 8, 7, y), [2, 253, 6, 255]);
        }

        // Pillarbox: 4x4 source into 8x4 -> 4x4 centered at x=2.
        let square = [7u8; 16];
        let out = scale_indexed_to_rgba(&square, 4, 4, &palette, 8, 4, FitMode::Fit);
        assert_eq!(rgba_at(&out, 8, 0, 0), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 8, 1, 0), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 8, 2, 0), [7, 248, 21, 255]);
        assert_eq!(rgba_at(&out, 8, 5, 3), [7, 248, 21, 255]);
        assert_eq!(rgba_at(&out, 8, 6, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn classic_320x200_presentation_uses_4_3_pillarbox() {
        let palette = test_palette();
        let mut pixels = vec![0u8; 320 * 200];
        pixels[0] = 1;
        pixels[319] = 2;
        pixels[(199 * 320) + 319] = 3;
        let out = scale_indexed_to_rgba(&pixels, 320, 200, &palette, 1280, 720, FitMode::Fit);
        // Pillarbox bars 160 px on each side.
        assert_eq!(rgba_at(&out, 1280, 159, 0), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 1280, 1120, 719), [0, 0, 0, 255]);
        // Active 960x720 rect from x=160.
        assert_eq!(rgba_at(&out, 1280, 160, 0), [1, 254, 3, 255]);
        assert_eq!(rgba_at(&out, 1280, 1119, 0), [2, 253, 6, 255]);
        assert_eq!(rgba_at(&out, 1280, 1119, 719), [3, 252, 9, 255]);
    }

    #[test]
    fn integer_mode_replicates_pixel_blocks_exactly() {
        let palette = test_palette();
        let mut pixels = vec![0u8; 320 * 200];
        pixels[0] = 1; // source pixel (0, 0)
        pixels[1] = 2; // source pixel (1, 0)
        pixels[320] = 3; // source pixel (0, 1)
        let out = scale_indexed_to_rgba(&pixels, 320, 200, &palette, 1920, 1440, FitMode::Integer);
        // Rect is 1600x1200 at (160, 120), each source pixel is 5x6.
        assert_eq!(rgba_at(&out, 1920, 159, 120), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 1920, 160, 120), [1, 254, 3, 255]);
        assert_eq!(rgba_at(&out, 1920, 164, 125), [1, 254, 3, 255]);
        assert_eq!(rgba_at(&out, 1920, 165, 120), [2, 253, 6, 255]);
        assert_eq!(rgba_at(&out, 1920, 169, 125), [2, 253, 6, 255]);
        assert_eq!(rgba_at(&out, 1920, 160, 126), [3, 252, 9, 255]);
        assert_eq!(rgba_at(&out, 1920, 164, 131), [3, 252, 9, 255]);
        assert_eq!(rgba_at(&out, 1920, 160, 132), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 1920, 1759, 1319), [0, 0, 0, 255]);
        assert_eq!(rgba_at(&out, 1920, 1760, 120), [0, 0, 0, 255]);
    }

    #[test]
    fn invalid_or_short_input_yields_black_opaque_frame() {
        let palette = test_palette();
        let out = scale_indexed_to_rgba(&[], 2, 2, &palette, 4, 4, FitMode::Fit);
        assert_eq!(out.len(), 4 * 4 * 4);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [0, 0, 0, 255])
        );
        let short = scale_indexed_to_rgba(&[9u8], 2, 2, &palette, 4, 4, FitMode::Stretch);
        assert!(
            short
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [0, 0, 0, 255])
        );
        assert!(scale_indexed_to_rgba(&[], 0, 0, &palette, 0, 0, FitMode::Fit).is_empty());
    }

    fn patterned_pixels(width: usize, height: usize) -> Vec<u8> {
        (0..width * height)
            .map(|i| match i % 7 {
                0 => 0,
                1 => 1,
                2 => 255,
                3 => 17,
                4 => 128,
                5 => 254,
                _ => (i % 256) as u8,
            })
            .collect()
    }

    fn assert_packed_matches_rgba(
        pixels: &[u8],
        src_w: usize,
        src_h: usize,
        palette: &[u8; 768],
        dst_w: usize,
        dst_h: usize,
        fit: FitMode,
    ) {
        let rgba = scale_indexed_to_rgba(pixels, src_w, src_h, palette, dst_w, dst_h, fit);
        let packed = scale_indexed_to_u32(pixels, src_w, src_h, palette, dst_w, dst_h, fit);
        assert_eq!(packed.len(), dst_w * dst_h, "{dst_w}x{dst_h} {fit:?}");
        for (i, &value) in packed.iter().enumerate() {
            let offset = i * 4;
            assert_eq!(rgba[offset + 3], 255, "alpha at pixel {i}");
            let expected = (u32::from(rgba[offset]) << 16)
                | (u32::from(rgba[offset + 1]) << 8)
                | u32::from(rgba[offset + 2]);
            assert_eq!(value, expected, "packed mismatch at pixel {i}");
            assert_eq!(value >> 24, 0, "high byte must stay zero at pixel {i}");
        }
    }

    #[test]
    fn scale_plan_maps_match_division_and_invalidate() {
        let plan = ScalePlan::new(320, 200, 1920, 1080, FitMode::Fit).unwrap();
        assert_eq!(
            plan.rect,
            ScaleRect {
                x: 240,
                y: 0,
                width: 1440,
                height: 1080
            }
        );
        assert_eq!(plan.x_map.len(), 1440);
        for (dst_x, &src_x) in plan.x_map.iter().enumerate() {
            assert_eq!(src_x, (dst_x * 320) / 1440);
        }
        assert_eq!(plan.x_map[0], 0);
        assert_eq!(plan.x_map[1439], 319);
        assert_eq!(plan.src_row_offsets.len(), 1080);
        for (dst_y, &row) in plan.src_row_offsets.iter().enumerate() {
            assert_eq!(row, ((dst_y * 200) / 1080) * 320);
        }
        assert!(plan.matches(320, 200, 1920, 1080, FitMode::Fit));
        assert!(!plan.matches(320, 200, 1920, 1080, FitMode::Stretch));
        assert!(!plan.matches(320, 200, 1280, 720, FitMode::Fit));
        assert!(!plan.matches(800, 600, 1920, 1080, FitMode::Fit));
        assert!(ScalePlan::new(0, 200, 1920, 1080, FitMode::Fit).is_none());
        assert!(ScalePlan::new(320, 200, 0, 1080, FitMode::Fit).is_none());
        assert!(ScalePlan::new(320, 200, 1920, 1080, FitMode::Fit).is_some());
    }

    #[test]
    fn ultrawide_16_10_portrait_odd_and_downscale_rects() {
        let classic = (320, 200);
        let hd = (1280, 720);
        let wuxga = (1280, 800);
        let wxga = (1280, 800);

        // Ultrawide 21:9 and 43:18 targets pillarbox 16:9 / 4:3 content.
        assert_eq!(
            compute_scale_rect(classic.0, classic.1, 2560, 1080, FitMode::Fit),
            Some(ScaleRect {
                x: 560,
                y: 0,
                width: 1440,
                height: 1080
            })
        );
        assert_eq!(
            compute_scale_rect(classic.0, classic.1, 3440, 1440, FitMode::Fit),
            Some(ScaleRect {
                x: 760,
                y: 0,
                width: 1920,
                height: 1440
            })
        );
        assert_eq!(
            compute_scale_rect(hd.0, hd.1, 2560, 1080, FitMode::Fit),
            Some(ScaleRect {
                x: 320,
                y: 0,
                width: 1920,
                height: 1080
            })
        );
        assert_eq!(
            compute_scale_rect(hd.0, hd.1, 3440, 1440, FitMode::Fit),
            Some(ScaleRect {
                x: 440,
                y: 0,
                width: 2560,
                height: 1440
            })
        );

        // 16:10 sources into 16:9 targets pillarbox; into 16:10 full match.
        assert_eq!(
            compute_scale_rect(wuxga.0, wuxga.1, 1920, 1080, FitMode::Fit),
            Some(ScaleRect {
                x: 96,
                y: 0,
                width: 1728,
                height: 1080
            })
        );
        assert_eq!(
            compute_scale_rect(wxga.0, wxga.1, 1920, 1200, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1200
            })
        );
        assert_eq!(
            compute_scale_rect(wuxga.0, wuxga.1, 2560, 1600, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1600
            })
        );
        // 16:9 source into a 16:10 target letterboxes top/bottom.
        assert_eq!(
            compute_scale_rect(hd.0, hd.1, 1920, 1200, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 60,
                width: 1920,
                height: 1080
            })
        );
        // 4:3 source into 16:10 target pillarboxes.
        assert_eq!(
            compute_scale_rect(800, 600, 1280, 800, FitMode::Fit),
            Some(ScaleRect {
                x: 107,
                y: 0,
                width: 1066,
                height: 800
            })
        );

        // Portrait targets letterbox; odd sizes floor and distribute the
        // remainder to the right/bottom.
        assert_eq!(
            compute_scale_rect(320, 200, 300, 800, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 287,
                width: 300,
                height: 225
            })
        );
        assert_eq!(
            compute_scale_rect(800, 600, 400, 800, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 250,
                width: 400,
                height: 300
            })
        );
        assert_eq!(
            compute_scale_rect(320, 200, 641, 480, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 640,
                height: 480
            })
        );
        assert_eq!(
            compute_scale_rect(320, 200, 640, 481, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 640,
                height: 480
            })
        );

        // Downscaling (dst < src) preserves the same aspect math.
        assert_eq!(
            compute_scale_rect(320, 200, 160, 120, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 160,
                height: 120
            })
        );
        assert_eq!(
            compute_scale_rect(320, 200, 100, 50, FitMode::Fit),
            Some(ScaleRect {
                x: 17,
                y: 0,
                width: 66,
                height: 50
            })
        );
        assert_eq!(
            compute_scale_rect(1280, 720, 100, 100, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 22,
                width: 100,
                height: 56
            })
        );
        assert_eq!(
            compute_scale_rect(800, 600, 400, 300, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 400,
                height: 300
            })
        );
        assert_eq!(
            compute_scale_rect(640, 400, 800, 600, FitMode::Fit),
            Some(ScaleRect {
                x: 0,
                y: 0,
                width: 800,
                height: 600
            })
        );
    }

    #[test]
    fn integer_mode_handles_800x600_and_1080p_targets() {
        // 800x600 only fits one integer block vertically in 1920x1080.
        assert_eq!(
            compute_scale_rect(800, 600, 1920, 1080, FitMode::Integer),
            Some(ScaleRect {
                x: 560,
                y: 240,
                width: 800,
                height: 600
            })
        );
        // 1920x1440 fits 2x integer for 800x600.
        assert_eq!(
            compute_scale_rect(800, 600, 1920, 1440, FitMode::Integer),
            Some(ScaleRect {
                x: 160,
                y: 120,
                width: 1600,
                height: 1200
            })
        );
        // Classic 320x200 cannot fit its 5x6 integer block at 1080p, so it
        // falls back to fractional Fit.
        assert_eq!(
            compute_scale_rect(320, 200, 1920, 1080, FitMode::Integer),
            Some(ScaleRect {
                x: 240,
                y: 0,
                width: 1440,
                height: 1080
            })
        );
        // Square-pixel 720p source fits 1x in 1080p.
        assert_eq!(
            compute_scale_rect(1280, 720, 1920, 1080, FitMode::Integer),
            Some(ScaleRect {
                x: 320,
                y: 180,
                width: 1280,
                height: 720
            })
        );
    }

    #[test]
    fn packed_scaling_matches_rgba_across_modes_and_sizes() {
        let palette = test_palette();
        let configs = [
            (320, 200, 640, 480, FitMode::Fit),
            (320, 200, 1280, 720, FitMode::Fit),
            (320, 200, 2560, 1080, FitMode::Fit),
            (1280, 720, 3440, 1440, FitMode::Fit),
            (1280, 800, 1920, 1080, FitMode::Fit),
            (1280, 720, 1920, 1200, FitMode::Fit),
            (320, 200, 300, 800, FitMode::Fit),
            (320, 200, 641, 480, FitMode::Fit),
            (320, 200, 640, 481, FitMode::Fit),
            (320, 200, 100, 50, FitMode::Fit),
            (320, 200, 100, 100, FitMode::Stretch),
            (800, 600, 1920, 1080, FitMode::Fit),
            (800, 600, 1920, 1080, FitMode::Integer),
            (320, 200, 1920, 1440, FitMode::Integer),
            (320, 200, 1920, 1080, FitMode::Integer),
            (1280, 720, 1024, 768, FitMode::Integer),
            (800, 600, 400, 300, FitMode::Fit),
            (5, 5, 7, 5, FitMode::Fit),
            (2, 1, 8, 8, FitMode::Fit),
        ];
        for (src_w, src_h, dst_w, dst_h, fit) in configs {
            let pixels = patterned_pixels(src_w, src_h);
            assert_packed_matches_rgba(&pixels, src_w, src_h, &palette, dst_w, dst_h, fit);
        }
        // Short input still yields opaque black packed bars/pixels.
        let short = scale_indexed_to_u32(&[9u8], 2, 2, &palette, 4, 4, FitMode::Fit);
        assert!(short.iter().all(|&px| px == 0x0000_0000));
        assert!(scale_indexed_to_u32(&[], 0, 0, &palette, 0, 0, FitMode::Fit).is_empty());
    }

    #[test]
    fn packed_bars_are_black_and_palette_index_255_is_preserved() {
        let mut palette = [0u8; 768];
        palette[0..3].copy_from_slice(&[10, 20, 30]);
        for i in 1..256 {
            palette[i * 3] = i as u8;
            palette[i * 3 + 1] = 255 - i as u8;
            palette[i * 3 + 2] = (i as u8).wrapping_mul(3);
        }
        // Index 255 = (255, 0, 253) -> 0x00FF00FD.
        assert_eq!(palette_to_u32_lut(&palette)[255], 0x00FF_00FD);
        assert_eq!(palette_to_u32_lut(&palette)[0], 0x000A_141E);

        // Classic 4:3 frame into 2560x1080 sits at x=560..2000.
        let mut pixels = vec![0u8; 320 * 200];
        pixels.fill(255);
        pixels[0] = 0;
        pixels[319] = 1;
        pixels[199 * 320] = 2;
        pixels[199 * 320 + 319] = 3;
        let packed = scale_indexed_to_u32(&pixels, 320, 200, &palette, 2560, 1080, FitMode::Fit);
        let px = |x: usize, y: usize| packed[y * 2560 + x];
        assert_eq!(px(0, 0), 0x0000_0000);
        assert_eq!(px(559, 0), 0x0000_0000);
        assert_eq!(px(559, 1079), 0x0000_0000);
        assert_eq!(px(2000, 0), 0x0000_0000);
        assert_eq!(px(2559, 1079), 0x0000_0000);
        assert_eq!(px(560, 0), 0x000A_141E); // index 0
        assert_eq!(px(1999, 0), palette_to_u32_lut(&palette)[1]); // index 1
        assert_eq!(px(560, 1079), palette_to_u32_lut(&palette)[2]);
        assert_eq!(px(1999, 1079), palette_to_u32_lut(&palette)[3]);
        assert_eq!(px(1000, 500), 0x00FF_00FD); // index 255

        // 16:9 frame in 1920x1200 letterboxes at y=60..1140.
        let mut hd = vec![255u8; 1280 * 720];
        hd[0] = 0;
        let packed = scale_indexed_to_u32(&hd, 1280, 720, &palette, 1920, 1200, FitMode::Fit);
        let px = |x: usize, y: usize| packed[y * 1920 + x];
        assert_eq!(px(0, 0), 0);
        assert_eq!(px(1919, 59), 0);
        assert_eq!(px(0, 1140), 0);
        assert_eq!(px(1919, 1199), 0);
        assert_eq!(px(0, 60), 0x000A_141E);
        assert_eq!(px(1919, 1139), 0x00FF_00FD);

        // Odd 641x480 target has a single right bar column.
        let mut classic = vec![255u8; 320 * 200];
        classic[0] = 0;
        let packed = scale_indexed_to_u32(&classic, 320, 200, &palette, 641, 480, FitMode::Fit);
        assert_eq!(packed[0], 0x000A_141E);
        assert_eq!(packed[639], 0x00FF_00FD);
        assert_eq!(packed[640], 0x0000_0000);
        assert_eq!(packed[479 * 641 + 640], 0x0000_0000);

        // Odd 640x481 target has a single bottom bar row.
        let packed = scale_indexed_to_u32(&classic, 320, 200, &palette, 640, 481, FitMode::Fit);
        assert_eq!(packed[480 * 640], 0);
        assert_eq!(packed[480 * 640 + 639], 0);
        assert_eq!(packed[479 * 640 + 639], 0x00FF_00FD);
    }

    #[test]
    #[ignore = "perf smoke; run with --ignored --nocapture"]
    fn bench_packed_scaling_1080p() {
        let palette = test_palette();
        let pixels = patterned_pixels(320, 200);
        let plan = ScalePlan::new(320, 200, 1920, 1080, FitMode::Fit).unwrap();
        let mut out = vec![0u32; 1920 * 1080];
        let start = std::time::Instant::now();
        for _ in 0..60 {
            scale_indexed_to_u32_into(&pixels, &palette, &plan, &mut out);
        }
        println!(
            "60x 320x200 -> 1920x1080 packed scale: {:?}",
            start.elapsed()
        );
        assert_eq!(out.len(), 1920 * 1080);
    }
}
