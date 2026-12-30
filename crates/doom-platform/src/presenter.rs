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
    let Some(rect) = compute_scale_rect(src_w, src_h, dst_w, dst_h, fit) else {
        return;
    };
    for dst_y in 0..rect.height {
        let src_y = (dst_y * src_h) / rect.height;
        let src_row = src_y * src_w;
        let out_row = (rect.y + dst_y) * dst_w;
        for dst_x in 0..rect.width {
            let src_x = (dst_x * src_w) / rect.width;
            let index = usize::from(pixels[src_row + src_x]);
            let palette_offset = index * 3;
            let out_offset = (out_row + rect.x + dst_x) * 4;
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
    rgba_scratch: Vec<u8>,
    pixel_scratch: Vec<u32>,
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
            rgba_scratch: Vec::new(),
            pixel_scratch: Vec::new(),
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
            return Ok((0, 0));
        }
        if (size.width, size.height) != self.surface_size {
            let width = NonZeroU32::new(size.width).expect("checked non-zero");
            let height = NonZeroU32::new(size.height).expect("checked non-zero");
            self.surface
                .resize(width, height)
                .map_err(|err| PlatformError::Present(err.to_string()))?;
            self.surface_size = (size.width, size.height);
        }
        Ok(self.surface_size)
    }

    /// Present one indexed frame using `palette` (768 bytes, RGB triples).
    ///
    /// Returns `Ok(())` without presenting if the window is currently
    /// zero-sized (e.g. minimized).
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

        self.rgba_scratch.resize(count * 4, 0);
        scale_indexed_to_rgba_into(
            pixels,
            src_w,
            src_h,
            palette,
            dst_w,
            dst_h,
            fit,
            &mut self.rgba_scratch,
        );

        self.pixel_scratch.resize(count, 0);
        for (out, rgba) in self
            .pixel_scratch
            .iter_mut()
            .zip(self.rgba_scratch.as_chunks::<4>().0)
        {
            // softbuffer 0.4 format: 0x00RRGGBB.
            *out = (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]);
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
}
