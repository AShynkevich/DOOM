// SPDX-License-Identifier: GPL-2.0-only

use doom_core::fixed::FRACUNIT;
use doom_core::info::{
    Action, MOBJ_INFO, MT_PLAYER, NUMMOBJTYPES, NUMSPRITES, NUMSTATES, S_NULL, S_PLAY, SPR_NAMES,
    SPR_PLAY, SPR_TROO, STATES,
};
use doom_core::sounds::{
    MUS_E1M1, MUSIC_INFO, NUMMUSIC, NUMSFX, SFX_CHGUN, SFX_INFO, SFX_NONE, SFX_PISTOL,
};

#[test]
fn table_lengths_match_enum_limits() {
    assert_eq!(STATES.len(), NUMSTATES);
    assert_eq!(MOBJ_INFO.len(), NUMMOBJTYPES);
    assert_eq!(SPR_NAMES.len(), NUMSPRITES);
    assert_eq!(SFX_INFO.len(), NUMSFX);
    assert_eq!(MUSIC_INFO.len(), NUMMUSIC);
    assert_eq!(NUMSTATES, 967);
    assert_eq!(NUMMOBJTYPES, 137);
    assert_eq!(NUMSPRITES, 138);
    assert_eq!(NUMSFX, 109);
    assert_eq!(NUMMUSIC, 68);
}

#[test]
fn player_mobjinfo_matches_reference() {
    let player = &MOBJ_INFO[MT_PLAYER];
    assert_eq!(player.doomed_num, -1);
    assert_eq!(player.spawn_state, S_PLAY);
    assert_eq!(player.spawn_health, 100);
    assert_eq!(player.radius, 16 * FRACUNIT);
    assert_eq!(player.height, 56 * FRACUNIT);
    assert_eq!(player.mass, 100);
    assert_eq!(player.speed, 0);
}

#[test]
fn state_and_sound_references_are_in_range() {
    for (i, state) in STATES.iter().enumerate() {
        assert!(
            state.next_state < NUMSTATES,
            "state {i} has invalid next_state {}",
            state.next_state
        );
        assert!(
            state.sprite < NUMSPRITES,
            "state {i} has invalid sprite {}",
            state.sprite
        );
        assert!(state.tics >= -1, "state {i} has invalid tics");
        if i == S_NULL {
            assert_eq!(state.action, Action::None);
            assert_eq!(state.next_state, S_NULL);
            assert_eq!(state.tics, -1);
        }
    }
    for (i, info) in MOBJ_INFO.iter().enumerate() {
        for (label, state) in [
            ("spawn", info.spawn_state),
            ("see", info.see_state),
            ("pain", info.pain_state),
            ("melee", info.melee_state),
            ("missile", info.missile_state),
            ("death", info.death_state),
            ("xdeath", info.xdeath_state),
            ("raise", info.raise_state),
        ] {
            assert!(
                state < NUMSTATES,
                "mobj {i} {label} state {state} out of range"
            );
        }
        for (label, sfx) in [
            ("see", info.see_sound),
            ("attack", info.attack_sound),
            ("pain", info.pain_sound),
            ("death", info.death_sound),
            ("active", info.active_sound),
        ] {
            assert!(sfx < NUMSFX, "mobj {i} {label} sound {sfx} out of range");
        }
    }
}

#[test]
fn sprite_and_sound_names_match_reference() {
    assert_eq!(SPR_NAMES[SPR_TROO], "TROO");
    assert_eq!(SPR_NAMES[SPR_PLAY], "PLAY");
    assert_eq!(SFX_INFO[SFX_NONE].name, "none");
    let chgun = &SFX_INFO[SFX_CHGUN];
    assert_eq!(chgun.name, "chgun");
    assert_eq!(chgun.link, Some(SFX_PISTOL));
    assert_eq!(chgun.pitch, 150);
    assert_eq!(MUSIC_INFO[MUS_E1M1].name, "e1m1");
}

#[test]
fn states_use_expected_actions() {
    assert_eq!(STATES[S_PLAY].sprite, SPR_PLAY);
    let non_none = STATES
        .iter()
        .filter(|state| state.action != Action::None)
        .count();
    assert!(
        non_none > 100,
        "expected many action states, got {non_none}"
    );
}
