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

/// Upper bounds guarding patch decoding against hostile/huge inputs.
const MAX_PATCH_DIM: usize = 4096;
const MAX_PATCH_POSTS: usize = 65_536;
const MAX_PATCH_PIXEL_BYTES: usize = 16 * 1024 * 1024;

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
        if width > MAX_PATCH_DIM || height > MAX_PATCH_DIM {
            return Err(GfxError(format!(
                "patch dimensions {width}x{height} exceed limit"
            )));
        }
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
        let mut post_count = 0usize;
        let mut pixel_bytes = 0usize;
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
                if cursor.checked_add(4).is_none_or(|end| end > data.len()) {
                    return Err(GfxError("patch post header truncated".into()));
                }
                let length = data[cursor + 1] as usize;
                let raw_start = cursor
                    .checked_add(3)
                    .ok_or_else(|| GfxError("patch post offset overflow".into()))?;
                let src_end = raw_start
                    .checked_add(length)
                    .ok_or_else(|| GfxError("patch post offset overflow".into()))?;
                let Some(src) = data.get(raw_start..src_end) else {
                    return Err(GfxError("patch post pixels truncated".into()));
                };
                post_count += 1;
                pixel_bytes = pixel_bytes.saturating_add(length);
                if post_count > MAX_PATCH_POSTS || pixel_bytes > MAX_PATCH_PIXEL_BYTES {
                    return Err(GfxError("patch post count/size exceeds limit".into()));
                }
                let mut raw = vec![0u8; 128];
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
    let x0 = i64::from(x) - i64::from(patch.left_offset);
    let y0 = i64::from(y) - i64::from(patch.top_offset);
    for (col, posts) in patch.columns.iter().enumerate() {
        let px = x0 + col as i64;
        if px < 0 || px >= fb.width as i64 {
            continue;
        }
        for post in posts {
            for (i, &pixel) in post.pixels.iter().enumerate() {
                let py = y0 + post.top_delta as i64 + i as i64;
                if py < 0 || py >= fb.height as i64 {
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
    let x0 = i64::from(x) - i64::from(patch.left_offset);
    let y0 = i64::from(y) - i64::from(patch.top_offset);
    for (col, posts) in patch.columns.iter().enumerate() {
        let px = x0 + col as i64;
        if px < 0 || px >= fb.width as i64 {
            continue;
        }
        for post in posts {
            for (i, &pixel) in post.pixels.iter().enumerate() {
                let py = y0 + post.top_delta as i64 + i as i64;
                if py < 0 || py >= fb.height as i64 {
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

/// Doom gamma correction tables (`gammatable[5][256]` in `v_video.c`).
pub static GAMMA_TABLE: [[u8; 256]; 5] = [
    [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
        26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48,
        49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71,
        72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94,
        95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113,
        114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 128, 129, 130,
        131, 132, 133, 134, 135, 136, 137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148,
        149, 150, 151, 152, 153, 154, 155, 156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166,
        167, 168, 169, 170, 171, 172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184,
        185, 186, 187, 188, 189, 190, 191, 192, 193, 194, 195, 196, 197, 198, 199, 200, 201, 202,
        203, 204, 205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 215, 216, 217, 218, 219, 220,
        221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 235, 236, 237, 238,
        239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255,
    ],
    [
        2, 4, 5, 7, 8, 10, 11, 12, 14, 15, 16, 18, 19, 20, 21, 23, 24, 25, 26, 27, 29, 30, 31, 32,
        33, 34, 36, 37, 38, 39, 40, 41, 42, 44, 45, 46, 47, 48, 49, 50, 51, 52, 54, 55, 56, 57, 58,
        59, 60, 61, 62, 63, 64, 65, 66, 67, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82,
        83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103,
        104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121,
        122, 123, 124, 125, 126, 127, 128, 129, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138,
        139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 148, 149, 150, 151, 152, 153, 154, 155,
        156, 157, 158, 159, 160, 161, 162, 163, 163, 164, 165, 166, 167, 168, 169, 170, 171, 172,
        173, 174, 175, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186, 186, 187, 188,
        189, 190, 191, 192, 193, 194, 195, 196, 196, 197, 198, 199, 200, 201, 202, 203, 204, 205,
        205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 214, 215, 216, 217, 218, 219, 220, 221,
        222, 222, 223, 224, 225, 226, 227, 228, 229, 230, 230, 231, 232, 233, 234, 235, 236, 237,
        237, 238, 239, 240, 241, 242, 243, 244, 245, 245, 246, 247, 248, 249, 250, 251, 252, 252,
        253, 254, 255,
    ],
    [
        4, 7, 9, 11, 13, 15, 17, 19, 21, 22, 24, 26, 27, 29, 30, 32, 33, 35, 36, 38, 39, 40, 42,
        43, 45, 46, 47, 48, 50, 51, 52, 54, 55, 56, 57, 59, 60, 61, 62, 63, 65, 66, 67, 68, 69, 70,
        72, 73, 74, 75, 76, 77, 78, 79, 80, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95,
        96, 97, 98, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 114,
        115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132,
        133, 133, 134, 135, 136, 137, 138, 139, 140, 141, 142, 143, 144, 144, 145, 146, 147, 148,
        149, 150, 151, 152, 153, 153, 154, 155, 156, 157, 158, 159, 160, 160, 161, 162, 163, 164,
        165, 166, 166, 167, 168, 169, 170, 171, 172, 172, 173, 174, 175, 176, 177, 178, 178, 179,
        180, 181, 182, 183, 183, 184, 185, 186, 187, 188, 188, 189, 190, 191, 192, 193, 193, 194,
        195, 196, 197, 197, 198, 199, 200, 201, 201, 202, 203, 204, 205, 206, 206, 207, 208, 209,
        210, 210, 211, 212, 213, 213, 214, 215, 216, 217, 217, 218, 219, 220, 221, 221, 222, 223,
        224, 224, 225, 226, 227, 228, 228, 229, 230, 231, 231, 232, 233, 234, 235, 235, 236, 237,
        238, 238, 239, 240, 241, 241, 242, 243, 244, 244, 245, 246, 247, 247, 248, 249, 250, 251,
        251, 252, 253, 254, 254, 255,
    ],
    [
        8, 12, 16, 19, 22, 24, 27, 29, 31, 34, 36, 38, 40, 41, 43, 45, 47, 49, 50, 52, 53, 55, 57,
        58, 60, 61, 63, 64, 65, 67, 68, 70, 71, 72, 74, 75, 76, 77, 79, 80, 81, 82, 84, 85, 86, 87,
        88, 90, 91, 92, 93, 94, 95, 96, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109,
        110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127,
        128, 129, 130, 131, 132, 133, 134, 135, 135, 136, 137, 138, 139, 140, 141, 142, 143, 143,
        144, 145, 146, 147, 148, 149, 150, 150, 151, 152, 153, 154, 155, 155, 156, 157, 158, 159,
        160, 160, 161, 162, 163, 164, 165, 165, 166, 167, 168, 169, 169, 170, 171, 172, 173, 173,
        174, 175, 176, 176, 177, 178, 179, 180, 180, 181, 182, 183, 183, 184, 185, 186, 186, 187,
        188, 189, 189, 190, 191, 192, 192, 193, 194, 195, 195, 196, 197, 197, 198, 199, 200, 200,
        201, 202, 202, 203, 204, 205, 205, 206, 207, 207, 208, 209, 210, 210, 211, 212, 212, 213,
        214, 214, 215, 216, 216, 217, 218, 219, 219, 220, 221, 221, 222, 223, 223, 224, 225, 225,
        226, 227, 227, 228, 229, 229, 230, 231, 231, 232, 233, 233, 234, 235, 235, 236, 237, 237,
        238, 238, 239, 240, 240, 241, 242, 242, 243, 244, 244, 245, 246, 246, 247, 247, 248, 249,
        249, 250, 251, 251, 252, 253, 253, 254, 254, 255,
    ],
    [
        16, 23, 28, 32, 36, 39, 42, 45, 48, 50, 53, 55, 57, 60, 62, 64, 66, 68, 69, 71, 73, 75, 76,
        78, 80, 81, 83, 84, 86, 87, 89, 90, 92, 93, 94, 96, 97, 98, 100, 101, 102, 103, 105, 106,
        107, 108, 109, 110, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125,
        126, 128, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138, 139, 140, 141, 142, 143,
        143, 144, 145, 146, 147, 148, 149, 150, 150, 151, 152, 153, 154, 155, 155, 156, 157, 158,
        159, 159, 160, 161, 162, 163, 163, 164, 165, 166, 166, 167, 168, 169, 169, 170, 171, 172,
        172, 173, 174, 175, 175, 176, 177, 177, 178, 179, 180, 180, 181, 182, 182, 183, 184, 184,
        185, 186, 187, 187, 188, 189, 189, 190, 191, 191, 192, 193, 193, 194, 195, 195, 196, 196,
        197, 198, 198, 199, 200, 200, 201, 202, 202, 203, 203, 204, 205, 205, 206, 207, 207, 208,
        208, 209, 210, 210, 211, 211, 212, 213, 213, 214, 214, 215, 216, 216, 217, 217, 218, 219,
        219, 220, 220, 221, 221, 222, 223, 223, 224, 224, 225, 225, 226, 227, 227, 228, 228, 229,
        229, 230, 230, 231, 232, 232, 233, 233, 234, 234, 235, 235, 236, 236, 237, 237, 238, 239,
        239, 240, 240, 241, 241, 242, 242, 243, 243, 244, 244, 245, 245, 246, 246, 247, 247, 248,
        248, 249, 249, 250, 250, 251, 251, 252, 252, 253, 254, 254, 255, 255,
    ],
];

/// Apply Doom's `usegamma` palette correction to an RGB triple palette.
pub fn gamma_palette(palette: &[u8; 768], usegamma: i32) -> [u8; 768] {
    let table = &GAMMA_TABLE[usegamma.clamp(0, 4) as usize];
    let mut out = [0u8; 768];
    for (dst, src) in out.iter_mut().zip(palette.iter()) {
        *dst = table[*src as usize];
    }
    out
}

#[cfg(test)]
mod gamma_tests {
    use super::*;

    #[test]
    fn gamma_tables_match_reference_shape_and_endpoints() {
        for table in &GAMMA_TABLE {
            assert_eq!(table[255], 255);
        }
        assert_eq!(GAMMA_TABLE[0][0], 1);
        let mut pal = [0u8; 768];
        for (i, b) in pal.iter_mut().enumerate() {
            *b = (i % 256) as u8;
        }
        let gamma0 = gamma_palette(&pal, 0);
        assert_eq!(gamma0[0], GAMMA_TABLE[0][0]);
        let gamma1 = gamma_palette(&pal, 1);
        assert_eq!(gamma1[100], GAMMA_TABLE[1][100]);
        assert_eq!(gamma_palette(&pal, 99), gamma_palette(&pal, 4));
    }
}
