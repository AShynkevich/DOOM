// SPDX-License-Identifier: GPL-2.0-only

//! Runtime level geometry (`p_setup.c`, `r_defs.h`).

use std::fmt;

use doom_core::bbox::{BBox, BOXBOTTOM, BOXLEFT, BOXRIGHT, BOXTOP, add_to_box, clear_box};
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_div, fixed_mul};
use doom_core::map::{MapData, MapThing, NF_SUBSECTOR};
use doom_core::wad::{WadDirectory, WadError};

use crate::ids::{LineId, SectorId, SideId, SubSectorId, VertexId};
use crate::resources::{FlatId, ResourceError, Resources, TextureId};

pub const ML_BLOCKING: u16 = 1;
pub const ML_BLOCKMONSTERS: u16 = 2;
pub const ML_TWOSIDED: u16 = 4;
pub const ML_DONTPEGTOP: u16 = 8;
pub const ML_DONTPEGBOTTOM: u16 = 16;
pub const ML_SECRET: u16 = 32;
pub const ML_SOUNDBLOCK: u16 = 64;
pub const ML_DONTDRAW: u16 = 128;
pub const ML_MAPPED: u16 = 256;

pub const MTF_EASY: i16 = 1;
pub const MTF_NORMAL: i16 = 2;
pub const MTF_HARD: i16 = 4;
pub const MTF_AMBUSH: i16 = 8;

/// `MAPBLOCKUNITS` in map units and the corresponding fixed shift.
pub const MAPBLOCKUNITS: i32 = 128;
pub const MAPBLOCKSHIFT: u32 = FRACBITS + 7;
pub const MAPBLOCKSIZE: Fixed = MAPBLOCKUNITS * FRACUNIT;
pub const MAXRADIUS: Fixed = 32 * FRACUNIT;

#[derive(Debug)]
pub enum LevelError {
    Wad(WadError),
    Resource(ResourceError),
    Invalid(String),
}

impl fmt::Display for LevelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LevelError::Wad(err) => write!(f, "{err}"),
            LevelError::Resource(err) => write!(f, "{err}"),
            LevelError::Invalid(msg) => write!(f, "invalid level: {msg}"),
        }
    }
}

impl std::error::Error for LevelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LevelError::Wad(err) => Some(err),
            LevelError::Resource(err) => Some(err),
            LevelError::Invalid(_) => None,
        }
    }
}

impl From<WadError> for LevelError {
    fn from(value: WadError) -> Self {
        LevelError::Wad(value)
    }
}

impl From<ResourceError> for LevelError {
    fn from(value: ResourceError) -> Self {
        LevelError::Resource(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vertex {
    pub x: Fixed,
    pub y: Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundOrigin {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
}

#[derive(Debug, Clone)]
pub struct Sector {
    pub floor_height: Fixed,
    pub ceiling_height: Fixed,
    pub floor_pic: FlatId,
    pub ceiling_pic: FlatId,
    pub light_level: i16,
    pub special: i16,
    pub tag: i16,
    pub sound_traversed: i32,
    pub sound_target: Option<crate::ids::MobjId>,
    pub block_box: [i32; 4],
    pub sound_org: SoundOrigin,
    pub valid_count: i32,
    pub thing_list: Vec<crate::ids::MobjId>,
    pub special_data: Option<usize>,
    pub line_count: i32,
    pub lines: Vec<LineId>,
}

#[derive(Debug, Clone)]
pub struct Side {
    pub texture_offset: Fixed,
    pub row_offset: Fixed,
    pub top_texture: TextureId,
    pub bottom_texture: TextureId,
    pub mid_texture: TextureId,
    pub sector: SectorId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlopeType {
    Horizontal,
    Vertical,
    Positive,
    Negative,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub v1: VertexId,
    pub v2: VertexId,
    pub dx: Fixed,
    pub dy: Fixed,
    pub flags: u16,
    pub special: i16,
    pub tag: i16,
    pub side_num: [i16; 2],
    pub bbox: BBox,
    pub slope_type: SlopeType,
    pub front_sector: Option<SectorId>,
    pub back_sector: Option<SectorId>,
    pub valid_count: i32,
    pub special_data: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct SubSector {
    pub sector: SectorId,
    pub num_lines: i16,
    pub first_line: i16,
}

#[derive(Debug, Clone)]
pub struct Seg {
    pub v1: VertexId,
    pub v2: VertexId,
    pub offset: Fixed,
    pub angle: u32,
    pub side_def: SideId,
    pub line_def: LineId,
    pub front_sector: SectorId,
    pub back_sector: Option<SectorId>,
}

#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub x: Fixed,
    pub y: Fixed,
    pub dx: Fixed,
    pub dy: Fixed,
    pub bbox: [[Fixed; 4]; 2],
    pub children: [u16; 2],
}

#[derive(Debug, Clone)]
pub struct BlockMap {
    pub origin_x: Fixed,
    pub origin_y: Fixed,
    pub width: usize,
    pub height: usize,
    /// Raw `blockmaplump` shorts including header, offsets, and block lists.
    pub lump: Vec<i16>,
    /// Mobjs linked per block (`blocklinks`), newest first to match C.
    pub block_links: Vec<Vec<crate::ids::MobjId>>,
}

impl BlockMap {
    fn from_map(map: &MapData, num_lines: usize) -> Result<Self, LevelError> {
        let raw = &map.blockmap.data;
        if raw.len() < 8 {
            return Err(LevelError::Invalid(
                "blockmap lump is shorter than its header".into(),
            ));
        }
        let lump: Vec<i16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes(*chunk))
            .collect();
        let origin_x = Fixed::from(lump[0]) << FRACBITS;
        let origin_y = Fixed::from(lump[1]) << FRACBITS;
        let width = i32::from(lump[2]);
        let height = i32::from(lump[3]);
        if width <= 0 || height <= 0 {
            return Err(LevelError::Invalid(format!(
                "invalid blockmap dimensions {width}x{height}"
            )));
        }
        let width = width as usize;
        let height = height as usize;
        let block_count = width
            .checked_mul(height)
            .ok_or_else(|| LevelError::Invalid("blockmap dimensions overflow".into()))?;
        if lump.len() < 4 + block_count {
            return Err(LevelError::Invalid(
                "blockmap offset table is truncated".into(),
            ));
        }
        // Validate every block list like a bounds-checked P_BlockLinesIterator.
        for block in 0..block_count {
            let offset = lump[4 + block];
            if offset < 0 || offset as usize >= lump.len() {
                return Err(LevelError::Invalid(format!(
                    "blockmap block {block} has invalid offset {offset}"
                )));
            }
            let mut cursor = offset as usize;
            loop {
                let value = *lump.get(cursor).ok_or_else(|| {
                    LevelError::Invalid(format!("blockmap block {block} list is unterminated"))
                })?;
                if value == -1 {
                    break;
                }
                if value < 0 || value as usize >= num_lines {
                    return Err(LevelError::Invalid(format!(
                        "blockmap block {block} references invalid line {value}"
                    )));
                }
                cursor += 1;
            }
        }
        Ok(Self {
            origin_x,
            origin_y,
            width,
            height,
            lump,
            block_links: vec![Vec::new(); block_count],
        })
    }

    /// Block index containing the point, or `None` when off-map.
    pub fn block_index_for_xy(&self, x: Fixed, y: Fixed) -> Option<usize> {
        let block_x = x.wrapping_sub(self.origin_x) >> MAPBLOCKSHIFT;
        let block_y = y.wrapping_sub(self.origin_y) >> MAPBLOCKSHIFT;
        if block_x < 0
            || block_y < 0
            || block_x as usize >= self.width
            || block_y as usize >= self.height
        {
            return None;
        }
        Some(block_y as usize * self.width + block_x as usize)
    }

    /// Line indices stored in block `(x, y)` (without the `-1` sentinel).
    pub fn block_lines(&self, block_x: i32, block_y: i32) -> Option<&[i16]> {
        if block_x < 0
            || block_y < 0
            || block_x as usize >= self.width
            || block_y as usize >= self.height
        {
            return None;
        }
        let index = block_y as usize * self.width + block_x as usize;
        let offset = self.lump[4 + index];
        if offset < 0 {
            return None;
        }
        let start = offset as usize;
        let rest = self.lump.get(start..)?;
        let end = rest.iter().position(|&value| value == -1)?;
        Some(&rest[..end])
    }
}

#[derive(Debug, Clone)]
pub struct Level {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub sectors: Vec<Sector>,
    pub sides: Vec<Side>,
    pub lines: Vec<Line>,
    pub subsectors: Vec<SubSector>,
    pub segs: Vec<Seg>,
    pub nodes: Vec<Node>,
    pub blockmap: BlockMap,
    pub reject: Vec<u8>,
    pub map_things: Vec<MapThing>,
}

impl Level {
    /// Port of `P_SetupLevel`'s geometry loaders and `P_GroupLines`
    /// (without spawning map things/specials).
    pub fn load(
        wad: &WadDirectory,
        resources: &Resources,
        map_name: &str,
    ) -> Result<Self, LevelError> {
        let map = wad.load_map(map_name)?;
        map.validate().map_err(LevelError::Invalid)?;

        let vertices: Vec<Vertex> = map
            .vertices
            .iter()
            .map(|v| Vertex {
                x: Fixed::from(v.x) << FRACBITS,
                y: Fixed::from(v.y) << FRACBITS,
            })
            .collect();

        let sectors: Vec<Sector> = map
            .sectors
            .iter()
            .map(|sector| {
                Ok(Sector {
                    floor_height: Fixed::from(sector.floor_height) << FRACBITS,
                    ceiling_height: Fixed::from(sector.ceiling_height) << FRACBITS,
                    floor_pic: resources.flat_num_for_name(sector.floor_pic.as_str())?,
                    ceiling_pic: resources.flat_num_for_name(sector.ceiling_pic.as_str())?,
                    light_level: sector.light_level,
                    special: sector.special,
                    tag: sector.tag,
                    sound_traversed: 0,
                    sound_target: None,
                    block_box: [0; 4],
                    sound_org: SoundOrigin { x: 0, y: 0, z: 0 },
                    valid_count: 0,
                    thing_list: Vec::new(),
                    special_data: None,
                    line_count: 0,
                    lines: Vec::new(),
                })
            })
            .collect::<Result<_, ResourceError>>()?;

        let sides: Vec<Side> = map
            .side_defs
            .iter()
            .enumerate()
            .map(|(i, side)| {
                let sector = usize::try_from(side.sector)
                    .map_err(|_| LevelError::Invalid(format!("sidedef {i} has negative sector")))?;
                if sector >= sectors.len() {
                    return Err(LevelError::Invalid(format!(
                        "sidedef {i} references invalid sector {sector}"
                    )));
                }
                Ok(Side {
                    texture_offset: Fixed::from(side.texture_offset) << FRACBITS,
                    row_offset: Fixed::from(side.row_offset) << FRACBITS,
                    top_texture: resources.texture_num_for_name(side.top_texture.as_str())?,
                    bottom_texture: resources.texture_num_for_name(side.bottom_texture.as_str())?,
                    mid_texture: resources.texture_num_for_name(side.mid_texture.as_str())?,
                    sector: SectorId(sector),
                })
            })
            .collect::<Result<_, LevelError>>()?;

        let lines: Vec<Line> = map
            .line_defs
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let v1 = usize::try_from(line.v1)
                    .ok()
                    .filter(|&v| v < vertices.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("linedef {i} has invalid v1 {}", line.v1))
                    })?;
                let v2 = usize::try_from(line.v2)
                    .ok()
                    .filter(|&v| v < vertices.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("linedef {i} has invalid v2 {}", line.v2))
                    })?;
                let v1_pos = vertices[v1];
                let v2_pos = vertices[v2];
                let dx = v2_pos.x.wrapping_sub(v1_pos.x);
                let dy = v2_pos.y.wrapping_sub(v1_pos.y);
                let slope_type = if dx == 0 {
                    SlopeType::Vertical
                } else if dy == 0 {
                    SlopeType::Horizontal
                } else if fixed_div(dy, dx) > 0 {
                    SlopeType::Positive
                } else {
                    SlopeType::Negative
                };
                let bbox = [
                    if v1_pos.y < v2_pos.y {
                        v2_pos.y
                    } else {
                        v1_pos.y
                    },
                    if v1_pos.y < v2_pos.y {
                        v1_pos.y
                    } else {
                        v2_pos.y
                    },
                    if v1_pos.x < v2_pos.x {
                        v1_pos.x
                    } else {
                        v2_pos.x
                    },
                    if v1_pos.x < v2_pos.x {
                        v2_pos.x
                    } else {
                        v1_pos.x
                    },
                ];
                let side_index =
                    |side_num: i16, which: &str| -> Result<Option<usize>, LevelError> {
                        if side_num == -1 {
                            return Ok(None);
                        }
                        let idx = usize::try_from(side_num).map_err(|_| {
                            LevelError::Invalid(format!(
                                "linedef {i} has negative {which} side {side_num}"
                            ))
                        })?;
                        if idx >= sides.len() {
                            return Err(LevelError::Invalid(format!(
                                "linedef {i} has invalid {which} side {idx}"
                            )));
                        }
                        Ok(Some(idx))
                    };
                let front = side_index(line.side_num[0], "front")?.map(|s| sides[s].sector);
                let back = side_index(line.side_num[1], "back")?.map(|s| sides[s].sector);
                Ok(Line {
                    v1: VertexId(v1),
                    v2: VertexId(v2),
                    dx,
                    dy,
                    flags: line.flags as u16,
                    special: line.special,
                    tag: line.tag,
                    side_num: line.side_num,
                    bbox,
                    slope_type,
                    front_sector: front,
                    back_sector: back,
                    valid_count: 0,
                    special_data: None,
                })
            })
            .collect::<Result<_, LevelError>>()?;

        let segs: Vec<Seg> = map
            .segs
            .iter()
            .enumerate()
            .map(|(i, seg)| {
                let v1 = usize::try_from(seg.v1)
                    .ok()
                    .filter(|&v| v < vertices.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("seg {i} has invalid v1 {}", seg.v1))
                    })?;
                let v2 = usize::try_from(seg.v2)
                    .ok()
                    .filter(|&v| v < vertices.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("seg {i} has invalid v2 {}", seg.v2))
                    })?;
                let linedef = usize::try_from(seg.linedef)
                    .ok()
                    .filter(|&l| l < lines.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("seg {i} has invalid linedef {}", seg.linedef))
                    })?;
                let side_num = seg.side;
                if side_num != 0 && side_num != 1 {
                    return Err(LevelError::Invalid(format!(
                        "seg {i} has invalid side {side_num}"
                    )));
                }
                let side_idx = usize::try_from(lines[linedef].side_num[side_num as usize])
                    .ok()
                    .filter(|&s| s < sides.len())
                    .ok_or_else(|| {
                        LevelError::Invalid(format!("seg {i} references invalid linedef side"))
                    })?;
                let front_sector = sides[side_idx].sector;
                let back_sector = if lines[linedef].flags & ML_TWOSIDED != 0 {
                    let back_side_num = lines[linedef].side_num[(side_num as usize) ^ 1];
                    let back_side_idx = usize::try_from(back_side_num)
                        .ok()
                        .filter(|&s| s < sides.len())
                        .ok_or_else(|| {
                            LevelError::Invalid(format!(
                                "seg {i} back side is invalid ({back_side_num})"
                            ))
                        })?;
                    Some(sides[back_side_idx].sector)
                } else {
                    None
                };
                Ok(Seg {
                    v1: VertexId(v1),
                    v2: VertexId(v2),
                    offset: Fixed::from(seg.offset) << FRACBITS,
                    angle: (u32::from(seg.angle as u16)) << 16,
                    side_def: SideId(side_idx),
                    line_def: LineId(linedef),
                    front_sector,
                    back_sector,
                })
            })
            .collect::<Result<_, LevelError>>()?;

        let subsectors: Vec<SubSector> = map
            .sub_sectors
            .iter()
            .enumerate()
            .map(|(i, ss)| {
                let first_line = usize::try_from(ss.first_seg).map_err(|_| {
                    LevelError::Invalid(format!("subsector {i} has negative first seg"))
                })?;
                let num_lines = i32::from(ss.num_segs);
                if num_lines < 0 || first_line >= segs.len() {
                    return Err(LevelError::Invalid(format!(
                        "subsector {i} has invalid seg range ({}, {})",
                        ss.first_seg, ss.num_segs
                    )));
                }
                if first_line + num_lines as usize > segs.len() {
                    return Err(LevelError::Invalid(format!(
                        "subsector {i} seg range exceeds segs"
                    )));
                }
                Ok(SubSector {
                    sector: segs[first_line].front_sector,
                    num_lines: ss.num_segs,
                    first_line: ss.first_seg,
                })
            })
            .collect::<Result<_, LevelError>>()?;

        let nodes: Vec<Node> = map
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| {
                let mut bbox = [[0; 4]; 2];
                for (child, child_box) in bbox.iter_mut().enumerate() {
                    for (j, value) in child_box.iter_mut().enumerate() {
                        *value = Fixed::from(node.bbox[child][j]) << FRACBITS;
                    }
                }
                for &child in &node.children {
                    if child & NF_SUBSECTOR != 0 {
                        let sub = usize::from(child & !NF_SUBSECTOR);
                        if sub >= subsectors.len() {
                            return Err(LevelError::Invalid(format!(
                                "node {i} references invalid subsector {sub}"
                            )));
                        }
                    } else if usize::from(child) >= map.nodes.len() {
                        return Err(LevelError::Invalid(format!(
                            "node {i} references invalid node {child}"
                        )));
                    }
                }
                Ok(Node {
                    x: Fixed::from(node.x) << FRACBITS,
                    y: Fixed::from(node.y) << FRACBITS,
                    dx: Fixed::from(node.dx) << FRACBITS,
                    dy: Fixed::from(node.dy) << FRACBITS,
                    bbox,
                    children: node.children,
                })
            })
            .collect::<Result<_, LevelError>>()?;

        let blockmap = BlockMap::from_map(&map, lines.len())?;
        let mut level = Self {
            name: map.name.clone(),
            vertices,
            sectors,
            sides,
            lines,
            subsectors,
            segs,
            nodes,
            blockmap,
            reject: map.reject.data,
            map_things: map.things,
        };
        level.group_lines()?;
        Ok(level)
    }

    fn group_lines(&mut self) -> Result<(), LevelError> {
        for sector in &mut self.sectors {
            sector.line_count = 0;
            sector.lines.clear();
        }
        for line in &self.lines {
            let front = line.front_sector.ok_or_else(|| {
                LevelError::Invalid("linedef without front sector in P_GroupLines".into())
            })?;
            self.sectors[front.index()].line_count += 1;
            if let Some(back) = line.back_sector
                && back != front
            {
                self.sectors[back.index()].line_count += 1;
            }
        }

        let width = self.blockmap.width as i32;
        let height = self.blockmap.height as i32;
        let origin_x = self.blockmap.origin_x;
        let origin_y = self.blockmap.origin_y;

        for sector_idx in 0..self.sectors.len() {
            let mut bbox: BBox = [0; 4];
            clear_box(&mut bbox);
            let mut sector_lines = Vec::new();
            for (line_idx, line) in self.lines.iter().enumerate() {
                if line.front_sector == Some(SectorId(sector_idx))
                    || line.back_sector == Some(SectorId(sector_idx))
                {
                    sector_lines.push(LineId(line_idx));
                    let v1 = self.vertices[line.v1.index()];
                    let v2 = self.vertices[line.v2.index()];
                    add_to_box(&mut bbox, v1.x, v1.y);
                    add_to_box(&mut bbox, v2.x, v2.y);
                }
            }
            let sector = &mut self.sectors[sector_idx];
            if sector_lines.len() as i32 != sector.line_count {
                return Err(LevelError::Invalid(
                    "P_GroupLines: miscounted sector lines".into(),
                ));
            }
            sector.lines = sector_lines;
            sector.sound_org = SoundOrigin {
                x: bbox[BOXRIGHT].wrapping_add(bbox[BOXLEFT]) / 2,
                y: bbox[BOXTOP].wrapping_add(bbox[BOXBOTTOM]) / 2,
                z: 0,
            };
            let block_top =
                (bbox[BOXTOP].wrapping_sub(origin_y).wrapping_add(MAXRADIUS)) >> MAPBLOCKSHIFT;
            let block = if block_top >= height {
                height - 1
            } else {
                block_top
            };
            sector.block_box[BOXTOP] = block;

            let block_bottom = (bbox[BOXBOTTOM]
                .wrapping_sub(origin_y)
                .wrapping_sub(MAXRADIUS))
                >> MAPBLOCKSHIFT;
            let block = if block_bottom < 0 { 0 } else { block_bottom };
            sector.block_box[BOXBOTTOM] = block;

            let block_right = (bbox[BOXRIGHT]
                .wrapping_sub(origin_x)
                .wrapping_add(MAXRADIUS))
                >> MAPBLOCKSHIFT;
            let block = if block_right >= width {
                width - 1
            } else {
                block_right
            };
            sector.block_box[BOXRIGHT] = block;

            let block_left =
                (bbox[BOXLEFT].wrapping_sub(origin_x).wrapping_sub(MAXRADIUS)) >> MAPBLOCKSHIFT;
            let block = if block_left < 0 { 0 } else { block_left };
            sector.block_box[BOXLEFT] = block;
        }
        Ok(())
    }

    /// `R_PointInSubsector`: BSP descent to the leaf containing `(x, y)`.
    ///
    /// Iterative and guarded so a malformed/cyclic node graph (for example
    /// one constructed without `Level::load`) cannot hang or index out of
    /// bounds.
    pub fn point_in_subsector(&self, x: Fixed, y: Fixed) -> SubSectorId {
        if self.nodes.is_empty() || self.subsectors.is_empty() {
            return SubSectorId(0);
        }
        let mut node_num = self.nodes.len() - 1;
        let max_steps = self.nodes.len();
        let mut steps = 0usize;
        while node_num & usize::from(NF_SUBSECTOR) == 0 {
            if node_num >= self.nodes.len() || steps >= max_steps {
                return SubSectorId(0);
            }
            let node = &self.nodes[node_num];
            let side = point_on_side(node, x, y);
            node_num = usize::from(node.children[side]);
            steps += 1;
        }
        let sub = node_num & usize::from(!NF_SUBSECTOR);
        if sub < self.subsectors.len() {
            SubSectorId(sub)
        } else {
            SubSectorId(0)
        }
    }

    pub fn sector_for_point(&self, x: Fixed, y: Fixed) -> SectorId {
        let ss = self.point_in_subsector(x, y);
        self.subsectors[ss.index()].sector
    }

    pub fn line_v1(&self, line: LineId) -> Vertex {
        self.vertices[self.lines[line.index()].v1.index()]
    }

    pub fn line_v2(&self, line: LineId) -> Vertex {
        self.vertices[self.lines[line.index()].v2.index()]
    }
}

/// `R_PointOnSide` from `r_main.c`.
pub fn point_on_side(node: &Node, x: Fixed, y: Fixed) -> usize {
    if node.dx == 0 {
        return usize::from(if x <= node.x {
            node.dy > 0
        } else {
            node.dy < 0
        });
    }
    if node.dy == 0 {
        return usize::from(if y <= node.y {
            node.dx < 0
        } else {
            node.dx > 0
        });
    }
    let dx = x.wrapping_sub(node.x);
    let dy = y.wrapping_sub(node.y);
    let sign = (node.dy ^ node.dx ^ dx ^ dy) as u32;
    if sign & 0x8000_0000 != 0 {
        let left_negative = (node.dy ^ dx) as u32;
        return usize::from(left_negative & 0x8000_0000 != 0);
    }
    let left = fixed_mul(node.dy >> FRACBITS, dx);
    let right = fixed_mul(dy, node.dx >> FRACBITS);
    usize::from(!(right < left))
}

/// `P_PointOnLineSide` from `p_maputl.c` (0 = front, 1 = back).
pub fn point_on_line_side(level: &Level, x: Fixed, y: Fixed, line: LineId) -> usize {
    let line = &level.lines[line.index()];
    let v1 = level.vertices[line.v1.index()];
    if line.dx == 0 {
        return usize::from(if x <= v1.x { line.dy > 0 } else { line.dy < 0 });
    }
    if line.dy == 0 {
        return usize::from(if y <= v1.y { line.dx < 0 } else { line.dx > 0 });
    }
    let dx = x.wrapping_sub(v1.x);
    let dy = y.wrapping_sub(v1.y);
    let left = fixed_mul(line.dy >> FRACBITS, dx);
    let right = fixed_mul(dy, line.dx >> FRACBITS);
    usize::from(!(right < left))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(dx: Fixed, dy: Fixed) -> Node {
        Node {
            x: 0,
            y: 0,
            dx,
            dy,
            bbox: [[0; 4]; 2],
            children: [0, 0],
        }
    }

    #[test]
    fn bsp_side_matches_c_axis_cases() {
        let vertical = node(0, FRACUNIT);
        assert_eq!(point_on_side(&vertical, -1, 0), 1);
        assert_eq!(point_on_side(&vertical, 1, 0), 0);

        let horizontal = node(FRACUNIT, 0);
        assert_eq!(point_on_side(&horizontal, 0, -1), 0);
        assert_eq!(point_on_side(&horizontal, 0, 1), 1);
    }

    #[test]
    fn bsp_side_diagonal_and_sign_shortcut() {
        let diagonal = node(FRACUNIT, FRACUNIT);
        assert_eq!(point_on_side(&diagonal, FRACUNIT, 0), 0);
        assert_eq!(point_on_side(&diagonal, 0, FRACUNIT), 1);
    }
}
