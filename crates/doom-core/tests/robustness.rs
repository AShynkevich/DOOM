// SPDX-License-Identifier: GPL-2.0-only

//! Deterministic robustness/fuzz tests for doom-core WAD and map parsing.
//! No external crates: every generator is a fixed-seed LCG/xorshift.

use doom_core::map::{
    MapBlockMap, MapData, MapLineDef, MapNode, MapReject, MapSector, MapSeg, MapSideDef,
    MapSubSector, MapVertex, NF_SUBSECTOR,
};
use doom_core::wad::{LumpName, WadDirectory};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next_u32(&mut self) -> u32 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            self.next_u32() as usize % n
        }
    }
}

fn build_wad_bytes(identification: &[u8; 4], lumps: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(identification);
    data.extend_from_slice(&(lumps.len() as i32).to_le_bytes());
    data.extend_from_slice(&0i32.to_le_bytes());
    let mut dir = Vec::new();
    for (name, payload) in lumps {
        let pos = data.len() as i32;
        data.extend_from_slice(payload);
        dir.extend_from_slice(&pos.to_le_bytes());
        dir.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        let mut raw = [0u8; 8];
        for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
            *dst = src.to_ascii_uppercase();
        }
        dir.extend_from_slice(&raw);
    }
    let dir_offset = data.len() as i32;
    data.extend_from_slice(&dir);
    data[8..12].copy_from_slice(&dir_offset.to_le_bytes());
    data
}

fn base_wad() -> Vec<u8> {
    build_wad_bytes(
        b"IWAD",
        &[
            ("PLAYPAL", vec![1, 2, 3]),
            ("COLORMAP", vec![4; 256]),
            ("E1M1", vec![9]),
            ("WIPE", vec![7, 8, 9, 10]),
        ],
    )
}

#[test]
fn wad_truncations_and_header_edges_never_panic() {
    let wad = base_wad();
    for len in 0..=wad.len() {
        let mut dir = WadDirectory::new();
        let res = dir.add_wad_bytes("trunc.wad", wad[..len].to_vec());
        // Every truncation must simply return Ok/Err; if Ok, reads must also
        // be bounds-checked.
        if res.is_ok() {
            for i in 0..dir.num_lumps() {
                let _ = dir.lump(i);
                let _ = dir.lump_name(i);
                let _ = dir.lump_length(i);
                let _ = dir.read_lump(i);
            }
        }
    }

    let mut headers: Vec<Vec<u8>> = vec![
        vec![],
        vec![b'I'],
        b"IWAD".to_vec(),
        b"IWAD\0\0\0\0".to_vec(),
        // negative counts / offsets
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&(-1i32).to_le_bytes());
            h.extend_from_slice(&12i32.to_le_bytes());
            h
        },
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&1i32.to_le_bytes());
            h.extend_from_slice(&(-1i32).to_le_bytes());
            h
        },
        // huge counts / huge offsets
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&i32::MAX.to_le_bytes());
            h.extend_from_slice(&0i32.to_le_bytes());
            h
        },
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&1i32.to_le_bytes());
            h.extend_from_slice(&i32::MAX.to_le_bytes());
            h
        },
        // zero lumps with offset past EOF / zero offset
        {
            let mut h = b"PWAD".to_vec();
            h.extend_from_slice(&0i32.to_le_bytes());
            h.extend_from_slice(&0i32.to_le_bytes());
            h
        },
        {
            let mut h = b"PWAD".to_vec();
            h.extend_from_slice(&0i32.to_le_bytes());
            h.extend_from_slice(&999i32.to_le_bytes());
            h
        },
        // directory entry with negative/overflowing position or size
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&1i32.to_le_bytes());
            h.extend_from_slice(&12i32.to_le_bytes());
            h.extend_from_slice(&(-5i32).to_le_bytes());
            h.extend_from_slice(&1i32.to_le_bytes());
            h.extend_from_slice(b"LUMP\0\0\0\0");
            h
        },
        {
            let mut h = b"IWAD".to_vec();
            h.extend_from_slice(&1i32.to_le_bytes());
            h.extend_from_slice(&12i32.to_le_bytes());
            h.extend_from_slice(&0i32.to_le_bytes());
            h.extend_from_slice(&i32::MAX.to_le_bytes());
            h.extend_from_slice(b"LUMP\0\0\0\0");
            h
        },
    ];
    headers.push(b"NOPE00000000".to_vec());
    for h in headers {
        let mut dir = WadDirectory::new();
        let _ = dir.add_wad_bytes("edge.wad", h);
    }

    let mut dir = WadDirectory::new();
    dir.add_wad_bytes("base.wad", wad).unwrap();
    assert!(dir.read_lump(999).is_err());
    assert!(dir.read_lump(usize::MAX).is_err());
    assert!(dir.lump(999).is_err());
    assert!(dir.lump_name(999).is_err());
    assert!(dir.read_lump_by_name("NOPE").is_err());
    assert!(dir.load_map("E1M1").is_err());
}

#[test]
fn wad_mutation_fuzz_256_cases_only_ok_or_err() {
    let base = base_wad();
    let mut rng = Rng::new(0x51ee_d00d_1234_5678);
    for case in 0..256 {
        let mut bytes = base.clone();
        let mutations = 1 + rng.below(8);
        let mode = case % 4;
        for _ in 0..mutations {
            match mode {
                0 => {
                    let idx = rng.below(bytes.len());
                    bytes[idx] ^= (rng.next_u32() & 0xff) as u8;
                }
                1 => {
                    if bytes.len() >= 12 {
                        let idx = 4 + rng.below(8);
                        bytes[idx] = rng.next_u32() as u8;
                    }
                }
                2 => {
                    // Truncate at a random point.
                    let len = rng.below(bytes.len() + 1);
                    bytes.truncate(len);
                }
                _ => {
                    // Append random garbage (may change EOF but directory
                    // offsets still point inside or out of range).
                    let extra = rng.below(16);
                    for _ in 0..extra {
                        bytes.push(rng.next_u32() as u8);
                    }
                }
            }
        }
        let mut dir = WadDirectory::new();
        if dir.add_wad_bytes("fuzz.wad", bytes).is_ok() {
            for i in 0..dir.num_lumps() {
                if let Ok(lump) = dir.lump(i) {
                    let _ = LumpName::from_bytes(*lump.name.as_bytes());
                }
                let _ = dir.lump_name(i);
                let _ = dir.lump_length(i);
                let _ = dir.read_lump(i);
            }
            let _ = dir.check_num_for_name("PLAYPAL");
            let _ = dir.check_num_for_name("E1M1");
            let _ = dir.read_lump_by_name("COLORMAP");
            let _ = dir.load_map("E1M1");
        }
    }
}

fn valid_map() -> MapData {
    MapData {
        name: "E1M1".into(),
        vertices: vec![MapVertex { x: 0, y: 0 }, MapVertex { x: 64, y: 0 }],
        sectors: vec![MapSector {
            floor_height: 0,
            ceiling_height: 128,
            floor_pic: LumpName::from_str_lossy("FLAT1"),
            ceiling_pic: LumpName::from_str_lossy("F_SKY1"),
            light_level: 160,
            special: 0,
            tag: 0,
        }],
        side_defs: vec![MapSideDef {
            texture_offset: 0,
            row_offset: 0,
            top_texture: LumpName::from_str_lossy("-"),
            bottom_texture: LumpName::from_str_lossy("-"),
            mid_texture: LumpName::from_str_lossy("-"),
            sector: 0,
        }],
        line_defs: vec![MapLineDef {
            v1: 0,
            v2: 1,
            flags: 1,
            special: 0,
            tag: 0,
            side_num: [0, -1],
        }],
        things: Vec::new(),
        segs: vec![MapSeg {
            v1: 0,
            v2: 1,
            angle: 0,
            linedef: 0,
            side: 0,
            offset: 0,
        }],
        sub_sectors: vec![MapSubSector {
            num_segs: 1,
            first_seg: 0,
        }],
        nodes: vec![MapNode {
            x: 0,
            y: 0,
            dx: 0,
            dy: 1,
            bbox: [[0; 4]; 2],
            children: [NF_SUBSECTOR, NF_SUBSECTOR],
        }],
        reject: MapReject::default(),
        blockmap: MapBlockMap::default(),
    }
}

#[test]
fn map_validate_accepts_valid_and_rejects_bad_refs() {
    let valid = valid_map();
    valid.validate().expect("valid minimal map");

    let mut bad_line = valid.clone();
    bad_line.line_defs[0].v1 = 99;
    assert!(bad_line.validate().is_err());
    let mut neg_line = valid.clone();
    neg_line.line_defs[0].v2 = -1;
    assert!(neg_line.validate().is_err());
    let mut bad_side_ref = valid.clone();
    bad_side_ref.line_defs[0].side_num[0] = 5;
    assert!(bad_side_ref.validate().is_err());
    let mut bad_side_sector = valid.clone();
    bad_side_sector.side_defs[0].sector = 3;
    assert!(bad_side_sector.validate().is_err());
    let mut bad_seg = valid.clone();
    bad_seg.segs[0].linedef = 10;
    assert!(bad_seg.validate().is_err());
    let mut bad_seg_side = valid.clone();
    bad_seg_side.segs[0].side = 2;
    assert!(bad_seg_side.validate().is_err());
    let mut bad_sub = valid.clone();
    bad_sub.sub_sectors[0].num_segs = 2;
    assert!(bad_sub.validate().is_err());
    let mut neg_sub = valid.clone();
    neg_sub.sub_sectors[0].first_seg = -1;
    assert!(neg_sub.validate().is_err());
    let mut bad_node_child = valid.clone();
    bad_node_child.nodes[0].children[0] = 0x8000 | 5;
    assert!(bad_node_child.validate().is_err());
    let mut bad_node_idx = valid.clone();
    bad_node_idx.nodes[0].children[0] = 7;
    assert!(bad_node_idx.validate().is_err());
}

#[test]
fn map_validate_rejects_cycles_shared_nodes_and_unreachable_root() {
    let base = valid_map();

    // Self cycle at root.
    let mut self_cycle = base.clone();
    self_cycle.nodes = vec![MapNode {
        children: [0, NF_SUBSECTOR],
        ..base.nodes[0]
    }];
    let err = self_cycle.validate().unwrap_err();
    assert!(
        err.to_lowercase().contains("cycle"),
        "unexpected error {err}"
    );

    // Two-node cycle root(1) -> 0 -> 1.
    let mut cycle = base.clone();
    cycle.nodes = vec![
        MapNode {
            children: [1, NF_SUBSECTOR],
            ..base.nodes[0]
        },
        MapNode {
            children: [0, NF_SUBSECTOR],
            ..base.nodes[0]
        },
    ];
    let err = cycle.validate().unwrap_err();
    assert!(
        err.to_lowercase().contains("cycle"),
        "unexpected error {err}"
    );

    // Shared child (DAG, not a tree).
    let mut dag = base.clone();
    dag.nodes = vec![
        MapNode {
            children: [NF_SUBSECTOR, NF_SUBSECTOR],
            ..base.nodes[0]
        },
        MapNode {
            children: [0, 0],
            ..base.nodes[0]
        },
    ];
    let err = dag.validate().unwrap_err();
    assert!(err.contains("more than once"), "unexpected error {err}");

    // Unreachable node.
    let mut unreachable = base.clone();
    unreachable.nodes = vec![
        MapNode {
            children: [NF_SUBSECTOR, NF_SUBSECTOR],
            ..base.nodes[0]
        },
        MapNode {
            children: [NF_SUBSECTOR, NF_SUBSECTOR],
            ..base.nodes[0]
        },
    ];
    let err = unreachable.validate().unwrap_err();
    assert!(err.contains("unreachable"), "unexpected error {err}");

    // Empty node list requires exactly one subsector (implicit leaf root).
    let mut no_nodes = base.clone();
    no_nodes.nodes.clear();
    assert!(no_nodes.validate().is_ok());
    let mut no_nodes_many = base;
    no_nodes_many.nodes.clear();
    no_nodes_many.sub_sectors.push(MapSubSector {
        num_segs: 1,
        first_seg: 0,
    });
    assert!(no_nodes_many.validate().is_err());
}

fn minimal_map_lumps(name: &str, map: &MapData) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    out.push((name.to_string(), Vec::new()));
    let mut things = Vec::new();
    for t in &map.things {
        things.extend_from_slice(&t.x.to_le_bytes());
        things.extend_from_slice(&t.y.to_le_bytes());
        things.extend_from_slice(&t.angle.to_le_bytes());
        things.extend_from_slice(&t.thing_type.to_le_bytes());
        things.extend_from_slice(&t.options.to_le_bytes());
    }
    out.push(("THINGS".into(), things));
    let mut lines = Vec::new();
    for l in &map.line_defs {
        lines.extend_from_slice(&l.v1.to_le_bytes());
        lines.extend_from_slice(&l.v2.to_le_bytes());
        lines.extend_from_slice(&l.flags.to_le_bytes());
        lines.extend_from_slice(&l.special.to_le_bytes());
        lines.extend_from_slice(&l.tag.to_le_bytes());
        lines.extend_from_slice(&l.side_num[0].to_le_bytes());
        lines.extend_from_slice(&l.side_num[1].to_le_bytes());
    }
    out.push(("LINEDEFS".into(), lines));
    let mut sides = Vec::new();
    for s in &map.side_defs {
        sides.extend_from_slice(&s.texture_offset.to_le_bytes());
        sides.extend_from_slice(&s.row_offset.to_le_bytes());
        sides.extend_from_slice(s.top_texture.as_bytes());
        sides.extend_from_slice(s.bottom_texture.as_bytes());
        sides.extend_from_slice(s.mid_texture.as_bytes());
        sides.extend_from_slice(&s.sector.to_le_bytes());
    }
    out.push(("SIDEDEFS".into(), sides));
    let mut verts = Vec::new();
    for v in &map.vertices {
        verts.extend_from_slice(&v.x.to_le_bytes());
        verts.extend_from_slice(&v.y.to_le_bytes());
    }
    out.push(("VERTEXES".into(), verts));
    let mut segs = Vec::new();
    for s in &map.segs {
        segs.extend_from_slice(&s.v1.to_le_bytes());
        segs.extend_from_slice(&s.v2.to_le_bytes());
        segs.extend_from_slice(&s.angle.to_le_bytes());
        segs.extend_from_slice(&s.linedef.to_le_bytes());
        segs.extend_from_slice(&s.side.to_le_bytes());
        segs.extend_from_slice(&s.offset.to_le_bytes());
    }
    out.push(("SEGS".into(), segs));
    let mut ssectors = Vec::new();
    for ss in &map.sub_sectors {
        ssectors.extend_from_slice(&ss.num_segs.to_le_bytes());
        ssectors.extend_from_slice(&ss.first_seg.to_le_bytes());
    }
    out.push(("SSECTORS".into(), ssectors));
    let mut nodes = Vec::new();
    for n in &map.nodes {
        nodes.extend_from_slice(&n.x.to_le_bytes());
        nodes.extend_from_slice(&n.y.to_le_bytes());
        nodes.extend_from_slice(&n.dx.to_le_bytes());
        nodes.extend_from_slice(&n.dy.to_le_bytes());
        for child in &n.bbox {
            for v in child {
                nodes.extend_from_slice(&v.to_le_bytes());
            }
        }
        nodes.extend_from_slice(&n.children[0].to_le_bytes());
        nodes.extend_from_slice(&n.children[1].to_le_bytes());
    }
    out.push(("NODES".into(), nodes));
    let mut sectors = Vec::new();
    for s in &map.sectors {
        sectors.extend_from_slice(&s.floor_height.to_le_bytes());
        sectors.extend_from_slice(&s.ceiling_height.to_le_bytes());
        sectors.extend_from_slice(s.floor_pic.as_bytes());
        sectors.extend_from_slice(s.ceiling_pic.as_bytes());
        sectors.extend_from_slice(&s.light_level.to_le_bytes());
        sectors.extend_from_slice(&s.special.to_le_bytes());
        sectors.extend_from_slice(&s.tag.to_le_bytes());
    }
    out.push(("SECTORS".into(), sectors));
    out.push(("REJECT".into(), map.reject.data.clone()));
    out.push(("BLOCKMAP".into(), map.blockmap.data.clone()));
    out
}

#[test]
fn map_loader_fuzz_truncated_and_mutated_lumps_never_panics() {
    let map = valid_map();
    let lump_vec = minimal_map_lumps("E1M1", &map);
    let lumps: Vec<(&str, Vec<u8>)> = lump_vec
        .iter()
        .map(|(name, data)| (name.as_str(), data.clone()))
        .collect();
    let base = build_wad_bytes(b"PWAD", &lumps);
    let mut rng = Rng::new(0xdead_beef_cafe_1234);
    for case in 0..128 {
        let mut bytes = base.clone();
        match case % 3 {
            0 => {
                let len = rng.below(bytes.len() + 1);
                bytes.truncate(len);
            }
            1 => {
                let count = 1 + rng.below(8);
                for _ in 0..count {
                    let idx = rng.below(bytes.len());
                    bytes[idx] ^= 1u8 << (rng.below(8));
                }
            }
            _ => {
                // Mutate directory offsets/counts directly.
                if bytes.len() >= 12 {
                    bytes[4 + rng.below(4)] ^= 0xff;
                }
                let idx = 12 + rng.below(bytes.len().saturating_sub(12).max(1));
                if idx < bytes.len() {
                    bytes[idx] ^= 0x80;
                }
            }
        }
        let mut wad = WadDirectory::new();
        if wad.add_wad_bytes("mapfuzz.wad", bytes).is_ok() {
            let _ = wad.load_map("E1M1").map(|m| m.validate());
            for i in 0..wad.num_lumps() {
                let _ = wad.lump_name(i);
                let _ = wad.read_lump(i);
            }
        }
    }
}
