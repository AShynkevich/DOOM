// SPDX-License-Identifier: GPL-2.0-only

//! Doom map lump structures and little-endian parsing (`doomdata.h`,
//! `p_setup.c` loaders).

use crate::wad::{LumpName, WadDirectory, WadError};

/// Lump order relative to a map label (`ML_*` in `doomdata.h`).
pub const ML_LABEL: usize = 0;
pub const ML_THINGS: usize = 1;
pub const ML_LINEDEFS: usize = 2;
pub const ML_SIDEDEFS: usize = 3;
pub const ML_VERTEXES: usize = 4;
pub const ML_SEGS: usize = 5;
pub const ML_SSECTORS: usize = 6;
pub const ML_NODES: usize = 7;
pub const ML_SECTORS: usize = 8;
pub const ML_REJECT: usize = 9;
pub const ML_BLOCKMAP: usize = 10;

pub const NF_SUBSECTOR: u16 = 0x8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapVertex {
    pub x: i16,
    pub y: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSector {
    pub floor_height: i16,
    pub ceiling_height: i16,
    pub floor_pic: LumpName,
    pub ceiling_pic: LumpName,
    pub light_level: i16,
    pub special: i16,
    pub tag: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSideDef {
    pub texture_offset: i16,
    pub row_offset: i16,
    pub top_texture: LumpName,
    pub bottom_texture: LumpName,
    pub mid_texture: LumpName,
    pub sector: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapLineDef {
    pub v1: i16,
    pub v2: i16,
    pub flags: i16,
    pub special: i16,
    pub tag: i16,
    /// `-1` when one-sided.
    pub side_num: [i16; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapThing {
    pub x: i16,
    pub y: i16,
    pub angle: i16,
    pub thing_type: i16,
    pub options: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSeg {
    pub v1: i16,
    pub v2: i16,
    pub angle: i16,
    pub linedef: i16,
    pub side: i16,
    pub offset: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapSubSector {
    pub num_segs: i16,
    pub first_seg: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapNode {
    pub x: i16,
    pub y: i16,
    pub dx: i16,
    pub dy: i16,
    pub bbox: [[i16; 4]; 2],
    pub children: [u16; 2],
}

/// Raw reject matrix bytes (`P_LoadReject` uses it as a bit matrix later).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapReject {
    pub data: Vec<u8>,
}

/// Raw blockmap lump bytes; `P_LoadBlockMap` parses header/offsets later.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapBlockMap {
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapData {
    pub name: String,
    pub vertices: Vec<MapVertex>,
    pub sectors: Vec<MapSector>,
    pub side_defs: Vec<MapSideDef>,
    pub line_defs: Vec<MapLineDef>,
    pub things: Vec<MapThing>,
    pub segs: Vec<MapSeg>,
    pub sub_sectors: Vec<MapSubSector>,
    pub nodes: Vec<MapNode>,
    pub reject: MapReject,
    pub blockmap: MapBlockMap,
}

impl MapData {
    /// Basic structural sanity checks useful before starting the simulation.
    pub fn validate(&self) -> Result<(), String> {
        for (i, side) in self.side_defs.iter().enumerate() {
            if side.sector < 0 || (side.sector as usize) >= self.sectors.len() {
                return Err(format!(
                    "sidedef {i} references invalid sector {}",
                    side.sector
                ));
            }
        }
        for (i, line) in self.line_defs.iter().enumerate() {
            if line.v1 < 0
                || line.v2 < 0
                || (line.v1 as usize) >= self.vertices.len()
                || (line.v2 as usize) >= self.vertices.len()
            {
                return Err(format!("linedef {i} references invalid vertex"));
            }
            for &side_num in &line.side_num {
                if side_num < -1 || (side_num >= 0 && (side_num as usize) >= self.side_defs.len()) {
                    return Err(format!("linedef {i} references invalid sidedef {side_num}"));
                }
            }
        }
        for (i, seg) in self.segs.iter().enumerate() {
            if seg.v1 < 0
                || seg.v2 < 0
                || (seg.v1 as usize) >= self.vertices.len()
                || (seg.v2 as usize) >= self.vertices.len()
            {
                return Err(format!("seg {i} references invalid vertex"));
            }
            if seg.linedef < 0 || (seg.linedef as usize) >= self.line_defs.len() {
                return Err(format!("seg {i} references invalid linedef"));
            }
            if seg.side != 0 && seg.side != 1 {
                return Err(format!("seg {i} has invalid side {}", seg.side));
            }
        }
        for (i, ss) in self.sub_sectors.iter().enumerate() {
            if ss.num_segs < 0 || ss.first_seg < 0 {
                return Err(format!("subsector {i} has negative seg range"));
            }
            let start = ss.first_seg as usize;
            let end = start
                .checked_add(ss.num_segs as usize)
                .ok_or_else(|| format!("subsector {i} seg range overflow"))?;
            if end > self.segs.len() {
                return Err(format!("subsector {i} seg range exceeds seg count"));
            }
        }
        self.validate_bsp()
    }

    /// Validate the BSP node graph: checks child references, rejects cycles,
    /// shared nodes and unreachable nodes from the root (`nodes.len() - 1`).
    fn validate_bsp(&self) -> Result<(), String> {
        if self.nodes.is_empty() {
            return match self.sub_sectors.len() {
                1 => Ok(()),
                0 => Err("map has no BSP nodes or subsectors".into()),
                _ => Err("map has multiple subsectors but no BSP nodes".into()),
            };
        }
        if self.sub_sectors.is_empty() {
            return Err("map has BSP nodes but no subsectors".into());
        }
        let n = self.nodes.len();
        for (i, node) in self.nodes.iter().enumerate() {
            for &child in &node.children {
                if child & NF_SUBSECTOR != 0 {
                    if (child & !NF_SUBSECTOR) as usize >= self.sub_sectors.len() {
                        return Err(format!("node {i} references invalid subsector"));
                    }
                } else if child as usize >= n {
                    return Err(format!("node {i} references invalid node"));
                }
            }
        }
        let root = n - 1;
        // 0 = unvisited, 1 = on current DFS path, 2 = finished.
        let mut state = vec![0u8; n];
        let mut stack: Vec<(usize, usize)> = Vec::with_capacity(n.min(1024));
        state[root] = 1;
        stack.push((root, 0));
        let mut visited = 1usize;
        while let Some((idx, next_child)) = stack.last_mut() {
            if *next_child >= 2 {
                state[*idx] = 2;
                stack.pop();
                continue;
            }
            let slot = *next_child;
            *next_child += 1;
            let child = self.nodes[*idx].children[slot];
            if child & NF_SUBSECTOR != 0 {
                continue;
            }
            let next = child as usize;
            match state[next] {
                0 => {
                    state[next] = 1;
                    visited += 1;
                    stack.push((next, 0));
                }
                1 => {
                    return Err(format!("BSP node graph contains a cycle at node {next}"));
                }
                _ => {
                    return Err(format!(
                        "BSP node {next} is referenced more than once (not a tree)"
                    ));
                }
            }
        }
        if visited != n {
            return Err(format!(
                "BSP has {} unreachable node(s) from root {root}",
                n - visited
            ));
        }
        Ok(())
    }
}

/// Load a map whose label lump index is known. Subsequent lumps are assumed
/// to follow the standard `ML_*` ordering, as in `P_SetupLevel`.
pub fn load_map_from_label(wad: &WadDirectory, label_lump: usize) -> Result<MapData, WadError> {
    let name = wad.lump_name(label_lump)?.as_str().to_string();
    let lump = |offset: usize| -> Result<&[u8], WadError> {
        let index = label_lump
            .checked_add(offset)
            .ok_or(WadError::OutOfRange(label_lump))?;
        wad.read_lump(index)
    };

    let vertices = parse_vertices(lump(ML_VERTEXES)?);
    let sectors = parse_sectors(lump(ML_SECTORS)?);
    let side_defs = parse_sidedefs(lump(ML_SIDEDEFS)?);
    let line_defs = parse_linedefs(lump(ML_LINEDEFS)?);
    let things = parse_things(lump(ML_THINGS)?);
    let segs = parse_segs(lump(ML_SEGS)?);
    let sub_sectors = parse_subsectors(lump(ML_SSECTORS)?);
    let nodes = parse_nodes(lump(ML_NODES)?);
    let reject = MapReject {
        data: lump(ML_REJECT)?.to_vec(),
    };
    let blockmap = MapBlockMap {
        data: lump(ML_BLOCKMAP)?.to_vec(),
    };

    Ok(MapData {
        name,
        vertices,
        sectors,
        side_defs,
        line_defs,
        things,
        segs,
        sub_sectors,
        nodes,
        reject,
        blockmap,
    })
}

#[inline]
fn le_i16(chunk: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes([chunk[offset], chunk[offset + 1]])
}

#[inline]
fn le_u16(chunk: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([chunk[offset], chunk[offset + 1]])
}

#[inline]
fn le_name(chunk: &[u8], offset: usize) -> LumpName {
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&chunk[offset..offset + 8]);
    LumpName::from_bytes(raw)
}

fn parse_vertices(data: &[u8]) -> Vec<MapVertex> {
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|c| MapVertex {
            x: le_i16(c, 0),
            y: le_i16(c, 2),
        })
        .collect()
}

fn parse_sectors(data: &[u8]) -> Vec<MapSector> {
    data.as_chunks::<26>()
        .0
        .iter()
        .map(|c| MapSector {
            floor_height: le_i16(c, 0),
            ceiling_height: le_i16(c, 2),
            floor_pic: le_name(c, 4),
            ceiling_pic: le_name(c, 12),
            light_level: le_i16(c, 20),
            special: le_i16(c, 22),
            tag: le_i16(c, 24),
        })
        .collect()
}

fn parse_sidedefs(data: &[u8]) -> Vec<MapSideDef> {
    data.as_chunks::<30>()
        .0
        .iter()
        .map(|c| MapSideDef {
            texture_offset: le_i16(c, 0),
            row_offset: le_i16(c, 2),
            top_texture: le_name(c, 4),
            bottom_texture: le_name(c, 12),
            mid_texture: le_name(c, 20),
            sector: le_i16(c, 28),
        })
        .collect()
}

fn parse_linedefs(data: &[u8]) -> Vec<MapLineDef> {
    data.as_chunks::<14>()
        .0
        .iter()
        .map(|c| MapLineDef {
            v1: le_i16(c, 0),
            v2: le_i16(c, 2),
            flags: le_i16(c, 4),
            special: le_i16(c, 6),
            tag: le_i16(c, 8),
            side_num: [le_i16(c, 10), le_i16(c, 12)],
        })
        .collect()
}

fn parse_things(data: &[u8]) -> Vec<MapThing> {
    data.as_chunks::<10>()
        .0
        .iter()
        .map(|c| MapThing {
            x: le_i16(c, 0),
            y: le_i16(c, 2),
            angle: le_i16(c, 4),
            thing_type: le_i16(c, 6),
            options: le_i16(c, 8),
        })
        .collect()
}

fn parse_segs(data: &[u8]) -> Vec<MapSeg> {
    data.as_chunks::<12>()
        .0
        .iter()
        .map(|c| MapSeg {
            v1: le_i16(c, 0),
            v2: le_i16(c, 2),
            angle: le_i16(c, 4),
            linedef: le_i16(c, 6),
            side: le_i16(c, 8),
            offset: le_i16(c, 10),
        })
        .collect()
}

fn parse_subsectors(data: &[u8]) -> Vec<MapSubSector> {
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|c| MapSubSector {
            num_segs: le_i16(c, 0),
            first_seg: le_i16(c, 2),
        })
        .collect()
}

fn parse_nodes(data: &[u8]) -> Vec<MapNode> {
    data.as_chunks::<28>()
        .0
        .iter()
        .map(|c| {
            let mut bbox = [[0i16; 4]; 2];
            for (child, bbox_child) in bbox.iter_mut().enumerate() {
                for (j, value) in bbox_child.iter_mut().enumerate() {
                    *value = le_i16(c, 8 + child * 8 + j * 2);
                }
            }
            MapNode {
                x: le_i16(c, 0),
                y: le_i16(c, 2),
                dx: le_i16(c, 4),
                dy: le_i16(c, 6),
                bbox,
                children: [le_u16(c, 24), le_u16(c, 26)],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_map_records_little_endian() {
        let mut vertex_data = Vec::new();
        vertex_data.extend_from_slice(&100i16.to_le_bytes());
        vertex_data.extend_from_slice(&(-200i16).to_le_bytes());
        assert_eq!(
            parse_vertices(&vertex_data),
            vec![MapVertex { x: 100, y: -200 }]
        );

        let mut sector_data = Vec::new();
        sector_data.extend_from_slice(&0i16.to_le_bytes());
        sector_data.extend_from_slice(&128i16.to_le_bytes());
        sector_data.extend_from_slice(b"FLOOR1\0\0");
        sector_data.extend_from_slice(b"CEIL1\0\0\0");
        sector_data.extend_from_slice(&160i16.to_le_bytes());
        sector_data.extend_from_slice(&0i16.to_le_bytes());
        sector_data.extend_from_slice(&7i16.to_le_bytes());
        let sectors = parse_sectors(&sector_data);
        assert_eq!(sectors.len(), 1);
        assert_eq!(sectors[0].floor_pic.as_str(), "FLOOR1");
        assert_eq!(sectors[0].ceiling_pic.as_str(), "CEIL1");
        assert_eq!(sectors[0].tag, 7);

        // Node: check bbox and children offsets (24, 26).
        let mut node_data = vec![0u8; 28];
        node_data[0..2].copy_from_slice(&1i16.to_le_bytes());
        node_data[24..26].copy_from_slice(&0x8001u16.to_le_bytes());
        node_data[26..28].copy_from_slice(&0u16.to_le_bytes());
        let nodes = parse_nodes(&node_data);
        assert_eq!(nodes[0].children, [0x8001, 0]);
    }

    #[test]
    fn ignores_trailing_bytes_like_c() {
        // C divides lump length by record size and ignores remainder.
        let mut data = vec![0u8; 5];
        data[0..2].copy_from_slice(&3i16.to_le_bytes());
        data[2..4].copy_from_slice(&4i16.to_le_bytes());
        assert_eq!(parse_vertices(&data), vec![MapVertex { x: 3, y: 4 }]);
    }
}
