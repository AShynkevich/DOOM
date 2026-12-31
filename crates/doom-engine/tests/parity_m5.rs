// SPDX-License-Identifier: GPL-2.0-only

//! M5 parity regression tests for AI actions, spec specials, teleport,
//! fast/nightmare overrides, and RNG-level loading semantics.

use std::env;
use std::path::{Path, PathBuf};

use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed};
use doom_core::info::{
    Action, MF_COUNTKILL, MF_SHOOTABLE, MF_SOLID, MF_SPECIAL, MOBJ_INFO, MT_BABY, MT_BOSSTARGET,
    MT_BRUISER, MT_BRUISERSHOT, MT_CYBORG, MT_FATSO, MT_HEAD, MT_HEADSHOT, MT_KEEN, MT_KNIGHT,
    MT_PAIN, MT_ROCKET, MT_SERGEANT, MT_SHADOWS, MT_SMOKE, MT_SPAWNFIRE, MT_SPAWNSHOT,
    MT_TELEPORTMAN, MT_TFOG, MT_TROOP, MT_TROOPSHOT, MT_UNDEAD, MT_VILE, S_BRAINEXPLODE1,
    S_SARG_ATK1, S_SARG_PAIN, S_SARG_PAIN2, S_SARG_RUN1, STATES,
};
use doom_core::wad::WadDirectory;
use doom_engine::game::{GameMode, GameState, ONFLOORZ, PlayerState, Skill};
use doom_engine::ids::{FloorId, LineId, MobjId, SectorId};
use doom_engine::level::ML_TWOSIDED;
use doom_engine::resources::Resources;
use doom_engine::sound::SoundCommand;
use doom_engine::spec::FloorMove;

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
    let path = find_test_wad()?;
    let mut wad = WadDirectory::new();
    wad.add_file(&path).ok()?;
    Some(wad)
}

fn make_state(wad: &WadDirectory, mode: GameMode, skill: Skill) -> Option<GameState> {
    wad.check_num_for_name("E1M1")?;
    let resources = Resources::load(wad).ok()?;
    let mut state = GameState::new(resources, mode, skill);
    state.load_level(wad, "E1M1").ok()?;
    Some(state)
}

fn player_mo(state: &GameState) -> MobjId {
    state.players[0].mo.expect("player spawned")
}

fn clear_sector_tags(state: &mut GameState) {
    for s in &mut state.level.as_mut().unwrap().sectors {
        s.tag = 0;
    }
}

fn tag_sector(state: &mut GameState, sector_idx: usize, tag: i16) {
    clear_sector_tags(state);
    state.level.as_mut().unwrap().sectors[sector_idx].tag = tag;
}

fn set_line(state: &mut GameState, line_idx: usize, special: i16, tag: i16) {
    let line = &mut state.level.as_mut().unwrap().lines[line_idx];
    line.special = special;
    line.tag = tag;
}

fn find_two_sided_line(state: &GameState) -> Option<usize> {
    state.level.as_ref()?.lines.iter().position(|l| {
        l.flags & ML_TWOSIDED != 0
            && l.front_sector.is_some()
            && l.back_sector.is_some()
            && l.side_num[0] >= 0
            && l.side_num[1] >= 0
    })
}

fn find_empty_sector(state: &GameState) -> usize {
    state
        .level
        .as_ref()
        .unwrap()
        .sectors
        .iter()
        .position(|s| s.thing_list.is_empty())
        .unwrap_or(0)
}

fn clear_movers(state: &mut GameState) {
    state.doors.clear();
    state.plats.clear();
    state.floors.clear();
    state.ceilings.clear();
}

fn lowest_ceiling_surrounding(state: &GameState, sector: SectorId) -> Fixed {
    let level = state.level.as_ref().unwrap();
    let mut h = i32::MAX;
    for &line_id in &level.sectors[sector.index()].lines {
        let line = &level.lines[line_id.index()];
        if line.flags & ML_TWOSIDED == 0 {
            continue;
        }
        let other = if line.front_sector == Some(sector) {
            line.back_sector
        } else {
            line.front_sector
        };
        if let Some(other) = other {
            h = h.min(level.sectors[other.index()].ceiling_height);
        }
    }
    h
}

fn next_highest_floor(state: &GameState, sector: SectorId, current: Fixed) -> Fixed {
    let level = state.level.as_ref().unwrap();
    let mut heights = Vec::new();
    for &line_id in &level.sectors[sector.index()].lines {
        let line = &level.lines[line_id.index()];
        if line.flags & ML_TWOSIDED == 0 {
            continue;
        }
        let other = if line.front_sector == Some(sector) {
            line.back_sector
        } else {
            line.front_sector
        };
        if let Some(other) = other {
            let h = level.sectors[other.index()].floor_height;
            if h > current {
                heights.push(h);
            }
            if heights.len() >= 20 {
                break;
            }
        }
    }
    heights.into_iter().min().unwrap_or(current)
}

#[test]
fn gametic_episode_map_and_sound_sync() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    assert_eq!(state.gametic, 0);
    assert_eq!(state.sound.gametic, 0);
    assert_eq!(state.gameepisode, 1);
    assert_eq!(state.gamemap, 1);
    state.tick();
    assert_eq!(state.gametic, 1);
    assert_eq!(state.sound.gametic, 1);
    assert_eq!(state.leveltime, 1);
    state.tick();
    assert_eq!(state.gametic, 2);
    assert_eq!(state.sound.gametic, 2);
    if wad.check_num_for_name("E1M2").is_some() {
        state.load_level(&wad, "E1M2").unwrap();
        assert_eq!(state.gameepisode, 1);
        assert_eq!(state.gamemap, 2);
        assert_eq!(state.gametic, 2);
        assert_eq!(state.sound.gametic, 2);
    }
}

#[test]
fn nightmare_respawn_through_mobj_thinker() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    state.respawn_monsters = true;
    let candidates: Vec<MobjId> = state
        .mobjs
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            !m.removed
                && m.flags & MF_COUNTKILL != 0
                && m.health > 0
                && m.spawnpoint.thing_type != 0
        })
        .map(|(i, _)| MobjId(i))
        .collect();
    assert!(!candidates.is_empty(), "E1M1 should have monsters");
    let mut respawned = None;
    for id in candidates {
        state.mobjs[id.index()].tics = -1;
        state.mobjs[id.index()].health = 0;
        for _ in 0..512 {
            state.mobjs[id.index()].movecount = 12 * 35 - 1;
            state.leveltime = 0;
            state.mobj_thinker(id);
            if state.mobjs[id.index()].removed {
                respawned = Some(id);
                break;
            }
        }
        if respawned.is_some() {
            break;
        }
    }
    let old = respawned.expect("nightmare respawn should trigger");
    let fresh = state
        .mobjs
        .iter()
        .enumerate()
        .filter(|(i, m)| MobjId(*i) != old && !m.removed && m.reactiontime == 18)
        .map(|(i, _)| MobjId(i))
        .next()
        .expect("respawned monster with reactiontime 18");
    assert_eq!(state.mobjs[fresh.index()].mobj_type, {
        let sp = state.mobjs[old.index()].spawnpoint;
        MOBJ_INFO
            .iter()
            .position(|mi| mi.doomed_num == i32::from(sp.thing_type))
            .unwrap()
    });
    let fogs = state
        .mobjs
        .iter()
        .filter(|m| !m.removed && m.mobj_type == MT_TFOG)
        .count();
    assert!(fogs >= 2, "respawn should spawn two teleport fogs");
}

#[test]
fn exotic_ai_tracer_keen_boss_brain() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let (px, py) = {
        let m = &state.mobjs[player.index()];
        (m.x, m.y)
    };

    // A_Tracer: uses gametic (not leveltime), smoke behind actor with momz=1.
    state.gametic = 0;
    state.leveltime = 1;
    let tracer = state
        .spawn_mobj(px, py, ONFLOORZ, doom_core::info::MT_TRACER)
        .unwrap();
    {
        let m = &mut state.mobjs[tracer.index()];
        m.tracer = Some(player);
        m.momx = FRACUNIT;
        m.momy = 2 * FRACUNIT;
        m.momz = 3 * FRACUNIT;
    }
    let smokes_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_SMOKE)
        .count();
    state.run_mobj_action(tracer, Action::Tracer);
    let smoke = state
        .mobjs
        .iter()
        .enumerate()
        .find(|(_, m)| m.mobj_type == MT_SMOKE)
        .map(|(i, _)| MobjId(i));
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_SMOKE)
            .count(),
        smokes_before + 1
    );
    let smoke = smoke.expect("smoke spawned");
    let sm = &state.mobjs[smoke.index()];
    assert_eq!(sm.x, px.wrapping_sub(FRACUNIT));
    assert_eq!(sm.y, py.wrapping_sub(2 * FRACUNIT));
    assert_eq!(sm.momz, FRACUNIT);
    assert!(sm.tics >= 1);

    // gametic & 3 != 0 => no action, even when leveltime & 3 == 0
    state.gametic = 1;
    state.leveltime = 0;
    let smokes_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_SMOKE)
        .count();
    state.run_mobj_action(tracer, Action::Tracer);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_SMOKE)
            .count(),
        smokes_before
    );

    // A_KeenDie: alive Keen blocks tag 666; last one opens all tag 666 doors.
    clear_sector_tags(&mut state);
    let empty_sector = find_empty_sector(&state);
    tag_sector(&mut state, empty_sector, 666);
    let k1 = state.spawn_mobj(px, py, ONFLOORZ, MT_KEEN).unwrap();
    let k2 = state.spawn_mobj(px, py, ONFLOORZ, MT_KEEN).unwrap();
    state.mobjs[k1.index()].health = 0;
    state.doors.clear();
    state.run_mobj_action(k1, Action::KeenDie);
    assert!(state.doors.is_empty(), "alive keen must block door");
    state.mobjs[k2.index()].health = 0;
    state.run_mobj_action(k1, Action::KeenDie);
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 3); // open
    assert_eq!(state.doors[0].direction, 1);
    assert_eq!(state.mobjs[k1.index()].flags & MF_SOLID, 0);

    // A_BossDeath commercial MAP07: FATSO lowers tag666; BABY raisesToTexture 667.
    clear_movers(&mut state);
    clear_sector_tags(&mut state);
    tag_sector(&mut state, empty_sector, 667);
    state.game_mode = GameMode::Commercial;
    state.gameepisode = 1;
    state.gamemap = 7;
    let baby = state.spawn_mobj(px, py, ONFLOORZ, MT_BABY).unwrap();
    state.mobjs[baby.index()].health = 0;
    state.level_completed = false;
    state.run_mobj_action(baby, Action::BossDeath);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 5); // raiseToTexture
    assert_eq!(state.floors[0].sector, SectorId(empty_sector));
    assert!(!state.level_completed);

    // Episode 2 MAP08 cyberdemon => G_ExitLevel.
    clear_movers(&mut state);
    state.game_mode = GameMode::Registered;
    state.gameepisode = 2;
    state.gamemap = 8;
    let cyb = state.spawn_mobj(px, py, ONFLOORZ, MT_CYBORG).unwrap();
    state.mobjs[cyb.index()].health = 0;
    state.level_completed = false;
    state.run_mobj_action(cyb, Action::BossDeath);
    assert!(state.level_completed);
    assert!(!state.secret_exit);
    // Wrong map: no effect.
    state.level_completed = false;
    state.gamemap = 7;
    state.run_mobj_action(cyb, Action::BossDeath);
    assert!(!state.level_completed);

    // Brain awake/spit/explode/scream/spawn.
    clear_movers(&mut state);
    let t1 = state.spawn_mobj(px, py, ONFLOORZ, MT_BOSSTARGET).unwrap();
    let t2 = state
        .spawn_mobj(px.wrapping_add(32 * FRACUNIT), py, ONFLOORZ, MT_BOSSTARGET)
        .unwrap();
    state.braintargets.clear();
    state.braintargeton = 0;
    state.run_mobj_action(player, Action::BrainAwake);
    assert_eq!(state.braintargets, vec![t1, t2]);
    assert_eq!(state.braintargeton, 0);
    state.skill = Skill::Easy;
    state.brain_spit_easy = false;
    let spawnshots_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_SPAWNSHOT)
        .count();
    state.run_mobj_action(player, Action::BrainSpit);
    assert!(state.brain_spit_easy);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_SPAWNSHOT)
            .count(),
        spawnshots_before + 1
    );
    assert_eq!(state.braintargeton, 1);
    let shot = state
        .mobjs
        .iter()
        .enumerate()
        .find(|(_, m)| m.mobj_type == MT_SPAWNSHOT)
        .map(|(i, _)| MobjId(i))
        .unwrap();
    assert_eq!(state.mobjs[shot.index()].target, Some(t1));
    // Second call toggles easy=false and returns before spawning.
    state.run_mobj_action(player, Action::BrainSpit);
    assert!(!state.brain_spit_easy);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_SPAWNSHOT)
            .count(),
        spawnshots_before + 1
    );
    assert_eq!(state.braintargeton, 1);

    let rockets_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_ROCKET)
        .count();
    state.run_mobj_action(player, Action::BrainScream);
    let rockets_after = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_ROCKET)
        .count();
    assert_eq!(rockets_after - rockets_before, 65);
    assert!(
        state
            .mobjs
            .iter()
            .any(|m| m.mobj_type == MT_ROCKET && m.state == S_BRAINEXPLODE1)
    );

    let rockets_before = rockets_after;
    state.run_mobj_action(player, Action::BrainExplode);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_ROCKET)
            .count(),
        rockets_before + 1
    );

    // A_SpawnSound/A_SpawnFly: reactiontime hits 0, spawns fog + monster, removes cube.
    let cube = state.spawn_mobj(px, py, ONFLOORZ, MT_SPAWNSHOT).unwrap();
    state.mobjs[cube.index()].target = Some(t1);
    state.mobjs[cube.index()].reactiontime = 1;
    let fires_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_SPAWNFIRE)
        .count();
    let mobjs_before = state.mobjs.len();
    state.run_mobj_action(cube, Action::SpawnSound);
    assert!(state.mobjs[cube.index()].removed);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_SPAWNFIRE)
            .count(),
        fires_before + 1
    );
    assert!(state.mobjs.len() > mobjs_before);
    assert!(state.mobjs.iter().any(|m| matches!(
        m.mobj_type,
        MT_TROOP
            | MT_SERGEANT
            | MT_SHADOWS
            | MT_PAIN
            | MT_HEAD
            | MT_VILE
            | MT_UNDEAD
            | MT_BABY
            | MT_FATSO
            | MT_KNIGHT
            | MT_BRUISER
    )));
}

#[test]
fn door_special_10_and_14() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let sector_idx = find_empty_sector(&state);
    {
        let s = &mut state.level.as_mut().unwrap().sectors[sector_idx];
        s.special = 10;
        s.floor_height = 0;
        s.ceiling_height = 128 * FRACUNIT;
    }
    state.doors.clear();
    state.spawn_specials();
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 0); // normal
    assert_eq!(state.doors[0].direction, 0);
    assert_eq!(state.doors[0].top_countdown, 30 * 35);
    assert_eq!(state.level.as_ref().unwrap().sectors[sector_idx].special, 0);
    let mo = player_mo(&state);
    let org = state.level.as_ref().unwrap().sectors[sector_idx].sound_org;
    {
        let m = &mut state.mobjs[mo.index()];
        m.x = org.x;
        m.y = org.y;
    }
    let _ = state.sound.take_commands();
    let door_id = doom_engine::ids::DoorId(0);
    for _ in 0..30 * 35 - 1 {
        state.run_door(door_id);
    }
    assert_eq!(state.doors[0].direction, 0);
    state.run_door(door_id);
    assert_eq!(state.doors[0].direction, -1); // starts closing with dorcls
    let has_sound = state
        .sound
        .take_commands()
        .iter()
        .any(|cmd| matches!(cmd, SoundCommand::Start { .. }));
    assert!(has_sound, "special 10 should start closing sound");
    let ceil_before = state.level.as_ref().unwrap().sectors[sector_idx].ceiling_height;
    state.run_door(door_id);
    assert_eq!(
        state.level.as_ref().unwrap().sectors[sector_idx].ceiling_height,
        ceil_before - 2 * FRACUNIT
    );

    // Special 14: door raise in 5 minutes (direction 2, then normal raise).
    {
        let s = &mut state.level.as_mut().unwrap().sectors[sector_idx];
        s.special = 14;
        s.floor_height = 0;
        s.ceiling_height = 64 * FRACUNIT;
    }
    state.doors.clear();
    state.spawn_specials();
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 4); // raiseIn5Mins
    assert_eq!(state.doors[0].direction, 2);
    assert_eq!(state.doors[0].top_countdown, 5 * 60 * 35);
    for _ in 0..5 * 60 * 35 {
        state.run_door(door_id);
    }
    assert_eq!(state.doors[0].direction, 1);
    assert_eq!(state.doors[0].kind, 0); // normal
}

#[test]
fn use_special_line_mapping_locks_and_nonplayer_gate() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let line_idx = find_two_sided_line(&state).expect("two-sided line");
    let back_sector = state.level.as_ref().unwrap().lines[line_idx]
        .back_sector
        .unwrap();
    let tag = 500i16;
    tag_sector(&mut state, back_sector.index(), tag);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 29, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 0);
    assert_eq!(state.doors[0].direction, 1);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 50, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 2);
    assert_eq!(state.doors[0].direction, -1);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 61, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors[0].kind, 3);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 61);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 63, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors[0].kind, 0);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 63);

    // Manual door specials 31/118 clear line special; 117 stays.
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 31, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors[0].kind, 3);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 117, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors[0].kind, 5);
    assert_eq!(state.doors[0].speed, 8 * FRACUNIT);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 117);

    clear_movers(&mut state);
    set_line(&mut state, line_idx, 118, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors[0].kind, 6);
    assert_eq!(state.doors[0].speed, 8 * FRACUNIT);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // 64 raises floor (no crush), 65 raises floor crush.
    let sec = back_sector;
    let _ = sec;
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 64, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 3); // raiseFloor
    assert!(!state.floors[0].crush);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 64);
    let sec_floor = state.level.as_ref().unwrap().sectors[back_sector.index()].floor_height;
    let sec_ceil = state.level.as_ref().unwrap().sectors[back_sector.index()].ceiling_height;
    let mut expected = lowest_ceiling_surrounding(&state, back_sector);
    if expected > sec_ceil {
        expected = sec_ceil;
    }
    assert_eq!(state.floors[0].dest_height, expected);
    let _ = sec_floor;
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 65, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.floors[0].kind, 9);
    assert!(state.floors[0].crush);
    assert_eq!(
        state.floors[0].dest_height,
        expected.wrapping_sub(8 * FRACUNIT)
    );

    // Raise-and-change plat amounts: 14=32, 15=24, 66=24, 67=32.
    for (special, amount) in [(14i16, 32i32), (15, 24), (66, 24), (67, 32)] {
        clear_movers(&mut state);
        let sf = state.level.as_ref().unwrap().sectors[back_sector.index()].floor_height;
        set_line(&mut state, line_idx, special, tag);
        assert!(state.use_special_line(player, LineId(line_idx), 0));
        assert_eq!(state.plats.len(), 1);
        assert_eq!(state.plats[0].kind, 2);
        assert_eq!(state.plats[0].high, sf.wrapping_add(amount * FRACUNIT));
        assert_eq!(state.plats[0].speed, FRACUNIT / 2);
        assert_eq!(state.plats[0].status, 0);
        if special == 14 || special == 15 {
            assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);
        } else {
            assert_eq!(
                state.level.as_ref().unwrap().lines[line_idx].special,
                special
            );
        }
    }

    // Locked doors: keycard OR skull key; per-color message; clears 33.
    clear_movers(&mut state);
    state.players[0].cards.fill(false);
    set_line(&mut state, line_idx, 26, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert!(state.doors.is_empty());
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a blue key to open this door")
    );
    state.players[0].cards[3] = true; // blue skull
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 0);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 26);

    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 27, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert!(state.doors.is_empty());
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a yellow key to open this door")
    );
    state.players[0].cards[4] = true; // yellow skull
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);

    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 28, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a red key to open this door")
    );
    state.players[0].cards[2] = true; // red card
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);

    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 33, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert!(state.doors.is_empty());
    state.players[0].cards[5] = true; // red skull
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 3);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // EV_DoLockedDoor: 99 blue, 134 red, 136 yellow; blazeOpen + messages.
    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 99, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert!(state.doors.is_empty());
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a blue key to activate this object")
    );
    state.players[0].cards[3] = true;
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 6);
    assert_eq!(state.doors[0].speed, 8 * FRACUNIT);
    // 99 is a use-again button switch: line special is not cleared.
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 99);

    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 134, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a red key to activate this object")
    );
    state.players[0].cards[5] = true;
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);

    clear_movers(&mut state);
    state.players[0].cards = [false; 6];
    set_line(&mut state, line_idx, 136, tag);
    state.use_special_line(player, LineId(line_idx), 0);
    assert_eq!(
        state.players[0].message.as_deref(),
        Some("You need a yellow key to activate this object")
    );
    state.players[0].cards[4] = true;
    assert!(state.use_special_line(player, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);

    // Non-player gates: only 1/32/33/34, not secret, 32..34 still need player.
    clear_movers(&mut state);
    let px = state.mobjs[player.index()].x;
    let py = state.mobjs[player.index()].y;
    let npc = state.spawn_mobj(px, py, ONFLOORZ, MT_TROOP).unwrap();
    set_line(&mut state, line_idx, 29, tag);
    assert!(!state.use_special_line(npc, LineId(line_idx), 0));
    assert!(state.doors.is_empty());
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 1, tag);
    assert!(state.use_special_line(npc, LineId(line_idx), 0));
    assert_eq!(state.doors.len(), 1);
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 32, tag);
    assert!(state.use_special_line(npc, LineId(line_idx), 0));
    assert!(state.doors.is_empty());
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 31, tag);
    assert!(!state.use_special_line(npc, LineId(line_idx), 0));

    // Back side usable only for 124 (no-op), other sides rejected.
    set_line(&mut state, line_idx, 124, tag);
    assert!(state.use_special_line(player, LineId(line_idx), 1));
    set_line(&mut state, line_idx, 29, tag);
    assert!(!state.use_special_line(player, LineId(line_idx), 1));
}

#[test]
fn cross_special_line_mapping_clearing_and_shoot() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let line_idx = find_two_sided_line(&state).expect("two-sided line");
    let sec_idx = state.level.as_ref().unwrap().lines[line_idx]
        .front_sector
        .unwrap()
        .index();

    // Special 7 is a cross no-op (stair build is use-only).
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 7, 700);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert!(state.floors.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 7);

    // Trigger clears line special unconditionally even when EV finds no sector.
    clear_movers(&mut state);
    clear_sector_tags(&mut state);
    set_line(&mut state, line_idx, 2, 701);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert!(state.doors.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // Non-player gate exact set: 5 blocked; 4 allowed and clears.
    let px = state.mobjs[player.index()].x;
    let py = state.mobjs[player.index()].y;
    let npc = state.spawn_mobj(px, py, ONFLOORZ, MT_TROOP).unwrap();
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 702);
    set_line(&mut state, line_idx, 5, 702);
    state.cross_special_line(LineId(line_idx), 0, npc);
    assert!(state.floors.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 5);
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 4, 702);
    state.cross_special_line(LineId(line_idx), 0, npc);
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // Special 96 raiseToTexture.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 703);
    let mut expected_minsize = i32::MAX;
    {
        let level = state.level.as_ref().unwrap();
        for &lid in &level.sectors[sec_idx].lines {
            let line = &level.lines[lid.index()];
            if line.flags & ML_TWOSIDED == 0 {
                continue;
            }
            for &raw in &line.side_num {
                if raw >= 0 {
                    let si = raw as usize;
                    let tex = level.sides[si].bottom_texture;
                    let h = state.resources.textures[tex].height << FRACBITS;
                    if h < expected_minsize {
                        expected_minsize = h;
                    }
                }
            }
        }
    }
    set_line(&mut state, line_idx, 96, 703);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 5); // raiseToTexture
    let sec_floor = state.level.as_ref().unwrap().sectors[sec_idx].floor_height;
    assert_eq!(
        state.floors[0].dest_height,
        sec_floor.wrapping_add(expected_minsize)
    );
    // 96 is a retrigger special (no clear); trigger 30 is the clearing variant.
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 96);
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 30, 703);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 5);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // Special 17 starts slow strobe (unless a mover occupies the sector).
    clear_movers(&mut state);
    state.lights.clear();
    tag_sector(&mut state, sec_idx, 704);
    state.level.as_mut().unwrap().sectors[sec_idx].special = 0;
    set_line(&mut state, line_idx, 17, 704);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.lights.len(), 1);
    assert_eq!(state.lights[0].kind, 2); // strobe
    assert_eq!(state.lights[0].darktime, 35);
    assert_eq!(state.lights[0].brighttime, 5);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);
    state.lights.clear();
    state.floors.push(FloorMove {
        sector: SectorId(sec_idx),
        kind: 0,
        crush: false,
        direction: -1,
        newspecial: 0,
        texture: 0,
        dest_height: 0,
        speed: FRACUNIT,
        removed: false,
    });
    set_line(&mut state, line_idx, 17, 704);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert!(state.lights.is_empty(), "active mover guards strobing");

    // Exit triggers keep line special.
    clear_movers(&mut state);
    state.level_completed = false;
    state.secret_exit = false;
    set_line(&mut state, line_idx, 52, 0);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert!(state.level_completed && !state.secret_exit);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 52);
    state.level_completed = false;
    set_line(&mut state, line_idx, 124, 0);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert!(state.level_completed && state.secret_exit);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 124);

    // P_ShootSpecialLine player gate and unconditional switch change.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 705);
    set_line(&mut state, line_idx, 24, 705);
    state.shoot_special_line_from(Some(npc), LineId(line_idx));
    assert!(state.floors.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 24);
    state.shoot_special_line_from(Some(player), LineId(line_idx));
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 3);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // EV return ignored: no tag sector yet switch change still clears line.
    clear_movers(&mut state);
    clear_sector_tags(&mut state);
    set_line(&mut state, line_idx, 24, 999);
    state.shoot_special_line_from(Some(player), LineId(line_idx));
    assert!(state.floors.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    clear_movers(&mut state);
    clear_sector_tags(&mut state);
    set_line(&mut state, line_idx, 47, 999);
    state.shoot_special_line_from(Some(player), LineId(line_idx));
    assert!(state.plats.is_empty());
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 706);
    set_line(&mut state, line_idx, 46, 706);
    state.shoot_special_line_from(Some(npc), LineId(line_idx));
    assert_eq!(state.doors.len(), 1);
    assert_eq!(state.doors[0].kind, 3);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 46);
}

#[test]
fn switch_texture_episode_rule_buttons_and_scroll() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Retail, Skill::Medium) else {
        return;
    };
    let line_idx = find_two_sided_line(&state).unwrap();
    let side_idx = {
        let line = &state.level.as_ref().unwrap().lines[line_idx];
        line.side_num[0] as usize
    };
    let sw1 = state
        .resources
        .check_texture_num_for_name("SW1BRCOM")
        .expect("SW1BRCOM");
    let sw2 = state
        .resources
        .check_texture_num_for_name("SW2BRCOM")
        .expect("SW2BRCOM");
    let blue1 = state
        .resources
        .check_texture_num_for_name("SW1BLUE")
        .expect("SW1BLUE");
    let blue2 = state
        .resources
        .check_texture_num_for_name("SW2BLUE")
        .expect("SW2BLUE");

    // Retail uses episode 1 switches only.
    {
        let line = &mut state.level.as_mut().unwrap().lines[line_idx];
        line.special = 0;
        let side = &mut state.level.as_mut().unwrap().sides[side_idx];
        side.top_texture = sw1;
        side.mid_texture = 0;
        side.bottom_texture = 0;
    }
    state.change_switch_texture(LineId(line_idx), false);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        sw2
    );
    // Alternates toggle back (both entries of each pair are in the list).
    state.change_switch_texture(LineId(line_idx), false);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        sw1
    );
    state.level.as_mut().unwrap().sides[side_idx].top_texture = blue1;
    state.change_switch_texture(LineId(line_idx), false);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        blue1,
        "episode 2 switches must not work in retail"
    );
    state.game_mode = GameMode::Registered;
    state.change_switch_texture(LineId(line_idx), false);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        blue2
    );

    // Buttons: duplicate line ignored, restores after 35 tics.
    state.buttons.clear();
    {
        let side = &mut state.level.as_mut().unwrap().sides[side_idx];
        side.top_texture = sw1;
        side.mid_texture = 0;
        side.bottom_texture = 0;
        state.level.as_mut().unwrap().lines[line_idx].special = 42;
    }
    state.change_switch_texture(LineId(line_idx), true);
    assert_eq!(state.buttons.len(), 1);
    assert_eq!(state.buttons[0].where_, 0);
    assert_eq!(state.buttons[0].btexture, sw1);
    assert_eq!(state.buttons[0].timer, 35);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        sw2
    );
    // A second press toggles the texture again but must not add a button slot.
    state.change_switch_texture(LineId(line_idx), true);
    assert_eq!(state.buttons.len(), 1);
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        sw1
    );
    state.level.as_mut().unwrap().sides[side_idx].top_texture = sw2;
    for _ in 0..35 {
        state.update_specials();
    }
    assert!(state.buttons.is_empty());
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].top_texture,
        sw1
    );

    // Line special 48 scrolls side[0].texture_offset each P_UpdateSpecials.
    state.line_specials.clear();
    set_line(&mut state, line_idx, 48, 0);
    state.line_specials.push(LineId(line_idx));
    let before = state.level.as_ref().unwrap().sides[side_idx].texture_offset;
    state.update_specials();
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].texture_offset,
        before.wrapping_add(FRACUNIT)
    );
    state.update_specials();
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].texture_offset,
        before.wrapping_add(2 * FRACUNIT)
    );
    state.level.as_mut().unwrap().lines[line_idx].special = 0;
    state.update_specials();
    assert_eq!(
        state.level.as_ref().unwrap().sides[side_idx].texture_offset,
        before.wrapping_add(2 * FRACUNIT)
    );
}

#[test]
fn floor_plat_ceiling_stairs_and_light_behavior() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let line_idx = find_two_sided_line(&state).unwrap();
    let sec_idx = state.level.as_ref().unwrap().lines[line_idx]
        .front_sector
        .unwrap()
        .index();

    // Floor kinds via cross triggers: turboLower adds +8 when dest differs.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 710);
    set_line(&mut state, line_idx, 36, 710);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 2); // turboLower
    assert_eq!(state.floors[0].speed, 4 * FRACUNIT);
    assert_eq!(state.floors[0].direction, -1);
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // raiseFloorTurbo dest = next highest floor, speed 4x.
    clear_movers(&mut state);
    set_line(&mut state, line_idx, 129, 710);
    state.cross_special_line(LineId(line_idx), 0, player);
    let sec_floor = state.level.as_ref().unwrap().sectors[sec_idx].floor_height;
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 10); // raiseFloorTurbo
    assert_eq!(state.floors[0].speed, 4 * FRACUNIT);
    assert_eq!(
        state.floors[0].dest_height,
        next_highest_floor(&state, SectorId(sec_idx), sec_floor)
    );

    // raiseFloor24AndChange applies texture/special immediately at EV time.
    clear_movers(&mut state);
    let line_front = state.level.as_ref().unwrap().lines[line_idx]
        .front_sector
        .unwrap();
    let target_idx = state.level.as_ref().unwrap().lines[line_idx]
        .back_sector
        .map(|s| s.index())
        .filter(|&i| i != line_front.index())
        .unwrap_or_else(|| (line_front.index() + 1) % state.level.as_ref().unwrap().sectors.len());
    let (front_pic, front_special) = {
        let l = state.level.as_mut().unwrap();
        let fs = &mut l.sectors[line_front.index()];
        fs.floor_pic = 7;
        fs.special = 0;
        let target = &mut l.sectors[target_idx];
        target.floor_pic = 1;
        target.special = 0;
        (7usize, 0i16)
    };
    tag_sector(&mut state, target_idx, 710);
    set_line(&mut state, line_idx, 59, 710);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].kind, 8);
    assert_eq!(state.floors[0].sector, SectorId(target_idx));
    let target = &state.level.as_ref().unwrap().sectors[target_idx];
    assert_eq!(target.floor_pic, front_pic);
    assert_eq!(target.special, front_special);

    // Floor 512 speed is 1x (use switch special 140).
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 711);
    let f0 = state.level.as_ref().unwrap().sectors[sec_idx].floor_height;
    set_line(&mut state, line_idx, 140, 711);
    let _ = state.use_special_line(player, LineId(line_idx), 0);
    assert_eq!(state.floors.len(), 1);
    assert_eq!(state.floors[0].dest_height, f0.wrapping_add(512 * FRACUNIT));
    assert_eq!(state.floors[0].speed, FRACUNIT);

    // run_floor donutRaise/lowerAndChange texture+special application on pastdest.
    clear_movers(&mut state);
    let floor_idx = state.floors.len();
    state.floors.push(FloorMove {
        sector: SectorId(sec_idx),
        kind: 11, // donutRaise
        crush: false,
        direction: 1,
        newspecial: 42,
        texture: 5,
        dest_height: state.level.as_ref().unwrap().sectors[sec_idx].floor_height,
        speed: FRACUNIT,
        removed: false,
    });
    state.run_floor(FloorId(floor_idx));
    let s = &state.level.as_ref().unwrap().sectors[sec_idx];
    assert_eq!(s.floor_pic, 5);
    assert_eq!(s.special, 42);
    assert!(state.floors[floor_idx].removed);

    // EV_BuildStairs topology: two adjacent sectors with same floorpc, 8/16 steps.
    let mut stair_pair = None;
    {
        let level = state.level.as_ref().unwrap();
        for l in &level.lines {
            if l.flags & ML_TWOSIDED == 0 {
                continue;
            }
            if let (Some(f), Some(b)) = (l.front_sector, l.back_sector)
                && f != b
            {
                stair_pair = Some((f.index(), b.index(), f.index()));
                break;
            }
        }
    }
    if let Some((a, b, _)) = stair_pair {
        // Use a line whose front is a and back is b if possible.
        let mut stair_line = None;
        {
            let level = state.level.as_ref().unwrap();
            for (i, l) in level.lines.iter().enumerate() {
                if l.flags & ML_TWOSIDED != 0
                    && l.front_sector == Some(SectorId(a))
                    && l.back_sector == Some(SectorId(b))
                {
                    stair_line = Some(i);
                    break;
                }
            }
        }
        if let Some(sl) = stair_line {
            clear_movers(&mut state);
            clear_sector_tags(&mut state);
            let pic = 3usize;
            {
                let level = state.level.as_mut().unwrap();
                level.sectors[a].floor_pic = pic;
                level.sectors[b].floor_pic = pic;
                level.sectors[a].tag = 720;
                level.sectors[a].floor_height = 0;
                level.sectors[b].floor_height = 0;
            }
            // Prevent other neighbors from extending the chain by mismatching texture.
            let lines_a: Vec<usize> = state.level.as_ref().unwrap().sectors[a]
                .lines
                .iter()
                .map(|id| id.index())
                .collect();
            for lid in lines_a {
                let (front, back) = {
                    let l = &state.level.as_ref().unwrap().lines[lid];
                    (l.front_sector, l.back_sector)
                };
                if front == Some(SectorId(a))
                    && let Some(back) = back
                    && back != SectorId(a)
                    && back != SectorId(b)
                {
                    state.level.as_mut().unwrap().sectors[back.index()].floor_pic = 4;
                }
            }
            set_line(&mut state, sl, 8, 720);
            state.cross_special_line(LineId(sl), 0, player);
            assert!(state.floors.len() >= 2);
            assert_eq!(state.floors[0].sector, SectorId(a));
            assert_eq!(state.floors[0].dest_height, 8 * FRACUNIT);
            assert_eq!(state.floors[0].speed, FRACUNIT / 4);
            assert_eq!(state.floors[1].sector, SectorId(b));
            assert_eq!(state.floors[1].dest_height, 16 * FRACUNIT);
            assert_eq!(state.floors[0].kind, 3);

            clear_movers(&mut state);
            set_line(&mut state, sl, 100, 720);
            state.cross_special_line(LineId(sl), 0, player);
            assert!(state.floors.len() >= 2);
            assert_eq!(state.floors[0].dest_height, 16 * FRACUNIT);
            assert_eq!(state.floors[0].speed, 4 * FRACUNIT);
            assert_eq!(state.floors[1].dest_height, 32 * FRACUNIT);
        }
    }

    // Plats: speeds/status/stasis/oldstatus/reactivation.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 730);
    {
        let s = &mut state.level.as_mut().unwrap().sectors[sec_idx];
        s.floor_height = 16 * FRACUNIT;
        s.ceiling_height = 128 * FRACUNIT;
    }
    set_line(&mut state, line_idx, 122, 730);
    let _ = state.use_special_line(player, LineId(line_idx), 0);
    assert_eq!(state.plats.len(), 1);
    assert_eq!(state.plats[0].kind, 4); // blazeDWUS
    assert_eq!(state.plats[0].speed, 8 * FRACUNIT);
    assert_eq!(state.plats[0].wait, 35 * 3);
    assert_eq!(state.plats[0].status, 1); // down
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // Perpetual raise + EV_StopPlat (stasis) + reactivation via EV_DoPlat.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 731);
    set_line(&mut state, line_idx, 53, 731);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.plats.len(), 1);
    assert_eq!(state.plats[0].kind, 0);
    assert_eq!(state.plats[0].speed, FRACUNIT);
    assert_eq!(state.plats[0].wait, 35 * 3);
    let old_status = state.plats[0].status;
    assert!(old_status == 0 || old_status == 1);
    let line2 = (line_idx + 1) % state.level.as_ref().unwrap().lines.len();
    set_line(&mut state, line2, 89, 731);
    state.cross_special_line(LineId(line2), 0, player);
    assert_eq!(state.plats[0].status, 3); // in_stasis
    set_line(&mut state, line2, 87, 731);
    state.cross_special_line(LineId(line2), 0, player);
    assert_eq!(state.plats[0].status, old_status);

    // Ceilings: fastCrush=2x, bottom=floor+8, stop/reactivate, crush slowdown.
    clear_movers(&mut state);
    tag_sector(&mut state, sec_idx, 740);
    set_line(&mut state, line_idx, 6, 740);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.ceilings.len(), 1);
    assert_eq!(state.ceilings[0].kind, 4); // fastCrushAndRaise
    assert_eq!(state.ceilings[0].speed, 2 * FRACUNIT);
    assert!(state.ceilings[0].crush);
    let cf = state.level.as_ref().unwrap().sectors[sec_idx].floor_height;
    assert_eq!(state.ceilings[0].bottom_height, cf + 8 * FRACUNIT);
    assert_eq!(state.ceilings[0].direction, -1);
    let line2 = (line_idx + 1) % state.level.as_ref().unwrap().lines.len();
    set_line(&mut state, line2, 74, 740);
    state.cross_special_line(LineId(line2), 0, player);
    assert_eq!(state.ceilings[0].direction, 0);
    assert_eq!(state.ceilings[0].old_direction, -1);
    set_line(&mut state, line2, 73, 740);
    state.cross_special_line(LineId(line2), 0, player);
    assert_eq!(state.ceilings[0].direction, -1);

    // Crushed slowdown + restore: lower a crushAndRaise ceiling onto player.
    clear_movers(&mut state);
    let psec = {
        let mo = &state.mobjs[player.index()];
        let ss = mo.subsector;
        state.level.as_ref().unwrap().subsectors[ss.index()].sector
    };
    tag_sector(&mut state, psec.index(), 741);
    set_line(&mut state, line_idx, 73, 741);
    state.cross_special_line(LineId(line_idx), 0, player);
    assert_eq!(state.ceilings.len(), 1);
    assert_eq!(state.ceilings[0].speed, FRACUNIT);
    let mut slowed = false;
    for _ in 0..600 {
        state.leveltime = 0; // avoid crush blood RNG dependence
        state.run_ceiling(doom_engine::ids::CeilingId(0));
        if state.ceilings[0].speed == FRACUNIT / 8 {
            slowed = true;
            break;
        }
    }
    assert!(slowed, "crushing ceiling should slow to CEILSPEED/8");
    state.remove_mobj(player);
    let mut restored = false;
    for _ in 0..400 {
        state.leveltime = 0;
        state.run_ceiling(doom_engine::ids::CeilingId(0));
        if state.ceilings[0].speed == FRACUNIT && state.ceilings[0].direction == 1 {
            restored = true;
            break;
        }
        if state.ceilings[0].removed {
            break;
        }
    }
    assert!(restored, "crushAndRaise should restore speed and rise");

    // Lights: fireflicker min = min surrounding + 16 without max clamp.
    clear_movers(&mut state);
    state.lights.clear();
    for s in &mut state.level.as_mut().unwrap().sectors {
        s.special = 0;
        s.light_level = 200;
    }
    {
        let s = &mut state.level.as_mut().unwrap().sectors[sec_idx];
        s.special = 17;
        s.light_level = 100;
    }
    let prnd_before = state.rng.prnd_index();
    state.spawn_specials();
    assert_eq!(state.lights.len(), 1);
    assert_eq!(state.lights[0].kind, 0);
    assert_eq!(state.lights[0].max_light, 100);
    assert_eq!(state.lights[0].min_light, 116); // > max, no clamp
    assert_eq!(state.rng.prnd_index(), prnd_before);
    assert_eq!(state.level.as_ref().unwrap().sectors[sec_idx].special, 0);

    // Sync strobe (special 12) uses count=1 and consumes no P_Random.
    state.lights.clear();
    for s in &mut state.level.as_mut().unwrap().sectors {
        s.special = 0;
        s.light_level = 100;
    }
    state.level.as_mut().unwrap().sectors[sec_idx].special = 12;
    let prnd_before = state.rng.prnd_index();
    state.spawn_specials();
    assert_eq!(state.lights.len(), 1);
    assert_eq!(state.lights[0].kind, 2);
    assert_eq!(state.lights[0].count, 1);
    assert_eq!(state.lights[0].darktime, 35);
    assert_eq!(state.rng.prnd_index(), prnd_before);
}

#[test]
fn teleport_stomp_and_map30_rule() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let (px, py) = {
        let m = &state.mobjs[player.index()];
        (m.x, m.y)
    };
    let dest_x = px.wrapping_add(32 * FRACUNIT);
    let dest_y = py;
    let dest_ss = state
        .level
        .as_ref()
        .unwrap()
        .point_in_subsector(dest_x, dest_y);
    let dest_sec = state.level.as_ref().unwrap().subsectors[dest_ss.index()].sector;
    tag_sector(&mut state, dest_sec.index(), 800);
    let tman = state
        .spawn_mobj(dest_x, dest_y, ONFLOORZ, MT_TELEPORTMAN)
        .unwrap();
    state.mobjs[tman.index()].angle = 0x4000_0000;
    let victim = state
        .spawn_mobj(dest_x, dest_y, ONFLOORZ, MT_TROOP)
        .unwrap();
    state.mobjs[victim.index()].flags |= MF_SHOOTABLE;
    let line_idx = find_two_sided_line(&state).unwrap();
    set_line(&mut state, line_idx, 39, 800);
    let fogs_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == MT_TFOG)
        .count();
    state.cross_special_line(LineId(line_idx), 0, player);
    let pm = &state.mobjs[player.index()];
    assert_eq!(pm.x, dest_x);
    assert_eq!(pm.y, dest_y);
    assert_eq!(pm.z, pm.floorz);
    assert_eq!(pm.angle, 0x4000_0000);
    assert_eq!(pm.reactiontime, 18);
    assert_eq!(pm.momx, 0);
    assert_eq!(pm.momy, 0);
    assert_eq!(pm.momz, 0);
    assert!(state.mobjs[victim.index()].health <= 0);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == MT_TFOG)
            .count(),
        fogs_before + 2
    );
    assert_eq!(state.level.as_ref().unwrap().lines[line_idx].special, 0);

    // Non-player teleport aborts when destination is occupied (unless map30).
    let Some(mut state2) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player2 = player_mo(&state2);
    let (p2x, p2y) = {
        let m = &state2.mobjs[player2.index()];
        (m.x, m.y)
    };
    let dx = p2x.wrapping_add(32 * FRACUNIT);
    let dy = p2y;
    let ss2 = state2.level.as_ref().unwrap().point_in_subsector(dx, dy);
    let sec2 = state2.level.as_ref().unwrap().subsectors[ss2.index()].sector;
    tag_sector(&mut state2, sec2.index(), 801);
    let tman2 = state2.spawn_mobj(dx, dy, ONFLOORZ, MT_TELEPORTMAN).unwrap();
    state2.mobjs[tman2.index()].angle = 0;
    let victim2 = state2.spawn_mobj(dx, dy, ONFLOORZ, MT_TROOP).unwrap();
    let teleporter = state2.spawn_mobj(p2x, p2y, ONFLOORZ, MT_TROOP).unwrap();
    let line2 = find_two_sided_line(&state2).unwrap();
    set_line(&mut state2, line2, 39, 801);
    let (tx0, ty0) = {
        let m = &state2.mobjs[teleporter.index()];
        (m.x, m.y)
    };
    let victim_hp = state2.mobjs[victim2.index()].health;
    state2.cross_special_line(LineId(line2), 0, teleporter);
    assert_eq!(state2.mobjs[teleporter.index()].x, tx0);
    assert_eq!(state2.mobjs[teleporter.index()].y, ty0);
    assert_eq!(state2.mobjs[victim2.index()].health, victim_hp);
    assert_eq!(state2.level.as_ref().unwrap().lines[line2].special, 0);

    let Some(mut state3) = make_state(&wad, GameMode::Commercial, Skill::Medium) else {
        return;
    };
    let player3 = player_mo(&state3);
    let (p3x, p3y) = {
        let m = &state3.mobjs[player3.index()];
        (m.x, m.y)
    };
    let ex = p3x.wrapping_add(32 * FRACUNIT);
    let ey = p3y;
    let ss3 = state3.level.as_ref().unwrap().point_in_subsector(ex, ey);
    let sec3 = state3.level.as_ref().unwrap().subsectors[ss3.index()].sector;
    tag_sector(&mut state3, sec3.index(), 802);
    let tman3 = state3.spawn_mobj(ex, ey, ONFLOORZ, MT_TELEPORTMAN).unwrap();
    state3.mobjs[tman3.index()].angle = 0;
    let victim3 = state3.spawn_mobj(ex, ey, ONFLOORZ, MT_TROOP).unwrap();
    let tele3 = state3.spawn_mobj(p3x, p3y, ONFLOORZ, MT_TROOP).unwrap();
    state3.gamemap = 30;
    let line3 = find_two_sided_line(&state3).unwrap();
    set_line(&mut state3, line3, 39, 802);
    state3.cross_special_line(LineId(line3), 0, tele3);
    assert_eq!(state3.mobjs[tele3.index()].x, ex);
    assert_eq!(state3.mobjs[tele3.index()].y, ey);
    assert!(state3.mobjs[victim3.index()].health <= 0);
}

#[test]
fn sector_special_16_rng_and_damage() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let player = player_mo(&state);
    let ss = state.mobjs[player.index()].subsector;
    let sector = state.level.as_ref().unwrap().subsectors[ss.index()].sector;
    state.level.as_mut().unwrap().sectors[sector.index()].special = 16;
    state.mobjs[player.index()].z =
        state.level.as_ref().unwrap().sectors[sector.index()].floor_height;
    state.players[0].health = 100;
    state.mobjs[player.index()].health = 100;
    state.players[0].powers[3] = 0;
    state.leveltime = 0;
    let prnd_before = state.rng.prnd_index();
    state.player_in_special_sector(0);
    // No sector RNG without ironfeet; damage_mobj consumes one pain check.
    assert_eq!(state.rng.prnd_index(), prnd_before.wrapping_add(1));
    assert_eq!(state.players[0].health, 80);

    // Without ironfeet and no damage tick: no RNG at all.
    state.leveltime = 1;
    state.players[0].health = 100;
    state.mobjs[player.index()].health = 100;
    let before = state.rng.prnd_index();
    state.player_in_special_sector(0);
    assert_eq!(state.rng.prnd_index(), before);
    assert_eq!(state.players[0].health, 100);

    // With ironfeet, P_Random is consumed every tic; damage only when <5 and tick%32==0.
    state.players[0].powers[3] = 100;
    state.leveltime = 1;
    let before = state.rng.prnd_index();
    state.player_in_special_sector(0);
    assert_eq!(state.rng.prnd_index(), before.wrapping_add(1));
    assert_eq!(state.players[0].health, 100);

    state.rng.clear();
    loop {
        let mut probe = state.rng;
        if probe.p_random() < 5 {
            break;
        }
        state.rng = probe;
    }
    state.leveltime = 32;
    state.players[0].health = 100;
    state.mobjs[player.index()].health = 100;
    let before = state.rng.prnd_index();
    state.player_in_special_sector(0);
    assert_eq!(state.players[0].health, 80);
    // Sector condition P_Random + damage_mobj pain P_Random.
    assert_eq!(state.rng.prnd_index(), before.wrapping_add(2));

    // Special 4 shares the same condition.
    state.level.as_mut().unwrap().sectors[sector.index()].special = 4;
    state.players[0].powers[3] = 0;
    state.players[0].health = 100;
    state.mobjs[player.index()].health = 100;
    state.leveltime = 64;
    state.player_in_special_sector(0);
    assert_eq!(state.players[0].health, 80);

    // Unknown specials are ignored without panicking.
    state.level.as_mut().unwrap().sectors[sector.index()].special = 99;
    let before = state.players[0].health;
    state.player_in_special_sector(0);
    assert_eq!(state.players[0].health, before);
}

#[test]
fn fast_nightmare_overrides_and_restore() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let base_run = STATES[S_SARG_RUN1].tics;
    let base_atk = STATES[S_SARG_ATK1].tics;
    let base_pain2 = STATES[S_SARG_PAIN2].tics;
    let base_shot = [
        MOBJ_INFO[MT_BRUISERSHOT].speed,
        MOBJ_INFO[MT_HEADSHOT].speed,
        MOBJ_INFO[MT_TROOPSHOT].speed,
    ];

    let Some(normal) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    assert_eq!(normal.state_tics(S_SARG_RUN1), base_run);
    assert_eq!(normal.state_tics(S_SARG_ATK1), base_atk);
    assert_eq!(normal.state_tics(S_SARG_PAIN2), base_pain2);
    assert_eq!(normal.mobj_speed(MT_BRUISERSHOT), base_shot[0]);
    assert_eq!(normal.mobj_speed(MT_HEADSHOT), base_shot[1]);
    assert_eq!(normal.mobj_speed(MT_TROOPSHOT), base_shot[2]);
    assert!(!normal.respawn_monsters);

    // Fresh Nightmare halves once and sets fireball speed 20.
    let Some(mut nm) = make_state(&wad, GameMode::Registered, Skill::Nightmare) else {
        return;
    };
    assert_eq!(nm.state_tics(S_SARG_RUN1), base_run >> 1);
    assert_eq!(nm.state_tics(S_SARG_ATK1), base_atk >> 1);
    assert_eq!(nm.mobj_speed(MT_BRUISERSHOT), 20 * FRACUNIT);
    assert_eq!(nm.mobj_speed(MT_HEADSHOT), 20 * FRACUNIT);
    assert_eq!(nm.mobj_speed(MT_TROOPSHOT), 20 * FRACUNIT);
    assert!(nm.respawn_monsters);
    let p = player_mo(&nm);
    let x = nm.mobjs[p.index()].x;
    let y = nm.mobjs[p.index()].y;
    let trooper = nm.spawn_mobj(x, y, ONFLOORZ, MT_TROOP).unwrap();
    nm.set_mobj_state(trooper, S_SARG_PAIN);
    assert_eq!(
        nm.mobjs[trooper.index()].tics,
        STATES[S_SARG_PAIN].tics >> 1
    );

    // Transition Nightmare -> Medium restores states and 15/10/10 speeds.
    nm.skill = Skill::Medium;
    nm.fast_parm = false;
    nm.load_level(&wad, "E1M1").unwrap();
    assert_eq!(nm.state_tics(S_SARG_RUN1), base_run);
    assert_eq!(nm.state_tics(S_SARG_ATK1), base_atk);
    assert_eq!(nm.state_tics(S_SARG_PAIN2), base_pain2);
    assert_eq!(nm.mobj_speed(MT_BRUISERSHOT), 15 * FRACUNIT);
    assert_eq!(nm.mobj_speed(MT_HEADSHOT), 10 * FRACUNIT);
    assert_eq!(nm.mobj_speed(MT_TROOPSHOT), 10 * FRACUNIT);
    assert!(!nm.respawn_monsters);

    // -fast quirk: repeated G_InitNew keeps shifting tics right.
    let Some(mut fast) = make_state(&wad, GameMode::Registered, Skill::Hard) else {
        return;
    };
    fast.fast_parm = true;
    fast.load_level(&wad, "E1M1").unwrap();
    assert_eq!(fast.state_tics(S_SARG_RUN1), base_run >> 1);
    assert_eq!(fast.state_tics(S_SARG_ATK1), base_atk >> 1);
    assert_eq!(fast.mobj_speed(MT_TROOPSHOT), 20 * FRACUNIT);
    fast.load_level(&wad, "E1M1").unwrap();
    assert_eq!(fast.state_tics(S_SARG_RUN1), base_run >> 2);
    assert_eq!(fast.state_tics(S_SARG_ATK1), base_atk >> 2);
    assert_eq!(fast.mobj_speed(MT_TROOPSHOT), 20 * FRACUNIT);

    // respawn_parm enables respawn_monsters like G_InitNew.
    let mut respawn = make_state(&wad, GameMode::Registered, Skill::Medium).unwrap();
    respawn.respawn_parm = true;
    respawn.load_level(&wad, "E1M1").unwrap();
    assert!(respawn.respawn_monsters);
}

#[test]
fn save_load_preserves_fast_nightmare_overrides() {
    let Some(wad) = load_wad() else { return };
    let Some(nm) = make_state(&wad, GameMode::Registered, Skill::Nightmare) else {
        return;
    };
    let bytes = nm.save_to_bytes().expect("nightmare save");
    let mut loaded =
        GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes).expect("nightmare load");
    assert_eq!(loaded.state_tics(S_SARG_RUN1), nm.state_tics(S_SARG_RUN1));
    assert_eq!(loaded.mobj_speed(MT_TROOPSHOT), nm.mobj_speed(MT_TROOPSHOT));
    assert_eq!(loaded.mobj_speed(MT_TROOPSHOT), 20 * FRACUNIT);
    loaded.tick();
    assert_eq!(loaded.state_tics(S_SARG_RUN1), nm.state_tics(S_SARG_RUN1));

    let Some(mut fast) = make_state(&wad, GameMode::Registered, Skill::Hard) else {
        return;
    };
    fast.fast_parm = true;
    fast.load_level(&wad, "E1M1").unwrap();
    let bytes = fast.save_to_bytes().expect("fast save");
    let loaded =
        GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes).expect("fast load");
    assert_eq!(loaded.state_tics(S_SARG_RUN1), fast.state_tics(S_SARG_RUN1));
    assert_eq!(loaded.mobj_speed(MT_HEADSHOT), 20 * FRACUNIT);
}

#[test]
fn rng_preserved_across_next_level_and_reload() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    let p0 = state.rng.prnd_index();
    for _ in 0..7 {
        let _ = state.rng.p_random();
    }
    // reload_level preserves RNG and respawns a dead player.
    state.players[0].player_state = PlayerState::Dead;
    state.players[0].health = 0;
    state.reload_level(&wad, "E1M1").unwrap();
    assert_eq!(
        state.rng.prnd_index(),
        ((2 * i32::from(p0) + 7) & 0xff) as u8,
        "reload_level must not clear the RNG"
    );
    assert_eq!(state.players[0].player_state, PlayerState::Live);
    assert_eq!(state.players[0].health, 100);

    // load_level clears RNG deterministically.
    let mut fresh = make_state(&wad, GameMode::Registered, Skill::Medium).unwrap();
    assert_eq!(fresh.rng.prnd_index(), p0);
    fresh.load_level(&wad, "E1M1").unwrap();
    assert_eq!(fresh.rng.prnd_index(), p0);

    if wad.check_num_for_name("E1M2").is_some() {
        let Some(mut next) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
            return;
        };
        let p0 = next.rng.prnd_index();
        for _ in 0..11 {
            let _ = next.rng.p_random();
        }
        next.load_next_level(&wad, "E1M2").unwrap();
        let q0 = {
            let mut other = GameState::new(
                Resources::load(&wad).unwrap(),
                GameMode::Registered,
                Skill::Medium,
            );
            other.load_level(&wad, "E1M2").unwrap();
            other.rng.prnd_index()
        };
        assert_eq!(
            next.rng.prnd_index(),
            ((i32::from(p0) + 11 + i32::from(q0)) & 0xff) as u8,
            "load_next_level must not clear the RNG"
        );
        assert_eq!(next.gameepisode, 1);
        assert_eq!(next.gamemap, 2);
    }
}

#[test]
fn respawn_specials_spawns_ifog_and_item() {
    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Registered, Skill::Medium) else {
        return;
    };
    state.deathmatch = 2;
    let px = state.mobjs[player_mo(&state).index()].x;
    let py = state.mobjs[player_mo(&state).index()].y;
    // Use a known doomed number from MOBJ_INFO with MF_SPECIAL.
    let (thing_type, _) = MOBJ_INFO
        .iter()
        .enumerate()
        .find(|(_, info)| {
            info.flags & MF_SPECIAL != 0 && info.doomed_num != -1 && info.doomed_num != 11
        })
        .map(|(i, info)| (i, info.doomed_num))
        .unwrap();
    let doomed = MOBJ_INFO[thing_type].doomed_num as i16;
    let mthing = doom_core::map::MapThing {
        x: (px >> FRACBITS) as i16,
        y: (py >> FRACBITS) as i16,
        angle: 90,
        thing_type: doomed,
        options: 0,
    };
    state.ique.fill(None);
    state.ique_head = 0;
    state.ique_tail = 0;
    state.ique[0] = Some((mthing, 0));
    state.ique_head = 1;
    state.leveltime = 30 * 35;
    let ifogs_before = state
        .mobjs
        .iter()
        .filter(|m| m.mobj_type == doom_core::info::MT_IFOG)
        .count();
    state.respawn_specials();
    assert!(state.ique[0].is_none());
    assert_eq!(state.ique_tail, 1);
    assert_eq!(
        state
            .mobjs
            .iter()
            .filter(|m| m.mobj_type == doom_core::info::MT_IFOG)
            .count(),
        ifogs_before + 1
    );
    assert!(
        state
            .mobjs
            .iter()
            .any(|m| m.mobj_type == thing_type && !m.removed)
    );
}

#[test]
fn switch_sound_slot_zero_origins_slot_reuse_and_expiry_quirk() {
    use doom_engine::sound::SoundOrigin;

    let Some(wad) = load_wad() else { return };
    let Some(mut state) = make_state(&wad, GameMode::Retail, Skill::Medium) else {
        return;
    };
    let sw1 = state
        .resources
        .check_texture_num_for_name("SW1BRCOM")
        .expect("SW1BRCOM");
    let two_sided: Vec<usize> = state
        .level
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            l.flags & ML_TWOSIDED != 0 && l.front_sector.is_some() && l.side_num[0] >= 0
        })
        .map(|(i, _)| i)
        .take(3)
        .collect();
    assert!(two_sided.len() >= 3, "need three two-sided lines");
    for &line_idx in &two_sided {
        let side_idx = state.level.as_ref().unwrap().lines[line_idx].side_num[0] as usize;
        let side = &mut state.level.as_mut().unwrap().sides[side_idx];
        side.top_texture = sw1;
        side.mid_texture = 0;
        side.bottom_texture = 0;
        let line = &mut state.level.as_mut().unwrap().lines[line_idx];
        line.special = 0;
    }
    let line0 = LineId(two_sided[0]);
    let line1 = LineId(two_sided[1]);
    let line2 = LineId(two_sided[2]);
    let front0 = state.level.as_ref().unwrap().lines[line0.index()]
        .front_sector
        .expect("front sector");
    state.buttons.clear();
    let _ = state.sound.take_commands();
    let player = player_mo(&state);

    // First switch press: slot 0 is not allocated yet, so C plays with a NULL
    // origin (always audible, consumes one M_Random) then stores the line's
    // front sector as slot 0 soundorg.
    let rnd_before = state.rng.rnd_index();
    state.change_switch_texture(line0, true);
    assert_eq!(state.rng.rnd_index(), (rnd_before as u16 + 1) as u8);
    let cmds = state.sound.take_commands();
    assert_eq!(cmds.len(), 1);
    assert_eq!(state.buttons.len(), 1);
    assert_eq!(state.buttons[0].slot, 0);
    assert_eq!(
        state.buttons[0].sound_org,
        Some(SoundOrigin::Sector(front0))
    );
    assert_eq!(state.buttons[0].timer, 35);

    // While slot 0 is active, a change on a different line still plays from
    // slot 0's stored origin (line0 front sector), not the new line's sector.
    let side1 = state.level.as_ref().unwrap().lines[line1.index()].side_num[0] as usize;
    state.level.as_mut().unwrap().sides[side1].top_texture = sw1;
    let sector0 = &state.level.as_ref().unwrap().sectors[front0.index()];
    {
        let mo = &mut state.mobjs[player.index()];
        mo.x = sector0.sound_org.x;
        mo.y = sector0.sound_org.y;
    }
    let rnd_before = state.rng.rnd_index();
    state.change_switch_texture(line1, false);
    assert_eq!(state.rng.rnd_index(), (rnd_before as u16 + 1) as u8);
    assert_eq!(state.sound.take_commands().len(), 1);
    // use_again=false did not allocate line1; slot 0 remains line0.
    assert_eq!(state.buttons.len(), 1);
    assert_eq!(state.buttons[0].line, line0);

    // Expiry uses &buttonlist[i].soundorg reinterpreted as a mobj: for slot 0
    // with slot 1 inactive (zeroed btexture/btimer) the source point is ~(0,0).
    // With the player far away it is clipped (no sound, no M_Random draw).
    {
        let mo = &mut state.mobjs[player.index()];
        mo.x = 5000 * FRACUNIT;
        mo.y = 0;
    }
    state.buttons[0].timer = 1;
    let _ = state.sound.take_commands();
    let rnd_before = state.rng.rnd_index();
    state.update_specials();
    assert!(state.buttons.is_empty());
    assert_eq!(state.rng.rnd_index(), rnd_before);
    assert!(state.sound.take_commands().is_empty());

    // Near (0,0), the same expiry origin is audible and consumes M_Random.
    {
        let mo = &mut state.mobjs[player.index()];
        mo.x = 0;
        mo.y = 0;
    }
    state.change_switch_texture(line0, true);
    let _ = state.sound.take_commands();
    state.buttons[0].timer = 1;
    let rnd_before = state.rng.rnd_index();
    state.update_specials();
    assert_eq!(state.rng.rnd_index(), (rnd_before as u16 + 1) as u8);
    assert_eq!(state.sound.take_commands().len(), 1);
    assert!(state.buttons.is_empty());

    // Slot allocation picks the lowest free slot: occupy 0 and 1, expire 1,
    // and the next button reuses slot 1 instead of taking slot 2.
    for &line_idx in &two_sided {
        let side_idx = state.level.as_ref().unwrap().lines[line_idx].side_num[0] as usize;
        state.level.as_mut().unwrap().sides[side_idx].top_texture = sw1;
        state.level.as_mut().unwrap().lines[line_idx].special = 0;
    }
    state.change_switch_texture(line0, true);
    state.change_switch_texture(line1, true);
    assert_eq!(state.buttons.len(), 2);
    let mut slots: Vec<usize> = state.buttons.iter().map(|b| b.slot).collect();
    slots.sort();
    assert_eq!(slots, vec![0, 1]);
    // Expire slot 1 only.
    for b in &mut state.buttons {
        if b.slot == 1 {
            b.timer = 1;
        }
    }
    state.update_specials();
    assert_eq!(state.buttons.len(), 1);
    assert_eq!(state.buttons[0].slot, 0);
    state.change_switch_texture(line2, true);
    let mut slots: Vec<usize> = state.buttons.iter().map(|b| b.slot).collect();
    slots.sort();
    assert_eq!(slots, vec![0, 1]);
}
