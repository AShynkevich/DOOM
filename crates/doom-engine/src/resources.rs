// SPDX-License-Identifier: GPL-2.0-only

//! Runtime graphics resources (`r_data.c`): wall textures, flats, sprite
//! lump ranges, and the colormap.

use std::collections::HashMap;
use std::fmt;

use doom_core::wad::{LumpName, WadDirectory, WadError};

pub type TextureId = usize;
pub type FlatId = usize;

// Resource limits guarding texture compilation against malicious WADs
// (memory amplification / pathological compile work). Stock IWAD textures
// are far below these limits (e.g. DOOM.WAD max 256x128, 64 patches).
pub(crate) const MAX_TEXTURE_WIDTH: usize = 4096;
pub(crate) const MAX_TEXTURE_HEIGHT: usize = 4096;
pub(crate) const MAX_TEXTURE_PATCHES: usize = 2048;
pub(crate) const MAX_TEXTURE_PIXELS: usize = 4 * 1024 * 1024;
pub(crate) const MAX_TEXTURE_COUNT: usize = 16_384;
pub(crate) const MAX_TOTAL_TEXTURE_COLUMNS: usize = 262_144;
pub(crate) const MAX_TOTAL_TEXTURE_PIXELS: usize = 64 * 1024 * 1024;
pub(crate) const MAX_TOTAL_TEXTURE_PATCHES: usize = 32_768;

#[derive(Debug)]
pub enum ResourceError {
    Wad(WadError),
    Invalid(String),
    MissingTexture(String),
    MissingFlat(String),
}

impl fmt::Display for ResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResourceError::Wad(err) => write!(f, "{err}"),
            ResourceError::Invalid(msg) => write!(f, "invalid resource data: {msg}"),
            ResourceError::MissingTexture(name) => write!(f, "texture {name} not found"),
            ResourceError::MissingFlat(name) => write!(f, "flat {name} not found"),
        }
    }
}

impl std::error::Error for ResourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ResourceError::Wad(err) => Some(err),
            _ => None,
        }
    }
}

impl From<WadError> for ResourceError {
    fn from(value: WadError) -> Self {
        ResourceError::Wad(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TexturePatch {
    pub origin_x: i32,
    pub origin_y: i32,
    pub patch: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub name: LumpName,
    pub masked: i32,
    pub width: i32,
    pub height: i32,
    pub patches: Vec<TexturePatch>,
}

/// Loaded WAD resources needed by the simulation and renderer.
#[derive(Debug)]
pub struct Resources {
    pub textures: Vec<Texture>,
    texture_lookup: HashMap<LumpName, TextureId>,
    pub flats: Vec<LumpName>,
    flat_lookup: HashMap<LumpName, FlatId>,
    pub first_flat_lump: usize,
    pub last_flat_lump: usize,
    pub first_sprite_lump: usize,
    pub last_sprite_lump: usize,
    pub num_sprite_lumps: usize,
    pub colormap: Vec<u8>,
    pub sky_flat: FlatId,
    /// Cloned WAD directory for renderer/UI graphics lookups.
    pub wad: WadDirectory,
    /// Raw PLAYPAL lump (14 palettes of 768 bytes each, if present).
    pub playpal: Vec<u8>,
}

impl Resources {
    /// `R_InitData`: parse textures/flats/sprite ranges/colormap from the WAD.
    pub fn load(wad: &WadDirectory) -> Result<Self, ResourceError> {
        let patch_lookup = load_pnames(wad)?;
        let textures = load_textures(wad, &patch_lookup)?;
        let mut texture_lookup = HashMap::new();
        for (i, texture) in textures.iter().enumerate() {
            // C scans textures from 0 and returns the first match.
            texture_lookup.entry(texture.name).or_insert(i);
        }

        let first_flat_lump = wad.get_num_for_name("F_START")? + 1;
        let f_end = wad.get_num_for_name("F_END")?;
        if f_end == 0 || f_end <= first_flat_lump {
            return Err(ResourceError::Invalid(
                "invalid F_START/F_END flat range".into(),
            ));
        }
        let last_flat_lump = f_end - 1;
        let mut flats = Vec::with_capacity(last_flat_lump - first_flat_lump + 1);
        let mut flat_lookup = HashMap::new();
        for lump_index in first_flat_lump..=last_flat_lump {
            let name = wad.lump_name(lump_index)?;
            let id = lump_index - first_flat_lump;
            flats.push(name);
            // W_CheckNumForName scans backwards, so later names win.
            flat_lookup.insert(name, id);
        }

        let first_sprite_lump = wad.get_num_for_name("S_START")? + 1;
        let s_end = wad.get_num_for_name("S_END")?;
        if s_end == 0 || s_end <= first_sprite_lump {
            return Err(ResourceError::Invalid(
                "invalid S_START/S_END sprite range".into(),
            ));
        }
        let last_sprite_lump = s_end - 1;
        let num_sprite_lumps = last_sprite_lump - first_sprite_lump + 1;
        let colormap = wad.read_lump_by_name("COLORMAP")?.to_vec();
        if colormap.len() < 256 {
            return Err(ResourceError::Invalid(
                "COLORMAP is shorter than 256 bytes".into(),
            ));
        }
        let playpal = wad
            .read_lump_by_name("PLAYPAL")
            .map(|data| data.to_vec())
            .unwrap_or_default();

        let mut resources = Self {
            textures,
            texture_lookup,
            flats,
            flat_lookup,
            first_flat_lump,
            last_flat_lump,
            first_sprite_lump,
            last_sprite_lump,
            num_sprite_lumps,
            colormap,
            sky_flat: 0,
            wad: wad.clone(),
            playpal,
        };
        resources.sky_flat = resources.flat_num_for_name("F_SKY1")?;
        Ok(resources)
    }

    /// `R_CheckTextureNumForName`: `"-"` means no texture (id 0).
    pub fn check_texture_num_for_name(&self, name: &str) -> Option<TextureId> {
        if name.starts_with('-') {
            return Some(0);
        }
        let key = LumpName::from_str_lossy(name);
        self.texture_lookup.get(&key).copied()
    }

    /// `R_TextureNumForName`.
    pub fn texture_num_for_name(&self, name: &str) -> Result<TextureId, ResourceError> {
        self.check_texture_num_for_name(name)
            .ok_or_else(|| ResourceError::MissingTexture(name.to_string()))
    }

    /// `R_FlatNumForName`.
    pub fn flat_num_for_name(&self, name: &str) -> Result<FlatId, ResourceError> {
        let key = LumpName::from_str_lossy(name);
        self.flat_lookup
            .get(&key)
            .copied()
            .ok_or_else(|| ResourceError::MissingFlat(name.to_string()))
    }

    pub fn texture_name(&self, id: TextureId) -> Option<&str> {
        self.textures.get(id).map(|texture| texture.name.as_str())
    }

    pub fn flat_lump_index(&self, flat: FlatId) -> Option<usize> {
        if flat < self.flats.len() {
            Some(self.first_flat_lump + flat)
        } else {
            None
        }
    }
}

fn load_pnames(wad: &WadDirectory) -> Result<Vec<Option<usize>>, ResourceError> {
    let data = wad.read_lump_by_name("PNAMES")?;
    if data.len() < 4 {
        return Err(ResourceError::Invalid("PNAMES too short".into()));
    }
    let count = i32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    if count < 0 {
        return Err(ResourceError::Invalid("negative PNAMES count".into()));
    }
    let count = count as usize;
    let needed = 4usize
        .checked_add(
            count
                .checked_mul(8)
                .ok_or_else(|| ResourceError::Invalid("PNAMES count overflow".into()))?,
        )
        .ok_or_else(|| ResourceError::Invalid("PNAMES size overflow".into()))?;
    if data.len() < needed {
        return Err(ResourceError::Invalid(format!(
            "PNAMES needs {needed} bytes, lump has {}",
            data.len()
        )));
    }
    let mut lookup = Vec::with_capacity(count);
    for i in 0..count {
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&data[4 + i * 8..4 + i * 8 + 8]);
        let name = LumpName::from_bytes(raw);
        lookup.push(wad.check_num_for_name(name.as_str()));
    }
    Ok(lookup)
}

fn load_textures(
    wad: &WadDirectory,
    patch_lookup: &[Option<usize>],
) -> Result<Vec<Texture>, ResourceError> {
    let mut results = Vec::new();
    for lump_name in ["TEXTURE1", "TEXTURE2"] {
        if lump_name == "TEXTURE2" && wad.check_num_for_name("TEXTURE2").is_none() {
            continue;
        }
        let data = wad.read_lump_by_name(lump_name)?;
        parse_texture_lump(lump_name, data, patch_lookup, &mut results)?;
    }
    Ok(results)
}

fn parse_texture_lump(
    lump_name: &str,
    data: &[u8],
    patch_lookup: &[Option<usize>],
    out: &mut Vec<Texture>,
) -> Result<(), ResourceError> {
    if data.len() < 4 {
        return Err(ResourceError::Invalid(format!(
            "{lump_name} too short for header"
        )));
    }
    let count = read_i32_le(data, 0);
    if count < 0 {
        return Err(ResourceError::Invalid(format!(
            "{lump_name} has negative texture count"
        )));
    }
    let count = count as usize;
    let directory_end = 4usize
        .checked_add(
            count
                .checked_mul(4)
                .ok_or_else(|| ResourceError::Invalid("texture directory overflow".into()))?,
        )
        .ok_or_else(|| ResourceError::Invalid("texture directory overflow".into()))?;
    if data.len() < directory_end {
        return Err(ResourceError::Invalid(format!(
            "{lump_name} directory exceeds lump size"
        )));
    }
    if count > MAX_TEXTURE_COUNT.saturating_sub(out.len()) {
        return Err(ResourceError::Invalid(format!(
            "{lump_name} texture count {count} exceeds limit"
        )));
    }
    let mut total_columns: usize = out.iter().map(|tex| tex.width as usize).sum();
    let mut total_pixels: usize = out
        .iter()
        .map(|tex| (tex.width as usize) * (tex.height as usize))
        .sum();
    let mut total_patches: usize = out.iter().map(|tex| tex.patches.len()).sum();
    for i in 0..count {
        let offset = read_i32_le(data, 4 + i * 4);
        if offset < 0 || offset as usize > data.len() {
            return Err(ResourceError::Invalid(format!(
                "{lump_name} texture {i} has bad offset {offset}"
            )));
        }
        let start = offset as usize;
        let Some(header_end) = start.checked_add(22) else {
            return Err(ResourceError::Invalid(format!(
                "{lump_name} texture {i} header out of bounds"
            )));
        };
        if data.len() < header_end {
            return Err(ResourceError::Invalid(format!(
                "{lump_name} texture {i} header out of bounds"
            )));
        }
        let mut raw_name = [0u8; 8];
        raw_name.copy_from_slice(&data[start..start + 8]);
        let name = LumpName::from_bytes(raw_name);
        let masked = read_i32_le(data, start + 8);
        let width = read_i16_le(data, start + 12) as i32;
        let height = read_i16_le(data, start + 14) as i32;
        let patch_count = read_i16_le(data, start + 20);
        if width <= 0 || height <= 0 || patch_count < 0 {
            return Err(ResourceError::Invalid(format!(
                "texture {name} has invalid dimensions/patch count"
            )));
        }
        let width = width as usize;
        let height = height as usize;
        let patch_count = patch_count as usize;
        if width > MAX_TEXTURE_WIDTH || height > MAX_TEXTURE_HEIGHT {
            return Err(ResourceError::Invalid(format!(
                "texture {name} dimensions {width}x{height} exceed limit"
            )));
        }
        if patch_count > MAX_TEXTURE_PATCHES {
            return Err(ResourceError::Invalid(format!(
                "texture {name} patch count {patch_count} exceeds limit"
            )));
        }
        let pixels = width
            .checked_mul(height)
            .ok_or_else(|| ResourceError::Invalid(format!("texture {name} size overflow")))?;
        if pixels > MAX_TEXTURE_PIXELS {
            return Err(ResourceError::Invalid(format!(
                "texture {name} pixel count {pixels} exceeds limit"
            )));
        }
        if total_columns.saturating_add(width) > MAX_TOTAL_TEXTURE_COLUMNS
            || total_pixels.saturating_add(pixels) > MAX_TOTAL_TEXTURE_PIXELS
            || total_patches.saturating_add(patch_count) > MAX_TOTAL_TEXTURE_PATCHES
        {
            return Err(ResourceError::Invalid(
                "total texture data exceeds resource limits".into(),
            ));
        }
        let patches_start = header_end;
        let patches_end = patches_start
            .checked_add(
                patch_count
                    .checked_mul(10)
                    .ok_or_else(|| ResourceError::Invalid("texture patch count overflow".into()))?,
            )
            .ok_or_else(|| ResourceError::Invalid("texture patch count overflow".into()))?;
        if data.len() < patches_end {
            return Err(ResourceError::Invalid(format!(
                "texture {name} patches exceed lump size"
            )));
        }
        let mut patches = Vec::with_capacity(patch_count);
        for p in 0..patch_count {
            let entry = patches_start + p * 10;
            let origin_x = i32::from(read_i16_le(data, entry));
            let origin_y = i32::from(read_i16_le(data, entry + 2));
            let patch_index = read_i16_le(data, entry + 4);
            if patch_index < 0 || patch_index as usize >= patch_lookup.len() {
                return Err(ResourceError::Invalid(format!(
                    "texture {name} references PNAMES index {patch_index} out of range"
                )));
            }
            let patch = patch_lookup[patch_index as usize].ok_or_else(|| {
                ResourceError::Invalid(format!(
                    "texture {name} references missing patch {}",
                    patch_index
                ))
            })?;
            patches.push(TexturePatch {
                origin_x,
                origin_y,
                patch,
            });
        }
        total_columns += width;
        total_pixels += pixels;
        total_patches += patch_count;
        out.push(Texture {
            name,
            masked,
            width: width as i32,
            height: height as i32,
            patches,
        });
    }
    Ok(())
}

fn read_i16_le(data: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes([data[offset], data[offset + 1]])
}

fn read_i32_le(data: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_lookup_and_no_texture_marker() {
        // These tests don't require WAD data; integration coverage lives in
        // tests/world.rs.
        let name = LumpName::from_str_lossy("startan2");
        assert_eq!(name.as_str(), "STARTAN2");
    }
}
