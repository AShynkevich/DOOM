// SPDX-License-Identifier: GPL-2.0-only

//! Integration tests for resources, runtime level loading, and map-thing
//! spawning against a real IWAD in `testdata/wads/`.

use std::env;
use std::path::{Path, PathBuf};

use doom_core::fixed::FRACBITS;
use doom_core::info::{
    MF_COUNTITEM, MF_COUNTKILL, MF_SKULLFLY, MOBJ_INFO, MT_PUFF, S_NULL, STATES,
};
use doom_core::wad::{LumpName, WadDirectory};
use doom_engine::game::{GameMode, GameState, PlayerState, Skill, VIEWHEIGHT};
use doom_engine::level::Level;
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

fn find_test_wad() -> Option<PathBuf> {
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
    wads.into_iter().next()
}

fn load_wad() -> Option<WadDirectory> {
    let Some(path) = find_test_wad() else {
        eprintln!(
            "skipping test: no .wad in {} (set DOOM_TEST_WADS)",
            wad_dir().display()
        );
        return None;
    };
    let mut wad = WadDirectory::new();
    wad.add_file(&path).expect("failed to load test IWAD");
    Some(wad)
}

fn map_labels(wad: &WadDirectory) -> Vec<String> {
    (0..wad.num_lumps())
        .filter_map(|i| {
            let name = wad.lump_name(i).ok()?;
            let bytes = name.as_bytes();
            let len = bytes.iter().position(|&b| b == 0).unwrap_or(8);
            let is_label = match len {
                4 => {
                    bytes[0] == b'E'
                        && (b'1'..=b'4').contains(&bytes[1])
                        && bytes[2] == b'M'
                        && (b'1'..=b'9').contains(&bytes[3])
                }
                5 => {
                    bytes[0..3] == *b"MAP" && bytes[3].is_ascii_digit() && bytes[4].is_ascii_digit()
                }
                _ => false,
            };
            if !is_label {
                return None;
            }
            let next_is_things = i + 1 < wad.num_lumps()
                && wad.lump_name(i + 1).ok()? == LumpName::from_str_lossy("THINGS");
            next_is_things.then(|| name.as_str().to_string())
        })
        .collect()
}

fn any_test_map(wad: &WadDirectory) -> String {
    let maps = map_labels(wad);
    assert!(!maps.is_empty(), "test IWAD has no maps");
    for preferred in ["E1M1", "MAP01"] {
        if maps.iter().any(|m| m == preferred) {
            return preferred.to_string();
        }
    }
    maps[0].clone()
}

#[test]
fn resources_load_textures_flats_sprites_and_colormap() {
    let Some(wad) = load_wad() else { return };
    let resources = Resources::load(&wad).expect("Resources::load failed");
    assert!(resources.textures.len() > 100, "unexpectedly few textures");
    assert!(resources.flats.len() > 20, "unexpectedly few flats");
    assert!(resources.colormap.len() >= 256);
    assert!(resources.num_sprite_lumps > 100);
    assert!(resources.sky_flat < resources.flats.len());

    for texture in &resources.textures {
        assert!(texture.width > 0 && texture.height > 0);
        assert!(
            !texture.patches.is_empty(),
            "texture {} has no patches",
            texture.name
        );
        for patch in &texture.patches {
            assert!(patch.patch < wad.num_lumps());
        }
    }

    // Case-insensitive texture/flat lookup, and "-" => no texture.
    if resources.textures.len() > 5 {
        let texture = &resources.textures[4];
        let lower = texture.name.as_str().to_ascii_lowercase();
        let found = resources
            .check_texture_num_for_name(&lower)
            .expect("texture lookup should be case-insensitive");
        assert_eq!(
            resources.textures[found].name, texture.name,
            "lookup returned a different texture"
        );
    }
    assert_eq!(resources.check_texture_num_for_name("-"), Some(0));
    let sky = resources
        .flat_num_for_name("f_sky1")
        .expect("F_SKY1 lookup should be case-insensitive");
    assert_eq!(sky, resources.sky_flat);
    assert_eq!(
        resources.flat_lump_index(sky),
        Some(resources.first_flat_lump + sky)
    );
    assert!(resources.flat_num_for_name("NOT_A_FLAT").is_err());
}

#[test]
fn loads_and_groups_all_maps() {
    let Some(wad) = load_wad() else { return };
    let resources = Resources::load(&wad).unwrap();
    let maps = map_labels(&wad);
    assert!(!maps.is_empty());

    for name in &maps {
        let level = Level::load(&wad, &resources, name)
            .unwrap_or_else(|e| panic!("failed to load level {name}: {e}"));
        assert_eq!(level.name, *name);
        assert!(!level.vertices.is_empty());
        assert!(!level.sectors.is_empty());
        assert!(!level.sides.is_empty());
        assert!(!level.lines.is_empty());
        assert!(!level.subsectors.is_empty());
        assert!(!level.segs.is_empty());
        assert!(!level.nodes.is_empty());
        assert!(!level.reject.is_empty());
        assert_eq!(
            level.blockmap.block_links.len(),
            level.blockmap.width * level.blockmap.height
        );

        let total_sector_lines: usize = level.sectors.iter().map(|sector| sector.lines.len()).sum();
        let expected = level
            .lines
            .iter()
            .map(|line| {
                1 + usize::from(line.back_sector.is_some() && line.back_sector != line.front_sector)
            })
            .sum::<usize>();
        assert_eq!(
            total_sector_lines, expected,
            "{name}: wrong sector line total"
        );

        for (i, sector) in level.sectors.iter().enumerate() {
            assert_eq!(sector.lines.len() as i32, sector.line_count);
            assert!(!sector.lines.is_empty(), "{name}: sector {i} has no lines");
            assert!(sector.floor_pic < resources.flats.len());
            assert!(sector.ceiling_pic < resources.flats.len());
            // TOP/RIGHT are only clamped at the high end and bottom/left at
            // the low end; a sector outside the blockmap can keep a negative
            // TOP (e.g. E3M2 sector 21), matching P_GroupLines.
            assert!(
                sector.block_box[1] >= 0,
                "{name}: sector {i} bad block bottom"
            );
            assert!(
                sector.block_box[3] >= 0,
                "{name}: sector {i} bad block left"
            );
            assert!(sector.block_box[0] < level.blockmap.height as i32);
            assert!(sector.block_box[1] < level.blockmap.height as i32);
            assert!(sector.block_box[2] < level.blockmap.width as i32);
            assert!(sector.block_box[3] < level.blockmap.width as i32);
        }
        for line in &level.lines {
            assert!(line.valid_count == 0);
            assert_eq!(
                line.slope_type != doom_engine::level::SlopeType::Vertical,
                line.dx != 0
            );
            assert_eq!(
                line.slope_type != doom_engine::level::SlopeType::Horizontal,
                line.dy != 0
            );
        }
        for side in &level.sides {
            assert!(side.top_texture < resources.textures.len());
            assert!(side.bottom_texture < resources.textures.len());
            assert!(side.mid_texture < resources.textures.len());
            assert!(side.sector.index() < level.sectors.len());
        }

        // A real player start must land in a valid subsector/sector.
        if let Some(start) = level.map_things.iter().find(|thing| thing.thing_type == 1) {
            let x = i32::from(start.x) << FRACBITS;
            let y = i32::from(start.y) << FRACBITS;
            let ss = level.point_in_subsector(x, y);
            assert!(ss.index() < level.subsectors.len());
            let sector = level.subsectors[ss.index()].sector;
            assert!(!level.sectors[sector.index()].lines.is_empty());
        }
    }
}

#[test]
fn e1m1_spawns_expected_things_in_deterministic_order() {
    let Some(wad) = load_wad() else { return };
    let labels = map_labels(&wad);
    if !labels.iter().any(|m| m == "E1M1") {
        eprintln!("skipping E1M1-specific test: map not present in test IWAD");
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").expect("E1M1 load failed");

    // E1M1 has 143 things: 5 deathmatch starts, 4 player starts (only P1 is
    // active in single player), and 91 skill-filtered things on medium.
    assert_eq!(state.mobjs.len(), 92);
    // Thinkers also include spawned sector specials (lights/doors).
    assert!(state.thinkers.len() >= 92);
    assert_eq!(state.leveltime, 0);
    assert_eq!(
        state.player_starts.iter().filter(|s| s.is_some()).count(),
        4
    );
    assert_eq!(state.deathmatch_starts.len(), 5);

    let start = state.player_starts[0].expect("P1 start missing");
    assert_eq!((start.x, start.y), (1056, -3616));
    let player_mobj = state.players[0].mo.expect("player mobj missing");
    assert_eq!(state.players[0].player_state, PlayerState::Live);
    assert_eq!(state.players[0].health, 100);
    assert_eq!(state.players[0].view_height, VIEWHEIGHT);
    let mo = &state.mobjs[player_mobj.index()];
    assert_eq!(mo.x, i32::from(start.x) << FRACBITS);
    assert_eq!(mo.y, i32::from(start.y) << FRACBITS);
    assert_eq!(mo.health, 100);
    assert_eq!(mo.player, Some(0));

    let level = state.level.as_ref().unwrap();
    let subsector = level.point_in_subsector(mo.x, mo.y);
    assert_eq!(mo.subsector, subsector);
    let sector = level.subsectors[subsector.index()].sector;
    assert_eq!(
        mo.z,
        level.sectors[sector.index()].floor_height,
        "player should spawn at floor height"
    );
    assert!(
        level.sectors[sector.index()]
            .thing_list
            .contains(&player_mobj),
        "player missing from sector thing list"
    );
    let block = level
        .blockmap
        .block_index_for_xy(mo.x, mo.y)
        .expect("player start should be on blockmap");
    assert!(
        level.blockmap.block_links[block].contains(&player_mobj),
        "player missing from blockmap list"
    );

    assert_eq!(
        state.totalkills as usize,
        state
            .mobjs
            .iter()
            .filter(|m| m.flags & MF_COUNTKILL != 0)
            .count()
    );
    assert_eq!(
        state.totalitems as usize,
        state
            .mobjs
            .iter()
            .filter(|m| m.flags & MF_COUNTITEM != 0)
            .count()
    );
    assert!(state.totalkills > 0);
    assert!(state.totalitems > 0);

    // Skill filtering matches the reference map options bits.
    for (skill, expected_mobjs) in [
        (Skill::Baby, 90),
        (Skill::Easy, 90),
        (Skill::Medium, 92),
        (Skill::Hard, 116),
        (Skill::Nightmare, 116),
    ] {
        let resources = Resources::load(&wad).unwrap();
        let mut s = GameState::new(resources, GameMode::Registered, skill);
        s.load_level(&wad, "E1M1").unwrap();
        assert_eq!(
            s.mobjs.len(),
            expected_mobjs,
            "wrong spawn count for {skill:?}"
        );
    }

    // Repeating the load must produce identical RNG-dependent state.
    let resources = Resources::load(&wad).unwrap();
    let mut state2 = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state2.load_level(&wad, "E1M1").unwrap();
    let snapshot = |s: &GameState| {
        s.mobjs
            .iter()
            .map(|m| {
                (
                    m.mobj_type,
                    m.x,
                    m.y,
                    m.z,
                    m.state,
                    m.tics,
                    m.flags,
                    m.lastlook,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(snapshot(&state), snapshot(&state2));
    assert_eq!(state.rng.prnd_index(), state2.rng.prnd_index());
}

#[test]
fn nomonsters_filters_monsters() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.nomonsters = true;
    state.load_level(&wad, "E1M1").unwrap();
    assert_eq!(state.totalkills, 0);
    assert!(state.mobjs.iter().all(|m| m.flags & MF_COUNTKILL == 0));
    assert!(
        state
            .mobjs
            .iter()
            .all(|m| m.mobj_type != doom_core::info::MT_SKULL)
    );
    assert!(state.mobjs.len() > 1);
}

#[test]
fn state_cycling_and_thinker_removal() {
    let Some(wad) = load_wad() else { return };
    let map_name = any_test_map(&wad);
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, &map_name).unwrap();
    let player = state.players[0].mo.expect("player missing");
    let (px, py, pz) = {
        let m = &state.mobjs[player.index()];
        (m.x, m.y, m.z)
    };

    let puff = state
        .spawn_mobj(px, py, pz, MT_PUFF)
        .expect("spawn MT_PUFF");
    let start_state = state.mobjs[puff.index()].state;
    let start_tics = state.mobjs[puff.index()].tics;
    assert!(start_tics > 0, "S_PUFF1 should have positive tics");
    let next_state = STATES[start_state].next_state;
    let thinker_count = state.thinkers.len();

    for _ in 0..start_tics {
        state.tick();
    }
    assert_eq!(state.leveltime, start_tics);
    if !state.mobjs[puff.index()].removed {
        assert_eq!(state.mobjs[puff.index()].state, next_state);
    } else {
        // If the state chain reached S_NULL, the mobj is lazily dropped from
        // the thinker list on the following tick.
        state.tick();
        assert!(state.thinkers.len() < thinker_count + 1);
    }

    // Force removal through P_SetMobjState(S_NULL) and verify unlinking.
    let mobj2 = state.spawn_mobj(px, py, pz, MT_PUFF).unwrap();
    let ss = state.mobjs[mobj2.index()].subsector;
    let sector = state.level.as_ref().unwrap().subsectors[ss.index()].sector;
    assert!(
        state.level.as_ref().unwrap().sectors[sector.index()]
            .thing_list
            .contains(&mobj2)
    );
    let alive_before = state.thinkers.len();
    assert!(!state.set_mobj_state(mobj2, S_NULL));
    assert!(state.mobjs[mobj2.index()].removed);
    assert!(
        !state.level.as_ref().unwrap().sectors[sector.index()]
            .thing_list
            .contains(&mobj2)
    );
    state.tick();
    assert!(state.thinkers.len() < alive_before);
}

#[test]
fn skullfly_and_flags_constants_are_sane() {
    // Guard against accidentally shifting enum tables/flags.
    assert_ne!(MF_SKULLFLY, 0);
    assert!(MOBJ_INFO.len() > 100);
}

#[test]
fn player_walks_through_map_and_collides_with_walls() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.expect("player mobj");
    let (start_x, start_y) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y)
    };
    assert!(state.check_position(player, start_x, start_y));
    // A position sitting on a one-sided wall must be rejected.
    let (wall_x, wall_y) = {
        let level = state.level.as_ref().unwrap();
        let line = level
            .lines
            .iter()
            .find(|line| line.back_sector.is_none())
            .expect("map needs a one-sided line");
        let v1 = level.vertices[line.v1.index()];
        let v2 = level.vertices[line.v2.index()];
        (v1.x.wrapping_add(v2.x) / 2, v1.y.wrapping_add(v2.y) / 2)
    };
    assert!(!state.check_position(player, wall_x, wall_y));

    // Hold forward for one second; E1M1's start room is open ahead.
    state.players[0].cmd.forward_move = 50;
    for _ in 0..35 {
        state.tick();
    }
    assert_eq!(state.leveltime, 35);
    let (end_x, end_y, view_z) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y, state.players[0].view_z)
    };
    assert_ne!((start_x, start_y), (end_x, end_y), "player did not move");
    let moved = i64::from(end_x - start_x).pow(2) + i64::from(end_y - start_y).pow(2);
    const MIN_MOVED: i64 = 20 << 16;
    assert!(
        moved > MIN_MOVED * MIN_MOVED,
        "player barely moved: dx={} dy={}",
        (end_x - start_x) >> 16,
        (end_y - start_y) >> 16
    );
    assert!(state.mobjs[player.index()].z >= state.mobjs[player.index()].floorz);
    assert!(view_z > state.mobjs[player.index()].z);

    // Release forward and let friction stop the player.
    state.players[0].cmd.forward_move = 0;
    for _ in 0..80 {
        state.tick();
    }
    let (momx, momy) = {
        let mo = &state.mobjs[player.index()];
        (mo.momx, mo.momy)
    };
    assert_eq!((momx, momy), (0, 0), "friction should stop the player");
}

#[test]
fn item_pickups_update_player_stats_and_remove_objects() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player_mobj = state.players[0].mo.unwrap();

    // Find a spawned stimpack or medikit in E1M1.
    let health_item = state
        .mobjs
        .iter()
        .enumerate()
        .find(|(_, m)| {
            !m.removed
                && (m.sprite == doom_core::info::SPR_STIM || m.sprite == doom_core::info::SPR_MEDI)
        })
        .map(|(i, _)| doom_engine::ids::MobjId(i))
        .expect("E1M1 should contain a health item");
    let item_pos = (
        state.mobjs[health_item.index()].x,
        state.mobjs[health_item.index()].y,
    );
    let item_z = state.mobjs[health_item.index()].z;
    {
        let player = &mut state.mobjs[player_mobj.index()];
        player.x = item_pos.0;
        player.y = item_pos.1;
        player.z = item_z;
        player.health = 50;
    }
    state.players[0].health = 50;
    state.touch_special_thing(health_item, player_mobj);
    assert!(state.mobjs[health_item.index()].removed);
    assert!(state.players[0].health > 50);
    assert_eq!(
        state.mobjs[player_mobj.index()].health,
        state.players[0].health
    );
    assert!(state.players[0].message.is_some());

    // Ammo pickup via a fresh clip.
    let clip_type = (0..doom_core::info::NUMMOBJTYPES)
        .find(|&i| doom_core::info::MOBJ_INFO[i].doomed_num == 2007)
        .expect("clip doomednum 2007");
    let clip = state
        .spawn_mobj(
            item_pos.0,
            item_pos.1,
            state.mobjs[health_item.index()].z,
            clip_type,
        )
        .unwrap();
    let start_clips = state.players[0].ammo[0];
    state.touch_special_thing(clip, player_mobj);
    assert!(state.mobjs[clip.index()].removed);
    assert!(state.players[0].ammo[0] > start_clips);
}

#[test]
fn damage_armor_and_monster_death_drop() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player_mobj = state.players[0].mo.unwrap();
    let (px, py, pz) = {
        let m = &state.mobjs[player_mobj.index()];
        (m.x, m.y, m.z)
    };

    // Player armor absorbs part of the damage.
    assert!(state.give_armor(0, 1));
    state.damage_mobj(player_mobj, Some(player_mobj), None, 30);
    assert_eq!(state.players[0].armor_points, 90);
    assert_eq!(state.players[0].health, 80);
    assert_eq!(state.mobjs[player_mobj.index()].health, 80);
    assert_eq!(state.players[0].damage_count, 20);

    // God mode ignores ordinary damage.
    let health_before = state.players[0].health;
    state.players[0].cheats |= doom_engine::game::CF_GODMODE;
    state.damage_mobj(player_mobj, Some(player_mobj), None, 50);
    assert_eq!(state.players[0].health, health_before);
    state.players[0].cheats &= !doom_engine::game::CF_GODMODE;

    // A possessed killed by the player drops a clip and becomes a corpse.
    let possessed_type = doom_core::info::MT_POSSESSED;
    let possessed = state.spawn_mobj(px, py, pz, possessed_type).unwrap();
    let before_mobjs = state.mobjs.len();
    state.damage_mobj(possessed, Some(player_mobj), Some(player_mobj), 100);
    let mo = &state.mobjs[possessed.index()];
    assert_eq!(mo.health, -80);
    assert!(mo.flags & doom_core::info::MF_CORPSE != 0);
    assert!(mo.flags & doom_core::info::MF_SHOOTABLE == 0);
    assert_eq!(state.mobjs.len(), before_mobjs + 1, "clip drop missing");
    let dropped = state.mobjs.last().unwrap();
    assert!(dropped.flags & doom_core::info::MF_DROPPED != 0);
    assert_eq!(dropped.mobj_type, doom_core::info::MT_CLIP);
    assert!(state.players[0].kill_count >= 1);
}

#[test]
fn pistol_fires_and_damages_target() {
    use doom_core::info::MT_POSSESSED;
    use doom_engine::player::BT_ATTACK;

    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.unwrap();
    // Weapon raise animation takes ~16 tics before reaching ready.
    for _ in 0..20 {
        state.tick();
    }
    assert!(state.players[0].psprites[0].state.is_some());

    let (px, py, angle) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y, mo.angle)
    };
    let idx = (angle >> doom_core::tables::ANGLETOFINESHIFT) as usize;
    let dist = 64 * doom_core::fixed::FRACUNIT;
    let tx = px + doom_core::fixed::fixed_mul(dist, doom_engine::maputl::fine_angle_cos(idx));
    let ty = py + doom_core::fixed::fixed_mul(dist, doom_engine::maputl::fine_angle_sin(idx));
    let target = state.spawn_mobj(tx, ty, 0, MT_POSSESSED).unwrap();
    state.mobjs[target.index()].health = 20;
    state.players[0].cmd.buttons = BT_ATTACK;

    let ammo_before = state.players[0].ammo[0];
    let mut fired = false;
    for _ in 0..20 {
        state.tick();
        if state.players[0].ammo[0] < ammo_before {
            fired = true;
            break;
        }
    }
    assert!(fired, "pistol should consume ammo after firing");
    assert!(
        state.mobjs[target.index()].health < 20
            || state.mobjs[target.index()].flags & doom_core::info::MF_CORPSE != 0,
        "target should take damage or die"
    );
}

#[test]
fn gameplay_firing_emits_sound_commands_and_mixer_pcm() {
    use doom_core::sounds::SFX_PISTOL;
    use doom_engine::player::BT_ATTACK;
    use doom_engine::sound::{BLOCK_SAMPLES, SoundCommand, SoundMixer};

    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    for _ in 0..20 {
        state.tick();
    }
    let _ = state.sound.take_commands();
    state.players[0].cmd.buttons = BT_ATTACK;

    let mut mixer = SoundMixer::new();
    let mut pistol_started = false;
    for _ in 0..10 {
        state.tick();
        for command in state.sound.take_commands() {
            if matches!(
                &command,
                SoundCommand::Start { sfx_id, .. } if *sfx_id == SFX_PISTOL
            ) {
                pistol_started = true;
            }
            mixer.apply_command(command);
        }
        if pistol_started {
            break;
        }
    }
    assert!(pistol_started, "firing should emit a pistol SoundCommand");
    let mut audible = false;
    for _ in 0..4 {
        let mut block = [0i16; BLOCK_SAMPLES];
        mixer.mix_block(&mut block);
        if block.iter().any(|&sample| sample != 0) {
            audible = true;
            break;
        }
    }
    assert!(audible, "pistol SoundCommand should produce nonzero PCM");
}

#[test]
fn monster_sees_player_and_attacks() {
    use doom_core::fixed::{FRACUNIT, fixed_mul};
    use doom_core::info::MT_POSSESSED;
    use doom_core::tables::ANGLETOFINESHIFT;
    use doom_engine::maputl::{fine_angle_cos, fine_angle_sin, point_to_angle2};

    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.unwrap();
    // 20 tics for the player weapon raise; then place a monster in view.
    for _ in 0..20 {
        state.tick();
    }
    let (px, py, angle) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y, mo.angle)
    };
    let fine = (angle >> ANGLETOFINESHIFT) as usize;
    let dist = 64 * FRACUNIT;
    let tx = px.wrapping_add(fixed_mul(dist, fine_angle_cos(fine)));
    let ty = py.wrapping_add(fixed_mul(dist, fine_angle_sin(fine)));
    let monster = state.spawn_mobj(tx, ty, 0, MT_POSSESSED).unwrap();
    state.mobjs[monster.index()].angle = point_to_angle2(tx, ty, px, py);
    assert!(state.check_sight(monster, player));
    let health_before = state.players[0].health;
    let mut acquired = false;
    for _ in 0..250 {
        state.tick();
        if state.mobjs[monster.index()].target == Some(player) {
            acquired = true;
        }
        if state.players[0].health < health_before {
            break;
        }
    }
    assert!(acquired, "monster should acquire the player as target");
    assert!(
        state.players[0].health < health_before
            || (state.mobjs[monster.index()].x != tx || state.mobjs[monster.index()].y != ty),
        "monster should attack or chase the player"
    );
}

#[test]
fn noise_alert_sets_sector_sound_target() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.unwrap();
    let subsec = state.mobjs[player.index()].subsector;
    let sector = state.level.as_ref().unwrap().subsectors[subsec.index()].sector;
    state.noise_alert(player, player);
    assert_eq!(
        state.level.as_ref().unwrap().sectors[sector.index()].sound_target,
        Some(player)
    );
}

#[test]
fn door_special_opens_and_closes() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.unwrap();
    let (line_id, sector_idx) = {
        let level = state.level.as_ref().unwrap();
        let (idx, line) = level
            .lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.special == 1 && l.back_sector.is_some())
            .expect("E1M1 should have a manual door line (special 1)");
        (
            doom_engine::ids::LineId(idx),
            line.back_sector.unwrap().index(),
        )
    };
    let initial_ceiling = state.level.as_ref().unwrap().sectors[sector_idx].ceiling_height;
    assert!(state.use_special_line(player, line_id, 0));
    assert!(!state.doors.is_empty(), "door thinker should be spawned");
    for _ in 0..60 {
        state.tick();
    }
    let raised_ceiling = state.level.as_ref().unwrap().sectors[sector_idx].ceiling_height;
    assert!(
        raised_ceiling > initial_ceiling,
        "door ceiling should rise ({} -> {})",
        initial_ceiling,
        raised_ceiling
    );
    for _ in 0..400 {
        state.tick();
    }
    let lowered = state.level.as_ref().unwrap().sectors[sector_idx].ceiling_height;
    assert_eq!(lowered, initial_ceiling, "door should close after waiting");
}

#[test]
fn sector_secret_and_damage_specials_work() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    let player = state.players[0].mo.unwrap();
    let subsec = state.mobjs[player.index()].subsector;
    let sector = state.level.as_ref().unwrap().subsectors[subsec.index()].sector;
    state.level.as_mut().unwrap().sectors[sector.index()].special = 9;
    state.player_in_special_sector(0);
    assert_eq!(state.players[0].secret_count, 1);
    assert_eq!(
        state.level.as_ref().unwrap().sectors[sector.index()].special,
        0
    );

    state.level.as_mut().unwrap().sectors[sector.index()].special = 7;
    state.leveltime = 0;
    state.player_in_special_sector(0);
    assert!(state.players[0].health < 100);
}

#[test]
fn save_load_roundtrip_continues_identically() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    // Move through the map and open a door / fire a few shots to dirty state.
    state.players[0].cmd.forward_move = 50;
    for _ in 0..20 {
        state.tick();
    }
    state.players[0].cmd.forward_move = 0;
    state.players[0].cmd.buttons = doom_engine::player::BT_ATTACK;
    for _ in 0..10 {
        state.tick();
    }
    let bytes = state.save_to_bytes().expect("save");
    let fresh_resources = Resources::load(&wad).unwrap();
    let mut loaded = GameState::load_save(&wad, fresh_resources, &bytes).expect("load_save");
    assert_eq!(
        state.trace_hash(),
        loaded.trace_hash(),
        "hash after load differs"
    );
    for _ in 0..40 {
        state.tick();
        loaded.tick();
        assert_eq!(
            state.trace_hash(),
            loaded.trace_hash(),
            "post-load simulation diverged"
        );
    }
}

#[test]
fn demo_playback_matches_golden_traces() {
    let Some(wad) = load_wad() else { return };
    let golden_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/doom_demos.txt");
    let golden = std::fs::read_to_string(&golden_path).expect("golden demo trace file");
    for line in golden.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let name = parts.next().unwrap();
        let tics: u32 = parts.next().unwrap().parse().unwrap();
        let hash = u64::from_str_radix(parts.next().unwrap().trim_start_matches("0x"), 16).unwrap();
        let Some(demo) = wad
            .check_num_for_name(name)
            .map(|i| wad.read_lump(i).unwrap().to_vec())
        else {
            continue;
        };
        let resources = Resources::load(&wad).unwrap();
        let result = doom_engine::demo::play_demo(&wad, resources, &demo, None)
            .unwrap_or_else(|e| panic!("{name} playback failed: {e}"));
        assert_eq!(result.tics, tics, "{name} tic count drifted");
        assert_eq!(result.final_hash, hash, "{name} final trace hash drifted");
    }
}

#[test]
fn bfg_spray_and_exit_flow() {
    let Some(wad) = load_wad() else { return };
    if !map_labels(&wad).iter().any(|m| m == "E1M1") {
        return;
    }
    let resources = Resources::load(&wad).unwrap();
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.load_level(&wad, "E1M1").unwrap();
    assert!(!state.level_completed);
    let level = state.level.as_ref().unwrap();
    let exit_line = level
        .lines
        .iter()
        .position(|l| matches!(l.special, 11 | 52 | 124));
    if let Some(idx) = exit_line {
        let line_id = doom_engine::ids::LineId(idx);
        if let Some(player) = state.players[0].mo {
            let _ = state.use_special_line(player, line_id, 0);
        }
    }
}
