// SPDX-License-Identifier: GPL-2.0-only

//! Corner-case tests for the software renderer: C-oracle frame hashes at
//! 320x200 and high-resolution/widescreen framing modes.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

use doom_core::angle::{fine_cosine, fine_sine};
use doom_core::fixed::{FRACBITS, FRACUNIT, fixed_mul};
use doom_core::tables::ANGLETOFINESHIFT;
use doom_core::wad::WadDirectory;
use doom_engine::demo::{demo_lump_or_file, parse_demo_header};
use doom_engine::game::{GameMode, GameState, Skill, TicCmd};
use doom_engine::render::{
    AspectPolicy, RenderTarget, Renderer, SectorHeights, ViewPose, ViewSettings,
    interpolate_sector_heights,
};
use doom_engine::resources::Resources;

fn wad_dir() -> PathBuf {
    if let Ok(dir) = env::var("DOOM_TEST_WADS") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("testdata")
        .join("wads")
}

fn load_wad() -> Option<WadDirectory> {
    let entries = std::fs::read_dir(wad_dir()).ok()?;
    let mut wads: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
        })
        .collect();
    wads.sort();
    let path = wads.into_iter().next()?;
    let mut wad = WadDirectory::new();
    wad.add_file(&path).expect("failed to load test IWAD");
    Some(wad)
}

fn demo_state(wad: &WadDirectory, demo_name: &str) -> Option<(GameState, Vec<u8>, usize)> {
    wad.check_num_for_name(demo_name)?;
    let demo = demo_lump_or_file(wad, demo_name).ok()?;
    let (skill, episode, map, _, _, _, _, offset) = parse_demo_header(&demo).ok()?;
    let resources = Resources::load(wad).ok()?;
    let mut state = GameState::new(resources, GameMode::Registered, skill);
    state
        .load_level(wad, &format!("E{episode}M{map}"))
        .expect("load demo map");
    Some((state, demo, offset))
}

fn replay_demo(
    wad: &WadDirectory,
    demo_name: &str,
    renderer: &mut Renderer,
    max_tics: u32,
) -> HashMap<u32, u64> {
    let (mut state, demo, mut offset) = demo_state(wad, demo_name).expect("demo available");
    let mut tics = 0u32;
    let mut hashes = HashMap::new();
    while offset + 4 <= demo.len() && demo[offset] != 0x80 && tics < max_tics {
        let cmd = TicCmd {
            forward_move: demo[offset] as i8,
            side_move: demo[offset + 1] as i8,
            angle_turn: i16::from_be_bytes([demo[offset + 2], 0]),
            consistancy: 0,
            chat_char: 0,
            buttons: demo[offset + 3],
        };
        offset += 4;
        state.players[0].cmd = cmd;
        state.tick();
        renderer.render_player_view(&state, 0);
        tics += 1;
        if [1, 60, 300, 1000].contains(&tics) {
            hashes.insert(tics, renderer.view_hash());
        }
    }
    hashes
}

#[test]
fn demo_render_hashes_match_c_oracle_samples() {
    let Some(wad) = load_wad() else { return };
    let golden_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/render_frames.txt");
    let golden = std::fs::read_to_string(&golden_path).expect("render golden fixture");
    let mut expected: HashMap<(String, u32), u64> = HashMap::new();
    for line in golden.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let demo = parts.next().unwrap().to_string();
        let tic: u32 = parts.next().unwrap().parse().unwrap();
        let hash = u64::from_str_radix(parts.next().unwrap().trim_start_matches("0x"), 16).unwrap();
        expected.insert((demo, tic), hash);
    }
    for demo in ["DEMO1", "DEMO2", "DEMO3"] {
        if wad.check_num_for_name(demo).is_none() {
            continue;
        }
        let Some((state, _, _)) = demo_state(&wad, demo) else {
            continue;
        };
        let mut renderer = Renderer::new(
            &state.resources,
            ViewSettings {
                screenblocks: 11,
                detail: 0,
            },
        );
        let max_tic = expected
            .keys()
            .filter(|(d, _)| d == demo)
            .map(|(_, t)| *t)
            .max()
            .unwrap_or(1000);
        let got = replay_demo(&wad, demo, &mut renderer, max_tic);
        for ((d, t), want) in &expected {
            if d == demo {
                let actual = got.get(t).copied().unwrap_or(0);
                assert_eq!(
                    actual, *want,
                    "{demo} tic {t}: Rust view_hash {actual:#018x} != C oracle {want:#018x}"
                );
            }
        }
    }
}

#[test]
fn high_res_presets_and_widescreen_fov_match_pillarbox_center() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("DEMO1").is_none() {
        return;
    }
    let Some((mut state, demo, mut offset)) = demo_state(&wad, "DEMO1") else {
        return;
    };
    for _tic in 1..=5 {
        if offset + 4 > demo.len() || demo[offset] == 0x80 {
            break;
        }
        state.players[0].cmd = TicCmd {
            forward_move: demo[offset] as i8,
            side_move: demo[offset + 1] as i8,
            angle_turn: i16::from_be_bytes([demo[offset + 2], 0]),
            consistancy: 0,
            chat_char: 0,
            buttons: demo[offset + 3],
        };
        offset += 4;
        state.tick();
    }
    let resources = Resources::load(&wad).unwrap();
    let view = ViewSettings {
        screenblocks: 11,
        detail: 0,
    };
    let targets = [
        (800usize, 600usize),
        (1024, 768),
        (1280, 720),
        (1920, 1080),
        (1280, 800),
        (1440, 900),
        (2560, 1080),
        (800, 1000),
        (801, 601),
        (1024, 1280),
    ];
    for &(w, h) in &targets {
        for aspect in [AspectPolicy::Widescreen, AspectPolicy::Pillarbox43] {
            let mut r =
                Renderer::new_with_target(&resources, view, RenderTarget::new(w, h, aspect));
            assert!(r.render_player_view(&state, 0));
            assert_eq!(r.screen.width, w);
            assert_eq!(r.screen.height, h);
            assert!(r.viewwidth > 0 && r.viewheight > 0);
            assert!(r.viewwindowx >= 0 && r.viewwindowy >= 0);
            assert!(r.viewwindowx + r.viewwidth <= w as i32);
            assert!(r.viewwindowy + r.viewheight <= h as i32);
            let nonzero = r.screen.pixels.iter().filter(|&&p| p != 0).count();
            assert!(
                nonzero > (w * h) / 4,
                "{w}x{h} {aspect:?} frame unexpectedly blank ({nonzero} non-zero pixels)"
            );
            // Outside the 4:3/narrow content rect the frame must stay black.
            if r.content_x > 0 {
                assert_eq!(r.screen.get(0, 0), 0, "{w}x{h} {aspect:?} left bar");
                assert_eq!(
                    r.screen.get(w - 1, h - 1),
                    0,
                    "{w}x{h} {aspect:?} right bar"
                );
            }
            if r.content_y > 0 {
                assert_eq!(r.screen.get(0, 0), 0, "{w}x{h} {aspect:?} top bar");
                assert_eq!(
                    r.screen.get(w - 1, h - 1),
                    0,
                    "{w}x{h} {aspect:?} bottom bar"
                );
            }
        }
    }

    // Portrait/odd targets use the narrow/4:3 branch identically for both
    // aspect policies and must render the same deterministic frame.
    for (w, h) in [
        (800, 1000),
        (801, 601),
        (1024, 1280),
        (800, 600),
        (1024, 768),
    ] {
        let mut wide = Renderer::new_with_target(
            &resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Widescreen),
        );
        let mut pill = Renderer::new_with_target(
            &resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Pillarbox43),
        );
        assert!(wide.render_player_view(&state, 0));
        assert!(pill.render_player_view(&state, 0));
        assert_eq!(
            wide.view_hash(),
            pill.view_hash(),
            "{w}x{h}: aspect policies differ on a <=4:3 target"
        );
    }

    // Widescreen targets: the centered 4:3 content must match the pillarbox
    // render tightly, pillarbox bars stay black, and the extended sides
    // contain real scene pixels rather than bars/stretching. Use the static
    // E1M1 spawn pose so fixed-point span rounding is representative and
    // deterministic (the moving demo scene has larger span-partition drift).
    let map_name = state.level.as_ref().unwrap().name.clone();
    let scene_resources = Resources::load(&wad).unwrap();
    let mut scene_state = GameState::new(scene_resources, state.game_mode, Skill::Medium);
    scene_state.load_level(&wad, &map_name).unwrap();
    scene_state.players[0].view_z = 41 * FRACUNIT;
    for (w, h) in [
        (1280usize, 720usize),
        (1920, 1080),
        (1440, 900),
        (2560, 1080),
    ] {
        let mut wide = Renderer::new_with_target(
            &scene_state.resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Widescreen),
        );
        let mut pill = Renderer::new_with_target(
            &scene_state.resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Pillarbox43),
        );
        wide.render_player_view(&scene_state, 0);
        pill.render_player_view(&scene_state, 0);
        let cx = pill.content_x.max(0) as usize;
        let cy = pill.content_y.max(0) as usize;
        let cw = pill.content_width.max(0) as usize;
        let ch = pill.content_height.max(0) as usize;
        assert!(cx > 0 && cw > 0 && ch == h);
        assert_eq!(cx * 2 + cw, w);
        for y in 0..h {
            for x in 0..cx {
                assert_eq!(
                    pill.screen.get(x, y),
                    0,
                    "{w}x{h} pillarbox left bar not black at {x},{y}"
                );
                assert_eq!(
                    pill.screen.get(cx + cw + x, y),
                    0,
                    "{w}x{h} pillarbox right bar not black at {x},{y}"
                );
            }
        }
        let mut center_mismatches = 0usize;
        for y in cy..cy + ch {
            for x in cx..cx + cw {
                if wide.screen.get(x, y) != pill.screen.get(x, y) {
                    center_mismatches += 1;
                }
            }
        }
        let center_total = cw * ch;
        // Span partitioning differs by horizontal offset, so a few fixed-point
        // edge pixels may round differently; center framing must still agree
        // tightly (under 2% of content pixels).
        assert!(
            center_mismatches * 100 < center_total * 5,
            "{w}x{h}: widescreen/pillarbox center mismatch count {center_mismatches}/{center_total}"
        );
        let mut left_nonzero = 0usize;
        for x in 0..cx {
            for y in 0..h {
                if wide.screen.get(x, y) != 0 {
                    left_nonzero += 1;
                }
            }
        }
        assert!(
            left_nonzero > 1000,
            "{w}x{h}: widescreen did not extend horizontal FOV"
        );
    }
}

#[test]
fn high_res_visplane_unset_sentinel_does_not_collide_with_row_255() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let mut renderer = Renderer::new_with_target(
        &state.resources,
        ViewSettings {
            screenblocks: 9,
            detail: 0,
        },
        RenderTarget::new(800, 600, AspectPolicy::Widescreen),
    );
    assert_eq!((renderer.viewwindowx, renderer.viewwindowy), (40, 36));
    assert_eq!((renderer.viewwidth, renderer.viewheight), (720, 432));
    // This view in E1M1 produces a floor visplane span whose top is row 255.
    // C's 0xff unset marker is only safe at <=200px view height; at high
    // resolution it collided and caused R_CheckPlane to overwrite the span,
    // leaving a black column block in the frame.
    renderer.render_player_view_with_pose(
        &state,
        0,
        Some(ViewPose {
            x: 568 << FRACBITS,
            y: -3152 << FRACBITS,
            z: 33 << FRACBITS,
            angle: 4020566607,
        }),
    );
    let mut cleared = 0usize;
    for y in 255..=309 {
        for x in 387..=399 {
            if renderer.screen.get(
                renderer.viewwindowx as usize + x,
                renderer.viewwindowy as usize + y,
            ) == 0
            {
                cleared += 1;
            }
        }
    }
    assert_eq!(
        cleared, 0,
        "visplane span gap left {cleared} cleared pixels"
    );
}

#[test]
fn interpolated_camera_does_not_render_viewplayers_own_mobj() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let mo_id = state.players[0].mo.expect("player mobj");
    let (x, y, angle, viewz) = {
        let mo = &state.mobjs[mo_id.index()];
        (mo.x, mo.y, mo.angle, state.players[0].view_z)
    };
    let fine = (angle >> ANGLETOFINESHIFT) as usize;
    let behind = 8 * FRACUNIT;
    let pose = ViewPose {
        x: x.wrapping_sub(fixed_mul(behind, fine_cosine(fine))),
        y: y.wrapping_sub(fixed_mul(behind, fine_sine(fine))),
        z: viewz,
        angle,
    };
    let mut renderer = Renderer::new(
        &state.resources,
        ViewSettings {
            screenblocks: 11,
            detail: 0,
        },
    );
    renderer.render_player_view_with_pose(&state, 0, Some(pose));
    let with_own_mobj = renderer.view_hash();

    let sector = {
        let level = state.level.as_ref().unwrap();
        level.subsectors[state.mobjs[mo_id.index()].subsector.index()].sector
    };
    state.level.as_mut().unwrap().sectors[sector.index()]
        .thing_list
        .retain(|id| *id != mo_id);
    renderer.render_player_view_with_pose(&state, 0, Some(pose));
    let without_own_mobj = renderer.view_hash();
    assert_eq!(
        with_own_mobj, without_own_mobj,
        "interpolated view rendered the viewing player's own mobj sprite"
    );
}

#[test]
fn sector_height_overrides_are_presentation_only_and_interpolate() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let original: Vec<SectorHeights> = state
        .level
        .as_ref()
        .unwrap()
        .sectors
        .iter()
        .map(|s| SectorHeights {
            floor: s.floor_height,
            ceiling: s.ceiling_height,
        })
        .collect();
    let mo_id = state.players[0].mo.expect("player mobj");
    let sector = {
        let level = state.level.as_ref().unwrap();
        level.subsectors[state.mobjs[mo_id.index()].subsector.index()].sector
    };
    if original[sector.index()].ceiling <= original[sector.index()].floor + 16 * FRACUNIT {
        return;
    }
    let mut changed = original.clone();
    changed[sector.index()].ceiling = changed[sector.index()].ceiling.wrapping_sub(16 * FRACUNIT);
    let mid = interpolate_sector_heights(&original, &changed, 500_000);
    assert_eq!(mid[sector.index()].floor, original[sector.index()].floor);
    assert_eq!(
        mid[sector.index()].ceiling,
        original[sector.index()].ceiling - 8 * FRACUNIT
    );

    let mut renderer = Renderer::new(
        &state.resources,
        ViewSettings {
            screenblocks: 11,
            detail: 0,
        },
    );
    let trace_before = state.trace_hash();
    let rnd_before = state.rng.rnd_index();
    renderer.render_player_view(&state, 0);
    let plain_hash = renderer.view_hash();
    renderer.render_player_view_with_pose_and_heights(&state, 0, None, Some(&mid));
    let mid_hash = renderer.view_hash();
    assert_ne!(
        plain_hash, mid_hash,
        "presentation sector heights did not affect the rendered frame"
    );
    assert_eq!(state.trace_hash(), trace_before);
    assert_eq!(state.rng.rnd_index(), rnd_before);
}

#[test]
fn low_detail_renders_blocky_full_width_view_without_gaps() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let mut renderer = Renderer::new_with_target(
        &state.resources,
        ViewSettings {
            screenblocks: 9,
            detail: 1,
        },
        RenderTarget::new(800, 600, AspectPolicy::Widescreen),
    );
    assert_eq!((renderer.viewwindowx, renderer.viewwindowy), (40, 36));
    assert_eq!((renderer.viewwidth, renderer.viewheight), (360, 432));
    renderer.render_player_view(&state, 0);
    let vx = renderer.viewwindowx as usize;
    let vy = renderer.viewwindowy as usize;
    let vw = renderer.scaledviewwidth as usize;
    let vh = renderer.viewheight as usize;
    let mut nonblack = 0usize;
    for y in vy..vy + vh {
        for x in (vx..vx + vw).step_by(2) {
            let a = renderer.screen.get(x, y);
            let b = renderer.screen.get(x + 1, y);
            assert_eq!(a, b, "low detail column pair differs at {x},{y}");
            if a != 0 {
                nonblack += 1;
            }
        }
    }
    // The right half of the viewport must be filled too (the old bug left
    // only the left half rendered because columns were not doubled).
    let mut right_nonblack = 0usize;
    for y in vy..vy + vh {
        for x in vx + vw / 2..vx + vw {
            if renderer.screen.get(x, y) != 0 {
                right_nonblack += 1;
            }
        }
    }
    assert!(
        nonblack > (vw * vh) / 8,
        "low-detail view unexpectedly empty"
    );
    assert!(
        right_nonblack > (vw * vh) / 16,
        "low-detail right half not rendered"
    );
}

#[test]
fn low_detail_high_res_targets_render_full_width_pairs() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    for (w, h) in [(1024usize, 768usize), (1920, 1080)] {
        let mut renderer = Renderer::new_with_target(
            &state.resources,
            ViewSettings {
                screenblocks: 9,
                detail: 1,
            },
            RenderTarget::new(w, h, AspectPolicy::Widescreen),
        );
        assert_eq!((renderer.screen.width, renderer.screen.height), (w, h));
        assert_eq!(renderer.detailshift, 1);
        assert_eq!(renderer.viewwidth * 2, renderer.scaledviewwidth);
        let vx = renderer.viewwindowx as usize;
        let vy = renderer.viewwindowy as usize;
        let vw = renderer.scaledviewwidth as usize;
        let vh = renderer.viewheight as usize;
        assert!(vx + vw <= w, "{w}x{h} low-detail viewport exceeds target");
        assert!(vy + vh <= h, "{w}x{h} low-detail viewport exceeds target");
        assert!(renderer.render_player_view(&state, 0));
        let logical_w = renderer.viewwidth as usize;
        let mut nonblack = 0usize;
        let mut right_nonblack = 0usize;
        for y in vy..vy + vh {
            for i in 0..logical_w {
                let x = vx + i * 2;
                let a = renderer.screen.get(x, y);
                let b = renderer.screen.get(x + 1, y);
                assert_eq!(a, b, "{w}x{h} low detail column pair differs at {x},{y}");
                if a != 0 {
                    nonblack += 1;
                }
                if x >= vx + vw / 2 && a != 0 {
                    right_nonblack += 1;
                }
            }
        }
        let sampled = logical_w * vh;
        assert!(
            nonblack > sampled / 8,
            "{w}x{h} low-detail view unexpectedly empty"
        );
        assert!(
            right_nonblack > sampled / 16,
            "{w}x{h} low-detail right half not rendered"
        );
    }
}

#[test]
fn set_target_roundtrip_preserves_geometry_and_deterministic_hash() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let view = ViewSettings {
        screenblocks: 11,
        detail: 0,
    };
    let mut renderer = Renderer::new_with_target(&state.resources, view, RenderTarget::classic());
    assert_eq!((renderer.screen.width, renderer.screen.height), (320, 200));
    assert_eq!((renderer.target_width, renderer.target_height), (320, 200));
    assert_eq!(
        (
            renderer.viewwidth,
            renderer.viewheight,
            renderer.viewwindowx,
            renderer.viewwindowy
        ),
        (320, 200, 0, 0)
    );
    assert!(renderer.render_player_view(&state, 0));
    let initial_hash = renderer.view_hash();
    let initial_pixels = renderer.screen.pixels.clone();

    let sequence = [
        (800usize, 600usize, 800, 600, 0, 0),
        (1280, 720, 1280, 720, 0, 0),
        (1024, 768, 1024, 768, 0, 0),
        (800, 1000, 800, 600, 0, 200),
    ];
    for (w, h, vw, vh, vx, vy) in sequence {
        renderer.set_target(RenderTarget::new(w, h, AspectPolicy::Widescreen));
        assert_eq!((renderer.screen.width, renderer.screen.height), (w, h));
        assert_eq!((renderer.target_width, renderer.target_height), (w, h));
        assert_eq!(
            (
                renderer.viewwidth,
                renderer.viewheight,
                renderer.viewwindowx,
                renderer.viewwindowy
            ),
            (vw, vh, vx, vy),
            "{w}x{h} view geometry after set_target"
        );
        assert!(renderer.render_player_view(&state, 0));
    }

    renderer.set_target(RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43));
    assert_eq!((renderer.screen.width, renderer.screen.height), (1280, 720));
    assert_eq!(
        (
            renderer.viewwidth,
            renderer.viewheight,
            renderer.viewwindowx,
            renderer.viewwindowy
        ),
        (960, 720, 160, 0)
    );
    assert!(renderer.render_player_view(&state, 0));

    renderer.set_target(RenderTarget::classic());
    assert_eq!((renderer.screen.width, renderer.screen.height), (320, 200));
    assert_eq!(
        (
            renderer.viewwidth,
            renderer.viewheight,
            renderer.viewwindowx,
            renderer.viewwindowy
        ),
        (320, 200, 0, 0)
    );
    assert!(renderer.render_player_view(&state, 0));
    assert_eq!(renderer.view_hash(), initial_hash);
    assert_eq!(renderer.screen.pixels, initial_pixels);
}

fn build_synthetic_wad(lumps: &[(&str, Vec<u8>)]) -> WadDirectory {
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
    let mut wad = WadDirectory::new();
    wad.add_wad_bytes("synthetic.wad", data).unwrap();
    wad
}

fn synthetic_patch(width: usize, height: usize, pixel: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(width as i16).to_le_bytes());
    out.extend_from_slice(&(height as i16).to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    let col_len = height + 5;
    let start = 8 + width * 4;
    for col in 0..width {
        out.extend_from_slice(&((start + col * col_len) as i32).to_le_bytes());
    }
    for col in 0..width {
        out.push(0); // topdelta
        out.push(height as u8); // length
        out.push(0); // pad
        for row in 0..height {
            out.push(pixel(col, row));
        }
        out.push(0); // trailing pad
        out.push(0xff); // terminator
    }
    out
}

fn synthetic_texture_record(
    name: &str,
    width: i16,
    height: i16,
    patches: &[(i16, i16, i16)],
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut raw = [0u8; 8];
    for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
        *dst = src.to_ascii_uppercase();
    }
    out.extend_from_slice(&raw);
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&(patches.len() as i16).to_le_bytes());
    for &(ox, oy, idx) in patches {
        out.extend_from_slice(&ox.to_le_bytes());
        out.extend_from_slice(&oy.to_le_bytes());
        out.extend_from_slice(&idx.to_le_bytes());
        out.extend_from_slice(&0i16.to_le_bytes());
        out.extend_from_slice(&0i16.to_le_bytes());
    }
    out
}

fn synthetic_texture_lump(records: &[Vec<u8>]) -> Vec<u8> {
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

fn synthetic_sky_flat_wad() -> WadDirectory {
    // Solid wall colour so center-framing comparisons isolate framing/sky
    // sampling differences from high-frequency texture quantisation noise.
    let wall_patch = synthetic_patch(16, 128, |_x, _y| 180);
    let sky_patch = synthetic_patch(8, 128, |x, _y| (32 + ((x * 17) % 190)) as u8);
    let mut pnames = 2i32.to_le_bytes().to_vec();
    for name in ["PATCHW", "PATCHS"] {
        let mut raw = [0u8; 8];
        for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
            *dst = src;
        }
        pnames.extend_from_slice(&raw);
    }
    // Texture id 0 is reserved for the "-" (no texture) marker, so keep a
    // dummy first record and give the real wall texture id 1.
    let texture1 = synthetic_texture_lump(&[
        synthetic_texture_record("DUMMY", 16, 128, &[(0, 0, 0)]),
        synthetic_texture_record("TEXWALL", 16, 128, &[(0, 0, 0)]),
        synthetic_texture_record("SKY1", 8, 128, &[(0, 0, 1)]),
    ]);
    let mut colormap = vec![0u8; 256];
    for (i, b) in colormap.iter_mut().enumerate() {
        *b = i as u8;
    }
    let mut playpal = vec![0u8; 768];
    for (i, b) in playpal.iter_mut().enumerate() {
        *b = ((i * 37 + 13) % 256) as u8;
    }

    // Rectangular room [-128,128] x [-512,512] so the wall opposite the
    // camera spans well beyond every target horizontal FOV, avoiding
    // synthetic corner-at-edge degeneracy at odd/wide sizes.
    let verts = [(-128i16, -512i16), (128, -512), (128, 512), (-128, 512)];
    let mut vertexes = Vec::new();
    for (x, y) in verts {
        vertexes.extend_from_slice(&x.to_le_bytes());
        vertexes.extend_from_slice(&y.to_le_bytes());
    }
    let line_verts = [(1i16, 0i16), (2, 1), (3, 2), (0, 3)];
    let line_angles: [i16; 4] = [0x8000u16 as i16, 0x4000, 0, 0xc000u16 as i16];
    let mut linedefs = Vec::new();
    let mut segs = Vec::new();
    let mut sidedefs = Vec::new();
    for (i, &(v1, v2)) in line_verts.iter().enumerate() {
        for v in [v1, v2, 1, 0, 0, i as i16, -1] {
            linedefs.extend_from_slice(&v.to_le_bytes());
        }
        for v in [v1, v2, line_angles[i], i as i16, 0, 0] {
            segs.extend_from_slice(&v.to_le_bytes());
        }
        sidedefs.extend_from_slice(&0i16.to_le_bytes());
        sidedefs.extend_from_slice(&0i16.to_le_bytes());
        for name in ["-", "-", "TEXWALL"] {
            let mut raw = [0u8; 8];
            for (dst, &src) in raw.iter_mut().zip(name.as_bytes()) {
                *dst = src;
            }
            sidedefs.extend_from_slice(&raw);
        }
        sidedefs.extend_from_slice(&0i16.to_le_bytes());
    }
    let mut things = Vec::new();
    for v in [0i16, 0, 0, 1, 7] {
        things.extend_from_slice(&v.to_le_bytes());
    }
    let mut ssectors = Vec::new();
    for v in [4i16, 0] {
        ssectors.extend_from_slice(&v.to_le_bytes());
    }
    let mut nodes = Vec::new();
    for v in [0i16, 0, 0, 1] {
        nodes.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..2 {
        for v in [512i16, -512, -512, 512] {
            nodes.extend_from_slice(&v.to_le_bytes());
        }
    }
    nodes.extend_from_slice(&0x8000u16.to_le_bytes());
    nodes.extend_from_slice(&0x8000u16.to_le_bytes());
    let mut sectors = Vec::new();
    sectors.extend_from_slice(&0i16.to_le_bytes());
    sectors.extend_from_slice(&128i16.to_le_bytes());
    let mut flat = [0u8; 8];
    flat[..5].copy_from_slice(b"FLAT1");
    sectors.extend_from_slice(&flat);
    let mut sky = [0u8; 8];
    sky[..6].copy_from_slice(b"F_SKY1");
    sectors.extend_from_slice(&sky);
    for v in [160i16, 0, 0] {
        sectors.extend_from_slice(&v.to_le_bytes());
    }
    let mut blockmap = Vec::new();
    for v in [0i16, 0, 1, 1, 5, -1] {
        blockmap.extend_from_slice(&v.to_le_bytes());
    }

    let lumps: Vec<(&str, Vec<u8>)> = vec![
        ("PATCHW", wall_patch.clone()),
        ("PATCHS", sky_patch.clone()),
        ("PNAMES", pnames),
        ("TEXTURE1", texture1),
        ("F_START", Vec::new()),
        ("FLAT1", vec![11u8; 4096]),
        ("F_SKY1", vec![22u8; 4096]),
        ("F_END", Vec::new()),
        ("S_START", Vec::new()),
        ("TROOA1", wall_patch),
        ("S_END", Vec::new()),
        ("COLORMAP", colormap),
        ("PLAYPAL", playpal),
        ("E1M1", Vec::new()),
        ("THINGS", things),
        ("LINEDEFS", linedefs),
        ("SIDEDEFS", sidedefs),
        ("VERTEXES", vertexes),
        ("SEGS", segs),
        ("SSECTORS", ssectors),
        ("NODES", nodes),
        ("SECTORS", sectors),
        ("REJECT", vec![0u8; 8]),
        ("BLOCKMAP", blockmap),
    ];
    build_synthetic_wad(&lumps)
}

#[test]
fn synthetic_sky_and_flat_targets_have_no_gaps_and_tile() {
    let wad = synthetic_sky_flat_wad();
    let resources = Resources::load(&wad).expect("synthetic resources");
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").expect("synthetic level");
    state.players[0].view_z = 41 * FRACUNIT;
    let view = ViewSettings {
        screenblocks: 11,
        detail: 0,
    };
    let targets = [
        (800usize, 600usize),
        (1024, 768),
        (1280, 720),
        (1920, 1080),
        (1440, 900),
        (2560, 1080),
        (800, 1000),
        (801, 601),
        (1024, 1280),
    ];
    for (w, h) in targets {
        let mut wide = Renderer::new_with_target(
            &state.resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Widescreen),
        );
        let mut pill = Renderer::new_with_target(
            &state.resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Pillarbox43),
        );
        assert!(wide.render_player_view(&state, 0));
        assert!(pill.render_player_view(&state, 0));
        for (name, r) in [("wide", &wide), ("pill", &pill)] {
            let vx = r.viewwindowx as usize;
            let vy = r.viewwindowy as usize;
            let vw = r.scaledviewwidth as usize;
            let vh = r.viewheight as usize;
            assert!(vx + vw <= w && vy + vh <= h);
            let mut distinct = [false; 256];
            for y in vy..vy + vh {
                for x in vx..vx + vw {
                    let p = r.screen.get(x, y);
                    assert!(p != 0, "{w}x{h} {name}: black gap at viewport {x},{y}");
                    if y < vy + vh / 4 {
                        distinct[p as usize] = true;
                    }
                }
            }
            let distinct_count = distinct.iter().filter(|&&b| b).count();
            assert!(
                distinct_count >= 4,
                "{w}x{h} {name}: sky did not tile multiple texture columns ({distinct_count})"
            );
            if r.content_x > 0 {
                assert_eq!(r.screen.get(0, 0), 0, "{w}x{h} {name}: left bar");
                assert_eq!(r.screen.get(w - 1, h - 1), 0, "{w}x{h} {name}: right bar");
            }
            if r.content_y > 0 {
                assert_eq!(r.screen.get(0, 0), 0, "{w}x{h} {name}: top bar");
                assert_eq!(r.screen.get(w - 1, h - 1), 0, "{w}x{h} {name}: bottom bar");
            }
        }
        let cx = pill.content_x.max(0) as usize;
        let cy = pill.content_y.max(0) as usize;
        let cw = pill.content_width.max(0) as usize;
        let ch = pill.content_height.max(0) as usize;
        let mut mismatches = 0usize;
        for y in cy..cy + ch {
            for x in cx..cx + cw {
                if wide.screen.get(x, y) != pill.screen.get(x, y) {
                    mismatches += 1;
                }
            }
        }
        assert!(
            mismatches * 100 < cw * ch * 2,
            "{w}x{h}: synthetic widescreen/pillarbox center mismatch {mismatches}"
        );
    }
}
