// SPDX-License-Identifier: GPL-2.0-only

//! WAD file and lump directory handling (`w_wad.c`).

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::map;

/// Eight-byte, zero-padded, ASCII-uppercased lump name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LumpName([u8; 8]);

impl LumpName {
    /// Normalize raw bytes exactly like the C code expects WAD names to be
    /// stored: uppercase ASCII, zero padded after the first NUL.
    pub fn from_bytes(raw: [u8; 8]) -> Self {
        let mut name = [0u8; 8];
        for (i, &b) in raw.iter().enumerate() {
            if b == 0 {
                break;
            }
            name[i] = b.to_ascii_uppercase();
        }
        Self(name)
    }

    /// Build a name from a string, truncating to 8 bytes like `strncpy`.
    pub fn from_str_lossy(name: &str) -> Self {
        let mut raw = [0u8; 8];
        for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
            *dst = src;
        }
        Self::from_bytes(raw)
    }

    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(8);
        // WAD names are ASCII in practice; avoid panicking on weird data.
        std::str::from_utf8(&self.0[..end]).unwrap_or("")
    }
}

impl fmt::Debug for LumpName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LumpName({:?})", self.as_str())
    }
}

impl fmt::Display for LumpName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// WAD header values (`wadinfo_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WadHeader {
    pub identification: [u8; 4],
    pub num_lumps: usize,
    pub info_table_offset: usize,
}

impl WadHeader {
    pub fn is_iwad(&self) -> bool {
        &self.identification == b"IWAD"
    }

    pub fn is_pwad(&self) -> bool {
        &self.identification == b"PWAD"
    }

    pub fn identification_str(&self) -> &str {
        std::str::from_utf8(&self.identification).unwrap_or("????")
    }
}

#[derive(Debug)]
pub enum WadError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    TooShort {
        name: String,
        needed: usize,
        actual: usize,
    },
    BadIdentification {
        name: String,
        actual: [u8; 4],
    },
    BadDirectory {
        name: String,
        detail: String,
    },
    InvalidLump {
        name: String,
        index: usize,
        detail: String,
    },
    NotFound(String),
    OutOfRange(usize),
    FileNameTooLong(String),
}

impl fmt::Display for WadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WadError::Io { path, source } => {
                write!(f, "failed to read {}: {source}", path.display())
            }
            WadError::TooShort {
                name,
                needed,
                actual,
            } => write!(
                f,
                "{name}: file too short (need at least {needed} bytes, have {actual})"
            ),
            WadError::BadIdentification { name, actual } => {
                write!(f, "{name}: not a WAD (identification {actual:?})")
            }
            WadError::BadDirectory { name, detail } => {
                write!(f, "{name}: invalid WAD directory ({detail})")
            }
            WadError::InvalidLump {
                name,
                index,
                detail,
            } => write!(f, "{name}: invalid lump {index}: {detail}"),
            WadError::NotFound(name) => write!(f, "lump {name} not found"),
            WadError::OutOfRange(index) => write!(f, "lump index {index} out of range"),
            WadError::FileNameTooLong(path) => {
                write!(f, "{path}: filename base is longer than 8 characters")
            }
        }
    }
}

impl std::error::Error for WadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            WadError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lump {
    pub name: LumpName,
    pub source: usize,
    pub position: usize,
    pub size: usize,
}

#[derive(Debug, Clone)]
struct WadSource {
    name: String,
    data: Vec<u8>,
    header: Option<WadHeader>,
}

/// Collection of loaded WAD/single-lump files with the combined lump
/// directory, mirroring `w_wad.c` (`W_AddFile`, `W_CheckNumForName`, ...).
#[derive(Default, Clone)]
pub struct WadDirectory {
    sources: Vec<WadSource>,
    lumps: Vec<Lump>,
}

impl fmt::Debug for WadDirectory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WadDirectory")
            .field("sources", &self.sources.len())
            .field("lumps", &self.lumps.len())
            .finish()
    }
}

impl WadDirectory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a WAD or single-lump file from disk (`W_AddFile`).
    pub fn add_file(&mut self, path: impl AsRef<Path>) -> Result<(), WadError> {
        let path = path.as_ref();
        let data = fs::read(path).map_err(|source| WadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let label = path.display().to_string();
        let is_wad = path
            .extension()
            .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"));
        if is_wad {
            self.add_wad_bytes(&label, data)
        } else {
            let base = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name =
                extract_file_base(&base).ok_or_else(|| WadError::FileNameTooLong(label.clone()))?;
            self.sources.push(WadSource {
                name: label,
                data: data.clone(),
                header: None,
            });
            let source = self.sources.len() - 1;
            let size = data.len();
            self.lumps.push(Lump {
                name,
                source,
                position: 0,
                size,
            });
            Ok(())
        }
    }

    /// Add an in-memory WAD archive (used by tests/tools).
    pub fn add_wad_bytes(&mut self, label: &str, data: Vec<u8>) -> Result<(), WadError> {
        let header = parse_wad_header(label, &data)?;
        let source_index = self.sources.len();
        let info_start = header.info_table_offset;
        let info_end = info_start
            .checked_add(header.num_lumps.checked_mul(16).ok_or_else(|| {
                WadError::BadDirectory {
                    name: label.to_string(),
                    detail: "directory size overflow".into(),
                }
            })?)
            .ok_or_else(|| WadError::BadDirectory {
                name: label.to_string(),
                detail: "directory offset overflow".into(),
            })?;
        if info_end > data.len() {
            return Err(WadError::BadDirectory {
                name: label.to_string(),
                detail: format!("directory ends at {info_end}, file is {} bytes", data.len()),
            });
        }

        let mut new_lumps = Vec::with_capacity(header.num_lumps);
        for i in 0..header.num_lumps {
            let entry = info_start + i * 16;
            let file_pos = read_i32_le(&data, entry) as i64;
            let size = read_i32_le(&data, entry + 4) as i64;
            if file_pos < 0 || size < 0 {
                return Err(WadError::InvalidLump {
                    name: label.to_string(),
                    index: i,
                    detail: format!("negative offset/size ({file_pos}, {size})"),
                });
            }
            let file_pos = file_pos as usize;
            let size = size as usize;
            if file_pos > data.len() || size > data.len() - file_pos {
                return Err(WadError::InvalidLump {
                    name: label.to_string(),
                    index: i,
                    detail: format!(
                        "range {file_pos}..{} exceeds file size {}",
                        file_pos.saturating_add(size),
                        data.len()
                    ),
                });
            }
            let mut raw_name = [0u8; 8];
            raw_name.copy_from_slice(&data[entry + 8..entry + 16]);
            new_lumps.push(Lump {
                name: LumpName::from_bytes(raw_name),
                source: source_index,
                position: file_pos,
                size,
            });
        }

        self.sources.push(WadSource {
            name: label.to_string(),
            data,
            header: Some(header),
        });
        self.lumps.extend(new_lumps);
        Ok(())
    }

    /// Add a plain single memory lump, as `W_AddFile` does for non-WAD files.
    pub fn add_single_lump(&mut self, label: &str, name: LumpName, data: Vec<u8>) {
        let source = self.sources.len();
        let size = data.len();
        self.sources.push(WadSource {
            name: label.to_string(),
            data,
            header: None,
        });
        self.lumps.push(Lump {
            name,
            source,
            position: 0,
            size,
        });
    }

    pub fn num_lumps(&self) -> usize {
        self.lumps.len()
    }

    pub fn sources(&self) -> impl Iterator<Item = (&str, Option<WadHeader>)> {
        self.sources
            .iter()
            .map(|source| (source.name.as_str(), source.header))
    }

    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    pub fn lumps(&self) -> &[Lump] {
        &self.lumps
    }

    pub fn lump(&self, index: usize) -> Result<&Lump, WadError> {
        self.lumps.get(index).ok_or(WadError::OutOfRange(index))
    }

    pub fn lump_name(&self, index: usize) -> Result<LumpName, WadError> {
        Ok(self.lump(index)?.name)
    }

    /// `W_CheckNumForName`: scan backwards (newest WAD/patch wins),
    /// case-insensitive.
    pub fn check_num_for_name(&self, name: &str) -> Option<usize> {
        let wanted = LumpName::from_str_lossy(name);
        self.lumps.iter().rposition(|lump| lump.name == wanted)
    }

    /// `W_GetNumForName`: lookup that errors when missing.
    pub fn get_num_for_name(&self, name: &str) -> Result<usize, WadError> {
        self.check_num_for_name(name)
            .ok_or_else(|| WadError::NotFound(name.to_string()))
    }

    /// `W_LumpLength`.
    pub fn lump_length(&self, index: usize) -> Result<usize, WadError> {
        Ok(self.lump(index)?.size)
    }

    /// `W_ReadLump` / `W_CacheLumpNum` data access.
    pub fn read_lump(&self, index: usize) -> Result<&[u8], WadError> {
        let lump = self.lump(index)?;
        let source = self
            .sources
            .get(lump.source)
            .ok_or_else(|| WadError::InvalidLump {
                name: "<internal>".into(),
                index,
                detail: "missing source".into(),
            })?;
        let end = lump
            .position
            .checked_add(lump.size)
            .ok_or(WadError::OutOfRange(index))?;
        source
            .data
            .get(lump.position..end)
            .ok_or(WadError::OutOfRange(index))
    }

    pub fn read_lump_by_name(&self, name: &str) -> Result<&[u8], WadError> {
        let index = self.get_num_for_name(name)?;
        self.read_lump(index)
    }

    /// Load a map by marker lump name (`E1M1`, `MAP01`, ...).
    pub fn load_map(&self, name: &str) -> Result<map::MapData, WadError> {
        let label = self.get_num_for_name(name)?;
        map::load_map_from_label(self, label)
    }
}

fn parse_wad_header(name: &str, data: &[u8]) -> Result<WadHeader, WadError> {
    if data.len() < 12 {
        return Err(WadError::TooShort {
            name: name.to_string(),
            needed: 12,
            actual: data.len(),
        });
    }
    let mut identification = [0u8; 4];
    identification.copy_from_slice(&data[0..4]);
    if &identification != b"IWAD" && &identification != b"PWAD" {
        return Err(WadError::BadIdentification {
            name: name.to_string(),
            actual: identification,
        });
    }
    let num_lumps = read_i32_le(data, 4);
    let info_table_offset = read_i32_le(data, 8);
    if num_lumps < 0 || info_table_offset < 0 {
        return Err(WadError::BadDirectory {
            name: name.to_string(),
            detail: format!("negative header field ({num_lumps}, {info_table_offset})"),
        });
    }
    Ok(WadHeader {
        identification,
        num_lumps: num_lumps as usize,
        info_table_offset: info_table_offset as usize,
    })
}

/// `ExtractFileBase` from `w_wad.c`: uppercase file base up to first dot,
/// limited to 8 characters.
fn extract_file_base(filename: &str) -> Option<LumpName> {
    let mut raw = [0u8; 8];
    for (len, &b) in filename.as_bytes().iter().enumerate() {
        if b == b'.' {
            break;
        }
        if len == 8 {
            return None;
        }
        raw[len] = b.to_ascii_uppercase();
    }
    Some(LumpName::from_bytes(raw))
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

    fn build_wad(identification: &[u8; 4], lumps: &[(&str, &[u8])]) -> Vec<u8> {
        let header_size = 12usize;
        let mut data = Vec::new();
        data.extend_from_slice(identification);
        data.extend_from_slice(&(lumps.len() as i32).to_le_bytes());
        let info_offset = header_size;
        data.extend_from_slice(&(info_offset as i32).to_le_bytes());

        let mut positions = Vec::new();
        let mut payload = Vec::new();
        for (_, bytes) in lumps {
            positions.push(payload.len());
            payload.extend_from_slice(bytes);
        }
        let dir_start = header_size + payload.len();
        data.extend_from_slice(&payload);
        for (i, (name, bytes)) in lumps.iter().enumerate() {
            data.extend_from_slice(&((header_size + positions[i]) as i32).to_le_bytes());
            data.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
            let mut n = [0u8; 8];
            for (dst, &src) in n.iter_mut().zip(name.as_bytes()) {
                *dst = src;
            }
            data.extend_from_slice(&n);
        }
        // Fix info table offset to point after payload.
        data[8..12].copy_from_slice(&(dir_start as i32).to_le_bytes());
        data
    }

    #[test]
    fn parses_synthetic_wad_and_override_order() {
        let wad = build_wad(b"IWAD", &[("PLAYPAL", &[1, 2, 3]), ("E1M1", &[9])]);
        let mut dir = WadDirectory::new();
        dir.add_wad_bytes("base.wad", wad).unwrap();
        assert_eq!(dir.num_lumps(), 2);
        assert_eq!(dir.check_num_for_name("playpal"), Some(0));
        assert_eq!(dir.read_lump_by_name("PLAYPAL").unwrap(), &[1, 2, 3]);
        let header = dir.sources().next().unwrap().1.unwrap();
        assert!(header.is_iwad());

        let pwad = build_wad(b"PWAD", &[("playpal", &[4, 5])]);
        dir.add_wad_bytes("patch.wad", pwad).unwrap();
        assert_eq!(dir.num_lumps(), 3);
        assert_eq!(dir.check_num_for_name("PLAYPAL"), Some(2));
        assert_eq!(dir.read_lump_by_name("PLAYPAL").unwrap(), &[4, 5]);
        assert_eq!(dir.get_num_for_name("E1M1").unwrap(), 1);
        assert!(matches!(
            dir.get_num_for_name("NOPE"),
            Err(WadError::NotFound(_))
        ));
    }

    #[test]
    fn rejects_bad_identification_and_ranges() {
        let mut dir = WadDirectory::new();
        let err = dir
            .add_wad_bytes("bad.wad", b"NOPE00000000".to_vec())
            .unwrap_err();
        assert!(matches!(err, WadError::BadIdentification { .. }));

        let mut bad = build_wad(b"IWAD", &[("A", &[1])]);
        // Corrupt first directory entry filepos.
        let dir_off = read_i32_le(&bad, 8) as usize;
        bad[dir_off..dir_off + 4].copy_from_slice(&999_999i32.to_le_bytes());
        let err = dir.add_wad_bytes("oob.wad", bad).unwrap_err();
        assert!(matches!(err, WadError::InvalidLump { index: 0, .. }));
    }

    #[test]
    fn single_lump_names() {
        let name = extract_file_base("DEMO1.lmp").unwrap();
        assert_eq!(name.as_str(), "DEMO1");
        assert!(extract_file_base("123456789.wad").is_none());
    }

    #[test]
    fn lump_name_truncates_and_normalizes() {
        let name = LumpName::from_str_lossy("map01");
        assert_eq!(name.as_str(), "MAP01");
        let raw = *b"playpal\0";
        assert_eq!(LumpName::from_bytes(raw).as_str(), "PLAYPAL");
    }
}
