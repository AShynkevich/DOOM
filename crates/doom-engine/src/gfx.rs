// SPDX-License-Identifier: GPL-2.0-only

//! Low-level indexed graphics helpers: Doom patch decoding, palette and
//! framebuffer utilities (`v_video.c`, `r_data.c` patch basics).

use std::fmt;

pub const SCREENWIDTH: usize = 320;
pub const SCREENHEIGHT: usize = 200;
pub const SBARHEIGHT: usize = 32;

/// A column post decoded from a patch or composited texture.
#[derive(Debug, Clone, Default)]
pub struct Post {
    pub top_delta: usize,
    pub length: usize,
    /// Exact post pixels (used by UI patch drawing).
    pub pixels: Vec<u8>,
    /// Raw 128-byte column memory starting at `column + 3`, matching C's
    /// `R_DrawColumn` `& 127` reads past a short post when rounding crosses
    /// a post boundary.
    pub raw: Vec<u8>,
}

/// Decoded Doom patch (`patch_t`): columns of opaque vertical posts.
#[derive(Debug, Clone, Default)]
pub struct Patch {
    pub width: usize,
    pub height: usize,
    pub left_offset: i32,
    pub top_offset: i32,
    /// Per-column posts.
    pub columns: Vec<Vec<Post>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GfxError(pub String);

impl fmt::Display for GfxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for GfxError {}

impl Patch {
    pub fn decode(data: &[u8]) -> Result<Self, GfxError> {
        if data.len() < 8 {
            return Err(GfxError("patch too short for header".into()));
        }
        let width = i16::from_le_bytes([data[0], data[1]]);
        let height = i16::from_le_bytes([data[2], data[3]]);
        let left_offset = i16::from_le_bytes([data[4], data[5]]) as i32;
        let top_offset = i16::from_le_bytes([data[6], data[7]]) as i32;
        if width < 0 || height < 0 {
            return Err(GfxError("negative patch dimensions".into()));
        }
        let width = width as usize;
        let height = height as usize;
        let header_end = 8usize
            .checked_add(
                width
                    .checked_mul(4)
                    .ok_or_else(|| GfxError("patch width overflow".into()))?,
            )
            .ok_or_else(|| GfxError("patch header overflow".into()))?;
        if data.len() < header_end {
            return Err(GfxError("patch column table truncated".into()));
        }
        let mut columns = Vec::with_capacity(width);
        for col in 0..width {
            let ofs = i32::from_le_bytes([
                data[8 + col * 4],
                data[9 + col * 4],
                data[10 + col * 4],
                data[11 + col * 4],
            ]);
            if ofs < 0 || ofs as usize >= data.len() {
                return Err(GfxError(format!("patch column {col} offset out of range")));
            }
            let mut cursor = ofs as usize;
            let mut posts = Vec::new();
            loop {
                if cursor >= data.len() {
                    return Err(GfxError("patch column missing terminator".into()));
                }
                let topdelta = data[cursor];
                if topdelta == 0xff {
                    break;
                }
                if cursor + 4 > data.len() {
                    return Err(GfxError("patch post header truncated".into()));
                }
                let length = data[cursor + 1] as usize;
                let Some(src) = data.get(cursor + 3..cursor + 3 + length) else {
                    return Err(GfxError("patch post pixels truncated".into()));
                };
                let mut raw = vec![0u8; 128];
                let raw_start = cursor + 3;
                let avail = data.len().saturating_sub(raw_start).min(128);
                raw[..avail].copy_from_slice(&data[raw_start..raw_start + avail]);
                posts.push(Post {
                    top_delta: topdelta as usize,
                    length,
                    pixels: src.to_vec(),
                    raw,
                });
                cursor = cursor
                    .checked_add(length + 4)
                    .ok_or_else(|| GfxError("patch post offset overflow".into()))?;
            }
            columns.push(posts);
        }
        Ok(Self {
            width,
            height,
            left_offset,
            top_offset,
            columns,
        })
    }

    /// Convert this patch into a flat column-major texture for wall/column
    /// drawing. Missing transparent pixels are zero.
    pub fn to_columns(&self) -> Vec<Vec<u8>> {
        let mut out = vec![vec![0u8; self.height]; self.width];
        for (x, posts) in self.columns.iter().enumerate() {
            for post in posts {
                for (i, &pixel) in post.pixels.iter().enumerate() {
                    let y = post.top_delta + i;
                    if y < self.height {
                        out[x][y] = pixel;
                    }
                }
            }
        }
        out
    }
}

/// Indexed 8-bit framebuffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framebuffer {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

impl Framebuffer {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width * height],
        }
    }

    pub fn clear(&mut self, color: u8) {
        self.pixels.fill(color);
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.pixels[y * self.width + x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, color: u8) {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x] = color;
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u8) {
        for yy in y..y + h {
            for xx in x..x + w {
                if xx >= 0 && yy >= 0 && (xx as usize) < self.width && (yy as usize) < self.height {
                    self.pixels[yy as usize * self.width + xx as usize] = color;
                }
            }
        }
    }

    /// FNV-1a 64-bit hash over a rectangular region in row-major order.
    pub fn region_hash(&self, x: usize, y: usize, w: usize, h: usize) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for yy in y..(y + h).min(self.height) {
            for xx in x..(x + w).min(self.width) {
                hash ^= u64::from(self.pixels[yy * self.width + xx]);
                hash = hash.wrapping_mul(0x100_0000_01b3);
            }
        }
        hash
    }

    /// Convert indexed pixels to 24-bit RGB using a 256-colour palette.
    pub fn to_rgb(&self, palette: &[u8; 768]) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 3);
        for &index in &self.pixels {
            let i = usize::from(index) * 3;
            out.push(palette[i]);
            out.push(palette[i + 1]);
            out.push(palette[i + 2]);
        }
        out
    }

    /// Encode a 24-bit uncompressed BMP using the supplied palette.
    pub fn encode_bmp(&self, palette: &[u8; 768]) -> Vec<u8> {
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
            for x in 0..self.width {
                let index = usize::from(self.pixels[y * self.width + x]) * 3;
                out.push(palette[index + 2]);
                out.push(palette[index + 1]);
                out.push(palette[index]);
            }
            out.resize(out.len() + (row_stride - self.width * 3), 0);
        }
        out
    }
}

/// Parse a PLAYPAL lump into 14 RGB palettes of 768 bytes.
pub fn parse_playpal(data: &[u8]) -> Vec<[u8; 768]> {
    let (chunks, _) = data.as_chunks::<768>();
    chunks.to_vec()
}

/// Draw a decoded patch onto a framebuffer (`V_DrawPatch` coordinates:
/// `x`/`y` are the patch origin, subtracted by its embedded offsets).
pub fn draw_patch(fb: &mut Framebuffer, patch: &Patch, x: i32, y: i32, remap: Option<&[u8; 256]>) {
    let x0 = x - patch.left_offset;
    let y0 = y - patch.top_offset;
    for (col, posts) in patch.columns.iter().enumerate() {
        let px = x0 + col as i32;
        if px < 0 || px as usize >= fb.width {
            continue;
        }
        for post in posts {
            for (i, &pixel) in post.pixels.iter().enumerate() {
                let py = y0 + post.top_delta as i32 + i as i32;
                if py < 0 || py as usize >= fb.height {
                    continue;
                }
                let color = remap.map_or(pixel, |table| table[usize::from(pixel)]);
                fb.pixels[py as usize * fb.width + px as usize] = color;
            }
        }
    }
}

/// Draw raw pixel run with horizontal clipping.
pub fn draw_patch_raw(
    fb: &mut Framebuffer,
    patch: &Patch,
    x: i32,
    y: i32,
    remap: Option<&[u8; 256]>,
) {
    let x0 = x - patch.left_offset;
    let y0 = y - patch.top_offset;
    for (col, posts) in patch.columns.iter().enumerate() {
        let px = x0 + col as i32;
        if px < 0 || px as usize >= fb.width {
            continue;
        }
        for post in posts {
            for (i, &pixel) in post.pixels.iter().enumerate() {
                let py = y0 + post.top_delta as i32 + i as i32;
                if py < 0 || py as usize >= fb.height {
                    continue;
                }
                let color = remap.map_or(pixel, |table| table[usize::from(pixel)]);
                fb.pixels[py as usize * fb.width + px as usize] = color;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_patch_and_draws_pixels() {
        // 1x2 patch with one post of 2 pixels at y=0.
        let mut data = Vec::new();
        data.extend_from_slice(&1i16.to_le_bytes()); // width
        data.extend_from_slice(&2i16.to_le_bytes()); // height
        data.extend_from_slice(&0i16.to_le_bytes());
        data.extend_from_slice(&0i16.to_le_bytes());
        data.extend_from_slice(&12i32.to_le_bytes()); // column offset
        data.extend_from_slice(&[0, 2, 0, 7, 9, 0, 0xff]);
        let patch = Patch::decode(&data).unwrap();
        assert_eq!(patch.width, 1);
        assert_eq!(patch.height, 2);
        let mut fb = Framebuffer::new(4, 4);
        draw_patch(&mut fb, &patch, 1, 1, None);
        assert_eq!(fb.get(1, 1), 7);
        assert_eq!(fb.get(1, 2), 9);
    }
}
