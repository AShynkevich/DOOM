// SPDX-License-Identifier: GPL-2.0-only

//! Temporary top-down map preview renderer (BMP) so progress is visible
//! before the real M3 software renderer exists. This is not used by the
//! simulation.

use std::fmt;

use doom_core::fixed::Fixed;
use doom_core::info::{MF_COUNTITEM, MF_COUNTKILL, MF_SPECIAL};

use crate::game::GameState;
use crate::level::{ML_SECRET, ML_TWOSIDED};

const BACKGROUND: [u8; 3] = [18, 18, 24];
const ONE_SIDED: [u8; 3] = [120, 170, 220];
const TWO_SIDED: [u8; 3] = [70, 190, 150];
const SECRET_LINE: [u8; 3] = [235, 200, 70];
const MONSTER: [u8; 3] = [235, 70, 70];
const ITEM: [u8; 3] = [240, 210, 80];
const OTHER_THING: [u8; 3] = [110, 170, 235];
const PLAYER: [u8; 3] = [70, 240, 100];
const TRAIL: [u8; 3] = [255, 150, 50];

#[derive(Debug)]
pub struct PreviewError(pub String);

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for PreviewError {}

/// Render the loaded level and spawned mobjs to an uncompressed 24-bit BMP.
pub fn render_map_bmp(
    state: &GameState,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, PreviewError> {
    render_map_bmp_with_trail(state, width, height, &[])
}

/// Same as [`render_map_bmp`], optionally drawing a simulated player trail.
pub fn render_map_bmp_with_trail(
    state: &GameState,
    width: usize,
    height: usize,
    trail: &[(Fixed, Fixed)],
) -> Result<Vec<u8>, PreviewError> {
    if width == 0 || height == 0 {
        return Err(PreviewError("invalid preview size".into()));
    }
    let level = state
        .level
        .as_ref()
        .ok_or_else(|| PreviewError("no level loaded".into()))?;
    if level.vertices.is_empty() {
        return Err(PreviewError("level has no vertices".into()));
    }

    let (min_x, max_x, min_y, max_y) = level.vertices.iter().fold(
        (Fixed::MAX, Fixed::MIN, Fixed::MAX, Fixed::MIN),
        |(min_x, max_x, min_y, max_y), v| {
            (
                min_x.min(v.x),
                max_x.max(v.x),
                min_y.min(v.y),
                max_y.max(v.y),
            )
        },
    );
    let span_x = f64::from(max_x - min_x).max(1.0);
    let span_y = f64::from(max_y - min_y).max(1.0);
    let margin = 24.0;
    let scale =
        ((width as f64 - 2.0 * margin) / span_x).min((height as f64 - 2.0 * margin) / span_y);
    let draw_w = span_x * scale;
    let draw_h = span_y * scale;
    let off_x = (width as f64 - draw_w) / 2.0;
    let off_y = (height as f64 - draw_h) / 2.0;
    let project = |x: Fixed, y: Fixed| -> (i32, i32) {
        let px = off_x + (f64::from(x) - f64::from(min_x)) * scale;
        let py = off_y + (f64::from(max_y) - f64::from(y)) * scale;
        (px as i32, py as i32)
    };

    let mut canvas = Canvas::new(width, height, BACKGROUND);

    for line in &level.lines {
        let color = if line.flags & ML_SECRET != 0 {
            SECRET_LINE
        } else if line.flags & ML_TWOSIDED != 0 {
            TWO_SIDED
        } else {
            ONE_SIDED
        };
        let v1 = level.vertices[line.v1.index()];
        let v2 = level.vertices[line.v2.index()];
        let (x0, y0) = project(v1.x, v1.y);
        let (x1, y1) = project(v2.x, v2.y);
        canvas.line(x0, y0, x1, y1, color);
    }

    for pair in trail.windows(2) {
        let (x0, y0) = project(pair[0].0, pair[0].1);
        let (x1, y1) = project(pair[1].0, pair[1].1);
        canvas.line(x0, y0, x1, y1, TRAIL);
        canvas.line(x0, y0, x1, y0, TRAIL);
        canvas.line(x1, y0, x1, y1, TRAIL);
    }

    for mobj in state.mobjs.iter().filter(|m| !m.removed) {
        let color = if mobj.player.is_some() {
            PLAYER
        } else if mobj.flags & MF_COUNTKILL != 0 {
            MONSTER
        } else if mobj.flags & (MF_COUNTITEM | MF_SPECIAL) != 0 {
            ITEM
        } else {
            OTHER_THING
        };
        let radius = if mobj.player.is_some() { 4 } else { 2 };
        let (cx, cy) = project(mobj.x, mobj.y);
        canvas.disc(cx, cy, radius, color);
    }

    // Player starts are marked even if not spawned (e.g. P2-P4).
    for start in state.player_starts.iter().flatten() {
        let x = Fixed::from(start.x) << 16;
        let y = Fixed::from(start.y) << 16;
        let (cx, cy) = project(x, y);
        canvas.ring(cx, cy, 6, PLAYER);
    }

    Ok(canvas.encode_bmp())
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: usize, height: usize, background: [u8; 3]) -> Self {
        let mut pixels = Vec::with_capacity(width * height * 3);
        for _ in 0..width * height {
            pixels.extend_from_slice(&background);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    fn put(&mut self, x: i32, y: i32, color: [u8; 3]) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let index = (y as usize * self.width + x as usize) * 3;
        self.pixels[index..index + 3].copy_from_slice(&color);
    }

    fn line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: [u8; 3]) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.put(x0, y0, color);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn disc(&mut self, cx: i32, cy: i32, radius: i32, color: [u8; 3]) {
        for y in -radius..=radius {
            for x in -radius..=radius {
                if x * x + y * y <= radius * radius {
                    self.put(cx + x, cy + y, color);
                }
            }
        }
    }

    fn ring(&mut self, cx: i32, cy: i32, radius: i32, color: [u8; 3]) {
        for y in -radius..=radius {
            for x in -radius..=radius {
                let d = x * x + y * y;
                if d <= radius * radius && d >= (radius - 1) * (radius - 1) {
                    self.put(cx + x, cy + y, color);
                }
            }
        }
    }

    fn encode_bmp(&self) -> Vec<u8> {
        let row_stride = (self.width * 3 + 3) & !3;
        let pixel_size = row_stride * self.height;
        let file_size = 54 + pixel_size;
        let mut out = Vec::with_capacity(file_size);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(file_size as u32).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(self.width as i32).to_le_bytes());
        out.extend_from_slice(&(self.height as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(pixel_size as u32).to_le_bytes());
        out.extend_from_slice(&2835i32.to_le_bytes());
        out.extend_from_slice(&2835i32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for y in (0..self.height).rev() {
            let row_start = y * self.width * 3;
            for x in 0..self.width {
                let i = row_start + x * 3;
                out.push(self.pixels[i + 2]);
                out.push(self.pixels[i + 1]);
                out.push(self.pixels[i]);
            }
            out.resize(out.len() + (row_stride - self.width * 3), 0);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_header_and_size() {
        let mut canvas = Canvas::new(3, 2, [1, 2, 3]);
        canvas.put(1, 0, [255, 0, 0]);
        let bmp = canvas.encode_bmp();
        assert_eq!(&bmp[0..2], b"BM");
        let row_stride = (3 * 3 + 3) & !3;
        assert_eq!(bmp.len(), 54 + row_stride * 2);
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
            bmp.len()
        );
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 2);
    }
}
