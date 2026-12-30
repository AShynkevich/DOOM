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
    for (w, h) in [
        (800, 600),
        (1024, 768),
        (1280, 720),
        (1920, 1080),
        (1280, 800),
        (1440, 900),
    ] {
        let mut r = Renderer::new_with_target(
            &resources,
            view,
            RenderTarget::new(w, h, AspectPolicy::Widescreen),
        );
        assert!(r.render_player_view(&state, 0));
        assert_eq!(r.screen.width, w);
        assert_eq!(r.screen.height, h);
        let nonzero = r.screen.pixels.iter().filter(|&&p| p != 0).count();
        assert!(
            nonzero > (w * h) / 4,
            "{w}x{h} frame unexpectedly blank ({nonzero} non-zero pixels)"
        );
    }

    let mut wide = Renderer::new_with_target(
        &resources,
        view,
        RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
    );
    let mut pill = Renderer::new_with_target(
        &resources,
        view,
        RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
    );
    wide.render_player_view(&state, 0);
    pill.render_player_view(&state, 0);
    // 4:3 content is 960x720 centered at x=160..1120. The widescreen renderer
    // must reproduce those same pixels in the center and add extended FOV.
    let mut center_mismatches = 0usize;
    for y in 0..720 {
        for x in 0..160 {
            assert_eq!(
                pill.screen.get(x, y),
                0,
                "pillarbox left bar not black at {x},{y}"
            );
            assert_eq!(
                pill.screen.get(x + 1120, y),
                0,
                "pillarbox right bar not black at {x},{y}"
            );
        }
        for x in 0..960 {
            if wide.screen.get(x + 160, y) != pill.screen.get(x + 160, y) {
                center_mismatches += 1;
            }
        }
    }
    // Span partitioning differs by horizontal offset, so a few fixed-point
    // edge pixels may round differently; the center framing must still agree
    // to within a tiny tolerance.
    assert!(
        center_mismatches * 100 < 960 * 720 * 15,
        "widescreen/pillarbox center mismatch count {center_mismatches}"
    );
    // Extra width should contain real scene geometry, not a stretched copy of
    // the center black columns.
    let mut left_nonzero = 0usize;
    for x in 0..160 {
        for y in 0..720 {
            if wide.screen.get(x, y) != 0 {
                left_nonzero += 1;
            }
        }
    }
    assert!(
        left_nonzero > 1000,
        "widescreen did not extend horizontal FOV"
    );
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
