// SPDX-License-Identifier: GPL-2.0-only

//! M6 multiplayer engine tests: deathmatch initial spawns, respawn behavior,
//! and the deathmatch level timer.

use std::env;
use std::path::{Path, PathBuf};

use doom_core::wad::WadDirectory;
use doom_engine::game::{GameMode, GameState, PlayerState, Skill};
use doom_engine::player::BT_USE;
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
    let path = find_test_wad()?;
    let mut wad = WadDirectory::new();
    wad.add_file(&path).ok()?;
    Some(wad)
}

fn net_state(
    wad: &WadDirectory,
    consoleplayer: usize,
    active: &[usize],
    deathmatch: i32,
) -> GameState {
    let resources = Resources::load(wad).expect("resources");
    let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
    state.console_player = consoleplayer;
    state.deathmatch = deathmatch;
    state.netgame = true;
    state.player_in_game = [false; 4];
    for &p in active {
        state.player_in_game[p] = true;
    }
    state
}

#[test]
fn deathmatch_spawns_all_active_players_deterministically() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let active = [0usize, 1, 2];
    let mut a = net_state(&wad, 0, &active, 1);
    let mut b = net_state(&wad, 1, &active, 1);
    a.load_level(&wad, "E1M1").expect("load a");
    b.load_level(&wad, "E1M1").expect("load b");
    assert_eq!(a.deathmatch, 1);
    for p in active {
        assert!(a.players[p].mo.is_some(), "player {p} missing spawn a");
        assert!(b.players[p].mo.is_some(), "player {p} missing spawn b");
        assert_eq!(a.players[p].player_state, PlayerState::Live);
        let ma = &a.mobjs[a.players[p].mo.unwrap().index()];
        let mb = &b.mobjs[b.players[p].mo.unwrap().index()];
        assert_eq!((ma.x, ma.y, ma.angle), (mb.x, mb.y, mb.angle));
        // Deathmatch gives every active player all keycards.
        assert!(a.players[p].cards.iter().all(|&c| c));
    }
    // No two active players spawn on the same deathmatch spot.
    let positions: Vec<_> = active
        .iter()
        .map(|&p| {
            let m = &a.mobjs[a.players[p].mo.unwrap().index()];
            (m.x, m.y)
        })
        .collect();
    for i in 0..positions.len() {
        for j in i + 1..positions.len() {
            assert_ne!(positions[i], positions[j]);
        }
    }
    assert_eq!(a.gameplay_hash(), b.gameplay_hash());
    assert_eq!(a.rng.prnd_index(), b.rng.prnd_index());
}

#[test]
fn net_rebirth_respawns_without_reloading_the_level() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let mut state = net_state(&wad, 0, &[0, 1], 0);
    state.load_level(&wad, "E1M1").expect("load coop");
    state.tick();
    state.tick();
    let leveltime = state.leveltime;
    let old_mo = state.players[0].mo.expect("player 1 mobj");
    let old_mobj_count = state.mobjs.len();
    // Death think with BT_USE marks the player reborn; the next G_Ticker top
    // respawns at the coop start without clearing leveltime.
    state.players[0].player_state = PlayerState::Dead;
    state.players[0].cmd.buttons = BT_USE;
    state.tick();
    assert_eq!(state.leveltime, leveltime + 1);
    assert_eq!(state.players[0].player_state, PlayerState::Reborn);
    state.reborn_net_players().expect("net respawn");
    assert_eq!(state.players[0].player_state, PlayerState::Live);
    assert_eq!(state.players[0].health, 100);
    assert_eq!(state.leveltime, leveltime + 1);
    let new_mo = state.players[0].mo.expect("new mobj");
    assert_ne!(new_mo, old_mo);
    assert!(state.mobjs[old_mo.index()].player.is_none());
    assert!(state.mobjs.len() > old_mobj_count);
}

#[test]
fn deathmatch_timer_completes_level_at_zero_count() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    let mut state = net_state(&wad, 0, &[0, 1], 1);
    state.level_timer_ticks = Some(3);
    state.load_level(&wad, "E1M1").expect("load");
    assert!(state.level_timer);
    assert_eq!(state.level_time_count, 3);
    state.tick();
    assert_eq!(state.level_time_count, 2);
    assert!(!state.level_completed);
    state.tick();
    assert_eq!(state.level_time_count, 1);
    assert!(!state.level_completed);
    state.tick();
    assert_eq!(state.level_time_count, 0);
    assert!(state.level_completed);
    assert!(!state.secret_exit);
}

#[test]
fn altdeath_and_coop_rebirth_preserve_frags_and_accept_use_respawn() {
    let Some(wad) = load_wad() else { return };
    if wad.check_num_for_name("E1M1").is_none() {
        return;
    }
    for deathmatch in [1, 2] {
        let mut state = net_state(&wad, 1, &[0, 1], deathmatch);
        state.players[1].frags[0] = 4;
        state.load_level(&wad, "E1M1").expect("load dm");
        // load_level zeroes frags like G_DoLoadLevel; set again before respawn.
        state.players[1].frags[0] = 4;
        let old = state.players[1].mo.expect("player 2 mobj");
        state.players[1].player_state = PlayerState::Dead;
        state.players[1].cmd.buttons = BT_USE;
        state.tick();
        assert_eq!(state.players[1].player_state, PlayerState::Reborn);
        state.reborn_net_players().expect("dm respawn");
        assert_eq!(state.players[1].player_state, PlayerState::Live);
        assert_eq!(state.players[1].frags[0], 4);
        assert!(state.players[1].mo.is_some());
        assert!(state.players[1].mo != Some(old));
        assert_eq!(state.deathmatch, deathmatch);
    }
}
