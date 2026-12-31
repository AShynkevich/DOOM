// SPDX-License-Identifier: GPL-2.0-only

//! Deterministic fuzz/robustness tests for doom-engine inputs that do not
//! need a real IWAD: WAD resources, patches, maps/BSP, demo playback, and
//! network packet codecs/scheduler.

use doom_core::fixed::FRACUNIT;
use doom_core::map::NF_SUBSECTOR;
use doom_core::wad::WadDirectory;
use doom_engine::demo::{
    DEMO_HEADER_SIZE, DemoHeader, DemoPlayOptions, encode_demo, play_demo_with_options,
};
use doom_engine::game::{GameError, GameMode, GameState, Skill, TicCmd};
use doom_engine::gfx::{Framebuffer, Patch, draw_patch, draw_patch_raw, parse_playpal};
use doom_engine::level::Level;
use doom_engine::net::{BACKUPTICS, NetGame, NetPacket, PL_DRONE, SETUP_PACKET_SIZE, SetupPacket};
use doom_engine::render::{AspectPolicy, RenderTarget, Renderer, ViewSettings};
use doom_engine::resources::Resources;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next_u32(&mut self) -> u32 {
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

fn build_wad_bytes(lumps: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(b"PWAD");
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

fn wad_from(lumps: Vec<(String, Vec<u8>)>) -> WadDirectory {
    let bytes = build_wad_bytes(&lumps);
    let mut wad = WadDirectory::new();
    wad.add_wad_bytes("synthetic.wad", bytes)
        .expect("synthetic wad");
    wad
}

fn set_lump(lumps: &mut Vec<(String, Vec<u8>)>, name: &str, data: Option<Vec<u8>>) {
    let wanted = name.to_ascii_uppercase();
    if let Some(slot) = lumps.iter_mut().find(|(n, _)| *n == wanted) {
        match data {
            Some(d) => slot.1 = d,
            None => {
                let idx = lumps.iter().position(|(n, _)| *n == wanted).unwrap();
                lumps.remove(idx);
            }
        }
    } else if let Some(d) = data {
        lumps.push((wanted, d));
    }
}

fn patch_1x8() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&1i16.to_le_bytes()); // width
    out.extend_from_slice(&8i16.to_le_bytes()); // height
    out.extend_from_slice(&0i16.to_le_bytes()); // left
    out.extend_from_slice(&0i16.to_le_bytes()); // top
    out.extend_from_slice(&12i32.to_le_bytes()); // column offset
    out.extend_from_slice(&[0, 8, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0xff]);
    out
}

fn pnames(names: &[&str]) -> Vec<u8> {
    let mut out = (names.len() as i32).to_le_bytes().to_vec();
    for name in names {
        let mut raw = [0u8; 8];
        for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
            *dst = src.to_ascii_uppercase();
        }
        out.extend_from_slice(&raw);
    }
    out
}

fn texture_record(name: &str, width: i16, height: i16, patches: &[(i16, i16, i16)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut raw = [0u8; 8];
    for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
        *dst = src.to_ascii_uppercase();
    }
    out.extend_from_slice(&raw);
    out.extend_from_slice(&0i32.to_le_bytes()); // masked
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes()); // column directory
    out.extend_from_slice(&(patches.len() as i16).to_le_bytes());
    for &(ox, oy, idx) in patches {
        out.extend_from_slice(&ox.to_le_bytes());
        out.extend_from_slice(&oy.to_le_bytes());
        out.extend_from_slice(&idx.to_le_bytes());
        out.extend_from_slice(&0i16.to_le_bytes()); // step
        out.extend_from_slice(&0i16.to_le_bytes()); // colormap
    }
    out
}

fn texture_lump(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (records.len() as i32).to_le_bytes().to_vec();
    let mut offset = 4 + records.len() * 4;
    for rec in records {
        out.extend_from_slice(&(offset as i32).to_le_bytes());
        offset += rec.len();
    }
    for rec in records {
        out.extend_from_slice(rec);
    }
    out
}

fn resources_lumps() -> Vec<(String, Vec<u8>)> {
    let mut colormap = vec![0u8; 256];
    for (i, b) in colormap.iter_mut().enumerate() {
        *b = i as u8;
    }
    vec![
        ("PATCH1".into(), patch_1x8()),
        ("PNAMES".into(), pnames(&["PATCH1"])),
        (
            "TEXTURE1".into(),
            texture_lump(&[texture_record("TEX1", 1, 8, &[(0, 0, 0)])]),
        ),
        ("F_START".into(), Vec::new()),
        ("FLAT1".into(), vec![11u8; 4096]),
        ("F_SKY1".into(), vec![22u8; 4096]),
        ("F_END".into(), Vec::new()),
        ("S_START".into(), Vec::new()),
        ("TROOA1".into(), patch_1x8()),
        ("S_END".into(), Vec::new()),
        ("COLORMAP".into(), colormap),
        ("PLAYPAL".into(), vec![0u8; 768]),
    ]
}

fn node_bytes(children: [u16; 2]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0i16.to_le_bytes()); // x
    out.extend_from_slice(&0i16.to_le_bytes()); // y
    out.extend_from_slice(&0i16.to_le_bytes()); // dx
    out.extend_from_slice(&1i16.to_le_bytes()); // dy
    for _child in 0..2 {
        for v in [128i16, -128, -128, 128] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(&children[0].to_le_bytes());
    out.extend_from_slice(&children[1].to_le_bytes());
    out
}

fn map_lumps(name: &str, nodes: Vec<u8>) -> Vec<(String, Vec<u8>)> {
    let mut things = Vec::new();
    // Player 1 start at (0, 0), angle 0, easy/normal/hard.
    for v in [0i16, 0, 0, 1, 7] {
        things.extend_from_slice(&v.to_le_bytes());
    }
    let mut linedefs = Vec::new();
    for v in [0i16, 1, 1, 0, 0, 0, -1] {
        linedefs.extend_from_slice(&v.to_le_bytes());
    }
    let mut sidedefs = Vec::new();
    sidedefs.extend_from_slice(&0i16.to_le_bytes());
    sidedefs.extend_from_slice(&0i16.to_le_bytes());
    for name in ["-", "-", "-"] {
        let mut raw = [0u8; 8];
        for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
            *dst = src;
        }
        sidedefs.extend_from_slice(&raw);
    }
    sidedefs.extend_from_slice(&0i16.to_le_bytes());
    let mut vertexes = Vec::new();
    for (x, y) in [(0i16, 0i16), (64, 0)] {
        vertexes.extend_from_slice(&x.to_le_bytes());
        vertexes.extend_from_slice(&y.to_le_bytes());
    }
    let mut segs = Vec::new();
    for v in [0i16, 1, 0, 0, 0, 0] {
        segs.extend_from_slice(&v.to_le_bytes());
    }
    let mut ssectors = Vec::new();
    for v in [1i16, 0] {
        ssectors.extend_from_slice(&v.to_le_bytes());
    }
    let mut sectors = Vec::new();
    sectors.extend_from_slice(&0i16.to_le_bytes()); // floor
    sectors.extend_from_slice(&128i16.to_le_bytes()); // ceiling
    let mut flat = [0u8; 8];
    flat[..5].copy_from_slice(b"FLAT1");
    sectors.extend_from_slice(&flat);
    let mut sky = [0u8; 8];
    sky[..6].copy_from_slice(b"F_SKY1");
    sectors.extend_from_slice(&sky);
    sectors.extend_from_slice(&160i16.to_le_bytes()); // light
    sectors.extend_from_slice(&0i16.to_le_bytes()); // special
    sectors.extend_from_slice(&0i16.to_le_bytes()); // tag
    let mut blockmap = Vec::new();
    for v in [0i16, 0, 1, 1, 5, -1] {
        blockmap.extend_from_slice(&v.to_le_bytes());
    }
    vec![
        (name.to_string(), Vec::new()),
        ("THINGS".into(), things),
        ("LINEDEFS".into(), linedefs),
        ("SIDEDEFS".into(), sidedefs),
        ("VERTEXES".into(), vertexes),
        ("SEGS".into(), segs),
        ("SSECTORS".into(), ssectors),
        ("NODES".into(), nodes),
        ("SECTORS".into(), sectors),
        ("REJECT".into(), vec![0u8; 8]),
        ("BLOCKMAP".into(), blockmap),
    ]
}

fn map_wad_lumps(cyclic: bool) -> Vec<(String, Vec<u8>)> {
    let mut lumps = resources_lumps();
    let nodes = if cyclic {
        // root(node1)->node0->node1 cycle
        let mut out = node_bytes([1, NF_SUBSECTOR]);
        out.extend_from_slice(&node_bytes([0, NF_SUBSECTOR]));
        out
    } else {
        node_bytes([NF_SUBSECTOR, NF_SUBSECTOR])
    };
    lumps.extend(map_lumps("E1M1", nodes));
    lumps
}

#[test]
fn patch_decode_fuzz_and_extreme_draw_no_panic() {
    let mut base = Vec::new();
    base.extend_from_slice(&2i16.to_le_bytes()); // width
    base.extend_from_slice(&3i16.to_le_bytes()); // height
    base.extend_from_slice(&0i16.to_le_bytes());
    base.extend_from_slice(&0i16.to_le_bytes());
    base.extend_from_slice(&16i32.to_le_bytes()); // column 0
    base.extend_from_slice(&23i32.to_le_bytes()); // column 1
    // col0: post at y0 len2 pixels 4,5 + trailing pad; terminator
    base.extend_from_slice(&[0, 2, 0, 4, 5, 0, 0xff]);
    // col1: post at y1 len1 pixel 9 + trailing pad; terminator
    base.extend_from_slice(&[1, 1, 0, 9, 0, 0xff]);
    assert_eq!(base.len(), 29);

    for len in 0..=base.len() {
        let _ = Patch::decode(&base[..len]);
    }
    let mut rng = Rng::new(0x1234_5678_9abc_def0);
    for _ in 0..256 {
        let mut bytes = base.clone();
        let muts = 1 + rng.below(6);
        for _ in 0..muts {
            let idx = rng.below(bytes.len());
            bytes[idx] ^= 1u8 << rng.below(8);
        }
        if let Ok(patch) = Patch::decode(&bytes) {
            let _ = patch.to_columns();
            let mut fb = Framebuffer::new(32, 32);
            draw_patch(&mut fb, &patch, 0, 0, None);
            let mut remap = [0u8; 256];
            for (i, v) in remap.iter_mut().enumerate() {
                *v = i as u8;
            }
            draw_patch_raw(&mut fb, &patch, -100, 50, Some(&remap));
        }
    }

    // Dimension/post keeping attacks are rejected by the decode limits.
    let mut huge = base.clone();
    huge[0..2].copy_from_slice(&5000i16.to_le_bytes());
    assert!(Patch::decode(&huge).is_err());
    let mut many_posts = vec![0u8; 1024 * 1024 + 4];
    many_posts[..8].copy_from_slice(&base[..8]);
    many_posts[8..12].copy_from_slice(&12i32.to_le_bytes());
    // Column offset 12 points at a long run of zero-length posts; decoding
    // must stop at the post-count limit instead of allocating unboundedly.
    assert!(Patch::decode(&many_posts).is_err());

    let decoded = Patch::decode(&base).unwrap();
    let mut fb = Framebuffer::new(8, 8);
    for (x, y) in [
        (i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX),
        (i32::MIN, 0),
        (0, i32::MAX),
        (i32::MAX - 1, i32::MIN + 1),
    ] {
        draw_patch(&mut fb, &decoded, x, y, None);
        draw_patch_raw(&mut fb, &decoded, x, y, None);
    }
    let mut extreme = decoded.clone();
    extreme.left_offset = i32::MIN;
    extreme.top_offset = i32::MAX;
    draw_patch(&mut fb, &extreme, i32::MAX, i32::MIN, None);
}

#[test]
fn resources_malformed_synthetic_lumps_are_rejected_without_panic() {
    let base = resources_lumps();
    let ok = Resources::load(&wad_from(base.clone())).expect("base resources");
    assert_eq!(ok.textures.len(), 1);
    assert_eq!(ok.sky_flat, 1);
    assert_eq!(ok.flats.len(), 2);

    type Lumps = Vec<(String, Vec<u8>)>;
    let mut cases: Vec<(String, Lumps)> = Vec::new();
    let mut make = |name: &str, f: &dyn Fn(&mut Lumps)| {
        let mut lumps = base.clone();
        f(&mut lumps);
        cases.push((name.to_string(), lumps));
    };

    make("missing pnames", &|l| set_lump(l, "PNAMES", None));
    make("pnames short", &|l| set_lump(l, "PNAMES", Some(vec![])));
    make("pnames header short", &|l| {
        set_lump(l, "PNAMES", Some(vec![1, 2, 3]))
    });
    make("pnames negative count", &|l| {
        let mut d = (-1i32).to_le_bytes().to_vec();
        d.extend_from_slice(&[0u8; 8]);
        set_lump(l, "PNAMES", Some(d));
    });
    make("pnames huge count", &|l| {
        set_lump(l, "PNAMES", Some(i32::MAX.to_le_bytes().to_vec()));
    });
    make("pnames truncated table", &|l| {
        let mut d = 2i32.to_le_bytes().to_vec();
        d.extend_from_slice(b"PATCH1\0\0");
        set_lump(l, "PNAMES", Some(d));
    });
    make("pnames missing patch", &|l| {
        set_lump(l, "PNAMES", Some(pnames(&["NOPE"])));
    });

    make("missing texture1", &|l| set_lump(l, "TEXTURE1", None));
    make("texture1 empty", &|l| {
        set_lump(l, "TEXTURE1", Some(Vec::new()))
    });
    make("texture1 short header", &|l| {
        set_lump(l, "TEXTURE1", Some(vec![0, 1]))
    });
    make("texture1 negative count", &|l| {
        set_lump(l, "TEXTURE1", Some((-1i32).to_le_bytes().to_vec()))
    });
    make("texture1 huge count", &|l| {
        set_lump(l, "TEXTURE1", Some(i32::MAX.to_le_bytes().to_vec()))
    });
    make("texture1 bad offset negative", &|l| {
        let mut d = 1i32.to_le_bytes().to_vec();
        d.extend_from_slice(&(-4i32).to_le_bytes());
        set_lump(l, "TEXTURE1", Some(d))
    });
    make("texture1 bad offset oob", &|l| {
        let mut d = 1i32.to_le_bytes().to_vec();
        d.extend_from_slice(&9999i32.to_le_bytes());
        set_lump(l, "TEXTURE1", Some(d))
    });
    make("texture1 header out of bounds", &|l| {
        let mut d = 1i32.to_le_bytes().to_vec();
        d.extend_from_slice(&4i32.to_le_bytes());
        d.extend_from_slice(&[0u8; 10]);
        set_lump(l, "TEXTURE1", Some(d))
    });
    make("texture1 zero width", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record("T", 0, 8, &[])])),
        )
    });
    make("texture1 zero height", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record("T", 1, 0, &[])])),
        )
    });
    make("texture1 huge width", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record(
                "T",
                i16::MAX,
                8,
                &[(0, 0, 0)],
            )])),
        )
    });
    make("texture1 huge pixels", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record(
                "T",
                4096,
                2048,
                &[(0, 0, 0)],
            )])),
        )
    });
    make("texture1 negative patch count", &|l| {
        let mut rec = texture_record("T", 1, 8, &[]);
        // patchcount is at record offset 20.
        rec[20..22].copy_from_slice(&(-1i16).to_le_bytes());
        set_lump(l, "TEXTURE1", Some(texture_lump(&[rec])));
    });
    make("texture1 too many patches", &|l| {
        let patches = vec![(0i16, 0i16, 0i16); 2049];
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record("T", 1, 8, &patches)])),
        );
    });
    make("texture1 patches truncated", &|l| {
        let mut rec = texture_record("T", 1, 8, &[(0, 0, 0)]);
        rec.truncate(24);
        set_lump(l, "TEXTURE1", Some(texture_lump(&[rec])));
    });
    make("texture1 bad patch index", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record("T", 1, 8, &[(0, 0, 5)])])),
        );
    });
    make("texture1 negative patch index", &|l| {
        set_lump(
            l,
            "TEXTURE1",
            Some(texture_lump(&[texture_record("T", 1, 8, &[(0, 0, -1)])])),
        );
    });
    make("texture total pixel budget", &|l| {
        let recs: Vec<_> = (0..17)
            .map(|_| texture_record("T", 2048, 2048, &[(0, 0, 0)]))
            .collect();
        set_lump(l, "TEXTURE1", Some(texture_lump(&recs)));
    });
    make("texture2 malformed", &|l| {
        set_lump(l, "TEXTURE2", Some(vec![1, 2, 3]))
    });

    make("flats missing f_start", &|l| set_lump(l, "F_START", None));
    make("flats missing f_end", &|l| set_lump(l, "F_END", None));
    make("flats empty range", &|l| {
        // Put F_END immediately after F_START.
        set_lump(l, "F_START", None);
        set_lump(l, "F_END", None);
        let mut new_l = Vec::new();
        for (i, (n, d)) in l.iter().enumerate() {
            if n == "FLAT1" {
                new_l.push(("F_START".into(), Vec::new()));
                new_l.push(("F_END".into(), Vec::new()));
            } else if n != "F_SKY1" {
                new_l.push((n.clone(), d.clone()));
            }
            let _ = i;
        }
        *l = new_l;
    });
    make("flats f_end before f_start", &|l| {
        set_lump(l, "F_START", None);
        set_lump(l, "F_END", None);
        let idx = l.iter().position(|(n, _)| n == "FLAT1").unwrap();
        l.insert(idx, ("F_END".into(), Vec::new()));
        l.insert(idx + 1, ("F_START".into(), Vec::new()));
        let sky = l.iter().position(|(n, _)| n == "F_SKY1").unwrap();
        let start = l.iter().position(|(n, _)| n == "F_START").unwrap();
        if sky > start {
            // F_SKY1 after F_START is fine; ensure F_END is before F_START.
        }
    });
    make("flats missing sky", &|l| set_lump(l, "F_SKY1", None));

    make("sprites missing s_start", &|l| set_lump(l, "S_START", None));
    make("sprites missing s_end", &|l| set_lump(l, "S_END", None));
    make("sprites empty range", &|l| {
        set_lump(l, "S_START", None);
        let idx = l.iter().position(|(n, _)| n == "TROOA1").unwrap();
        l.remove(idx);
        let idx = l.iter().position(|(n, _)| n == "S_END").unwrap();
        l.insert(idx, ("S_START".into(), Vec::new()));
    });

    make("colormap missing", &|l| set_lump(l, "COLORMAP", None));
    make("colormap short", &|l| {
        set_lump(l, "COLORMAP", Some(vec![0u8; 255]))
    });

    for (name, lumps) in cases {
        let wad = wad_from(lumps);
        let result = Resources::load(&wad);
        assert!(
            result.is_err(),
            "malformed resource case {name:?} unexpectedly loaded"
        );
    }

    // PLAYPAL is optional/short-tolerant: only parse_playpal must be safe.
    let mut no_playpal = base.clone();
    set_lump(&mut no_playpal, "PLAYPAL", None);
    let res = Resources::load(&wad_from(no_playpal)).expect("no playpal allowed");
    assert!(res.playpal.is_empty());
    assert!(parse_playpal(&res.playpal).is_empty());
    let mut short_playpal = base;
    set_lump(&mut short_playpal, "PLAYPAL", Some(vec![7u8; 100]));
    let res = Resources::load(&wad_from(short_playpal)).expect("short playpal allowed");
    assert_eq!(res.playpal.len(), 100);
    let _ = parse_playpal(&res.playpal);
}

#[test]
fn resources_mutation_fuzz_200_cases_never_panics() {
    let base_lumps = resources_lumps();
    let base = build_wad_bytes(&base_lumps);
    let mut rng = Rng::new(0xfeed_face_cafe_beef);
    for case in 0..200 {
        let mut bytes = base.clone();
        match case % 4 {
            0 => {
                let count = 1 + rng.below(6);
                for _ in 0..count {
                    let idx = rng.below(bytes.len());
                    bytes[idx] ^= 1u8 << rng.below(8);
                }
            }
            1 => {
                let len = rng.below(bytes.len() + 1);
                bytes.truncate(len);
            }
            2 => {
                for _ in 0..rng.below(24) {
                    bytes.push(rng.next_u32() as u8);
                }
            }
            _ => {
                if bytes.len() > 12 {
                    let idx = 12 + rng.below(bytes.len() - 12);
                    bytes[idx] = rng.next_u32() as u8;
                }
            }
        }
        let mut wad = WadDirectory::new();
        if wad.add_wad_bytes("mutated.wad", bytes).is_ok()
            && let Ok(res) = Resources::load(&wad)
        {
            let _ = parse_playpal(&res.playpal);
        }
    }
}

#[test]
fn renderer_texture_compile_pathological_cases_no_panic() {
    // 300 overlapping patches on one column (overflows a u8 counter).
    let mut lumps = resources_lumps();
    let patches: Vec<(i16, i16, i16)> = (0..300).map(|_| (0i16, 0i16, 0i16)).collect();
    set_lump(&mut lumps, "PNAMES", Some(pnames(&["PATCH1"])));
    set_lump(
        &mut lumps,
        "TEXTURE1",
        Some(texture_lump(&[texture_record("BIG", 1, 8, &patches)])),
    );
    let res = Resources::load(&wad_from(lumps)).expect("300-patch resources");
    assert_eq!(res.textures[0].patches.len(), 300);
    let _ = Renderer::new_with_target(
        &res,
        ViewSettings {
            screenblocks: 11,
            detail: 0,
        },
        RenderTarget::new(320, 200, AspectPolicy::Widescreen),
    );

    // Malformed patch data and crafted column offsets.
    let mut bad_min = Vec::new();
    bad_min.extend_from_slice(&1i16.to_le_bytes());
    bad_min.extend_from_slice(&8i16.to_le_bytes());
    bad_min.extend_from_slice(&0i16.to_le_bytes());
    bad_min.extend_from_slice(&0i16.to_le_bytes());
    bad_min.extend_from_slice(&i32::MIN.to_le_bytes());

    let mut bad_max = bad_min.clone();
    bad_max[8..12].copy_from_slice(&i32::MAX.to_le_bytes());

    let mut bad_neg = bad_min.clone();
    bad_neg[8..12].copy_from_slice(&(-7i32).to_le_bytes());

    let mut negative_width = Vec::new();
    negative_width.extend_from_slice(&(-3i16).to_le_bytes());
    negative_width.extend_from_slice(&8i16.to_le_bytes());
    negative_width.extend_from_slice(&[0u8; 12]);

    let mut lumps = resources_lumps();
    for (name, data) in [
        ("BADMIN", bad_min),
        ("BADMAX", bad_max.clone()),
        ("BADNEG", bad_neg),
        ("NEGW", negative_width),
        ("SHORT0", Vec::new()),
        ("SHORT1", vec![1]),
        ("SHORT3", vec![1, 0, 4]),
        ("SHORT7", vec![7; 7]),
        ("SHORT11", vec![7; 11]),
        ("BADHDR", bad_max),
    ] {
        set_lump(&mut lumps, name, Some(data));
    }
    let pnames_list = [
        "PATCH1", "BADMIN", "BADMAX", "BADNEG", "NEGW", "SHORT0", "SHORT1", "SHORT3", "SHORT7",
        "SHORT11", "BADHDR",
    ];
    set_lump(&mut lumps, "PNAMES", Some(pnames(&pnames_list)));
    let mut patch_entries: Vec<(i16, i16, i16)> = Vec::new();
    for (i, _) in pnames_list.iter().enumerate() {
        patch_entries.push((0, 0, i as i16));
    }
    // Overlap several malformed patches on the same columns to hit the
    // composite path too.
    patch_entries.push((1, 0, 1));
    patch_entries.push((2, 0, 0));
    patch_entries.push((3, 0, 4));
    patch_entries.push((3000, 0, 0));
    // Single-patch columns exercise the `single` path where a crafted
    // i32::MAX column offset used to overflow in `col_off + 3`.
    set_lump(
        &mut lumps,
        "TEXTURE1",
        Some(texture_lump(&[
            texture_record("PATHO", 4, 8, &patch_entries),
            texture_record("SINGL1", 1, 8, &[(0, 0, 1)]),
            texture_record("SINGL2", 1, 8, &[(0, 0, 2)]),
        ])),
    );
    let res = Resources::load(&wad_from(lumps)).expect("pathological resources");
    let renderer = Renderer::new_with_target(
        &res,
        ViewSettings {
            screenblocks: 11,
            detail: 0,
        },
        RenderTarget::new(800, 600, AspectPolicy::Widescreen),
    );
    assert_eq!(renderer.screen.width, 800);
}

#[test]
fn cyclic_map_is_rejected_and_runtime_guards_terminate() {
    let wad = wad_from(map_wad_lumps(true));
    let resources = Resources::load(&wad).expect("resources");
    let err = match Level::load(&wad, &resources, "E1M1") {
        Ok(_) => panic!("cyclic map unexpectedly loaded"),
        Err(err) => err.to_string(),
    };
    assert!(
        err.to_lowercase().contains("cycle"),
        "unexpected cyclic map error: {err}"
    );

    let cyclic_wad = wad_from(map_wad_lumps(true));
    let res = Resources::load(&cyclic_wad).unwrap();
    let mut state = GameState::new(res, GameMode::Shareware, Skill::Medium);
    let load = state.load_level(&cyclic_wad, "E1M1");
    assert!(matches!(load, Err(GameError::Level(_))));

    // Valid synthetic map loads; corrupt its node graph at runtime and make
    // sure point_in_subsector and the iterative renderer terminate safely.
    let wad = wad_from(map_wad_lumps(false));
    let resources = Resources::load(&wad).unwrap();
    let mut level = Level::load(&wad, &resources, "E1M1").expect("valid level");
    assert_eq!(level.nodes.len(), 1);
    let sub = level.point_in_subsector(10 * FRACUNIT, 0);
    assert!(sub.index() < level.subsectors.len());
    level.nodes[0].children = [0, 0]; // self cycle
    let sub = level.point_in_subsector(10 * FRACUNIT, 0);
    assert!(sub.index() < level.subsectors.len());
    level.nodes[0].children = [99, NF_SUBSECTOR];
    let sub = level.point_in_subsector(10 * FRACUNIT, 0);
    assert!(sub.index() < level.subsectors.len());

    let mut state = GameState::new(resources, GameMode::Shareware, Skill::Medium);
    state.load_level(&wad, "E1M1").expect("valid map load");
    {
        let level = state.level.as_mut().unwrap();
        level.nodes[0].children = [0, 0];
    }
    let mut renderer = Renderer::new(
        &state.resources,
        ViewSettings {
            screenblocks: 11,
            detail: 0,
        },
    );
    assert!(renderer.render_player_view(&state, 0));
    // Out-of-range player index is rejected without panicking.
    assert!(!renderer.render_player_view(&state, 99));

    // Extreme camera poses exercise point_to_dist/sprite guards.
    let pose = doom_engine::render::ViewPose {
        x: i32::MIN,
        y: i32::MAX,
        z: 0,
        angle: 0x8000_0000,
    };
    assert!(renderer.render_player_view_with_pose(&state, 0, Some(pose)));
    let pose2 = doom_engine::render::ViewPose {
        x: i32::MAX,
        y: i32::MIN,
        z: 0,
        angle: 0xffff_ffff,
    };
    assert!(renderer.render_player_view_with_pose(&state, 0, Some(pose2)));
}

#[test]
fn demo_header_and_play_demo_fuzz_only_ok_or_invalid() {
    let mut lumps = resources_lumps();
    // Shareware E1M1..E1M9 all share the same tiny valid map.
    for map in 1..=9 {
        let name = format!("E1M{map}");
        let nodes = node_bytes([NF_SUBSECTOR, NF_SUBSECTOR]);
        lumps.extend(map_lumps(&name, nodes));
    }
    let wad = wad_from(lumps);

    let valid_header = DemoHeader {
        version: 110,
        skill: Skill::Medium,
        episode: 1,
        map: 1,
        deathmatch: 0,
        respawn: false,
        fast: false,
        nomonsters: false,
        consoleplayer: 0,
        playeringame: [true, false, false, false],
    }
    .to_bytes();
    for len in 0..=valid_header.len() {
        let parsed = DemoHeader::parse(&valid_header[..len]);
        assert_eq!(parsed.is_ok(), len >= DEMO_HEADER_SIZE);
    }
    let mut rng = Rng::new(0x0bad_f00d_dead_c0de);
    for _ in 0..256 {
        let mut header = valid_header;
        let muts = 1 + rng.below(4);
        for _ in 0..muts {
            let idx = rng.below(header.len());
            header[idx] = rng.next_u32() as u8;
        }
        let _ = DemoHeader::parse(&header);
    }

    let cmds = [
        TicCmd {
            forward_move: 10,
            side_move: 0,
            angle_turn: 0,
            ..TicCmd::default()
        },
        TicCmd {
            forward_move: -5,
            side_move: 2,
            angle_turn: 128,
            buttons: 2,
            ..TicCmd::default()
        },
    ];
    let base_demo = encode_demo(Skill::Medium, 1, 1, &cmds);
    let options = DemoPlayOptions {
        stop_on_level_completed: false,
        max_tics: Some(2),
    };
    let check = |demo: &[u8]| {
        let resources = Resources::load(&wad).expect("resources");
        let result = play_demo_with_options(
            &wad,
            resources,
            demo,
            Some(GameMode::Shareware),
            None,
            options,
        );
        match result {
            Ok(_) | Err(GameError::Invalid(_)) => {}
            Err(other) => panic!("unexpected demo error for {demo:?}: {other:?}"),
        }
    };

    // Every truncation, including partial header/ticcmd and trailing bytes.
    for len in 0..=base_demo.len() {
        check(&base_demo[..len]);
    }
    check(&[valid_header.as_slice(), &[0u8; 3]].concat());

    for _ in 0..200 {
        let mut demo = base_demo.clone();
        let muts = 1 + rng.below(4);
        for _ in 0..muts {
            let idx = rng.below(demo.len());
            demo[idx] = rng.next_u32() as u8;
        }
        if rng.below(4) == 0 {
            let len = rng.below(demo.len() + 1);
            demo.truncate(len);
        }
        check(&demo);
    }
}

#[test]
fn net_packet_codecs_and_receive_fuzz_never_panic() {
    let mut rng = Rng::new(0x1357_9bdf_2468_ace0);
    let patterns: [u8; 4] = [0x00, 0xff, 0x80, 0x55];
    for len in 0..=24usize {
        for &pat in &patterns {
            let blob = vec![pat; len];
            let _ = NetPacket::decode(&blob);
            let _ = SetupPacket::decode(&blob);
        }
        let mut blob = vec![0u8; len];
        for b in &mut blob {
            *b = rng.next_u32() as u8;
        }
        let _ = NetPacket::decode(&blob);
        let _ = SetupPacket::decode(&blob);
    }
    for _ in 0..200 {
        let len = rng.below(40);
        let mut blob = vec![0u8; len];
        for b in &mut blob {
            *b = rng.next_u32() as u8;
        }
        if let Ok(packet) = NetPacket::decode(&blob) {
            let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
            let _ = game.receive_packet(rng.below(4), &packet);
        }
        let _ = SetupPacket::decode(&blob);
    }

    for _ in 0..200 {
        let mut game = NetGame::new(0, 2, 2, 1, false).unwrap();
        let flags = rng.next_u32();
        let cmd_count = rng.below(BACKUPTICS + 4);
        let mut cmds = Vec::with_capacity(cmd_count);
        for _ in 0..cmd_count {
            cmds.push(TicCmd {
                forward_move: rng.next_u32() as i8,
                side_move: rng.next_u32() as i8,
                angle_turn: rng.next_u32() as i16,
                consistancy: rng.next_u32() as i16,
                chat_char: rng.next_u32() as u8,
                buttons: rng.next_u32() as u8,
            });
        }
        let packet = NetPacket {
            flags,
            retransmitfrom: rng.next_u32() as u8,
            starttic: rng.next_u32() as u8,
            player: (rng.next_u32() as u8) | if rng.below(3) == 0 { PL_DRONE } else { 0 },
            cmds,
        };
        let node = rng.below(4);
        let _ = game.receive_packet(node, &packet);
        let _ = game.available_tics(rng.next_u32() as i32);
        let _ = game.cmd_for_player(rng.below(6), rng.next_u32() as i32);
        let _ = game.expand_tics(packet.starttic);
        let _ = game.build_packets();
        let _ = game.exit_packets();
        let _ = game.take_resend_pending();
        let mut local = TicCmd::default();
        game.stamp_local_consistency(&mut local);
        let _ = game.add_local_cmd(local);
    }
    // Valid setup packet size sanity.
    assert_eq!(SETUP_PACKET_SIZE, 16);
}
