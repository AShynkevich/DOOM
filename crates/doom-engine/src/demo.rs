// SPDX-License-Identifier: GPL-2.0-only

//! Demo playback/recording and deterministic state trace hashing (`g_game.c`).

use doom_core::wad::WadDirectory;

use crate::game::{GameError, GameMode, GameState, Skill, TicCmd};
use crate::resources::Resources;

pub const DEMO_VERSION: u8 = 109;
pub const DEMOMARKER: u8 = 0x80;

pub struct DemoResult {
    pub state: GameState,
    pub tics: u32,
    pub final_hash: u64,
    pub hashes: Vec<u64>,
}

/// Parse the 109-version demo header, returning fields and tic payload offset.
#[allow(clippy::type_complexity)]
pub fn parse_demo_header(
    demo: &[u8],
) -> Result<(Skill, u32, u32, bool, bool, bool, bool, usize), String> {
    if demo.len() < 13 {
        return Err("demo shorter than 13-byte header".into());
    }
    if demo[0] != DEMO_VERSION {
        return Err(format!(
            "Demo is from a different game version ({} != {DEMO_VERSION})",
            demo[0]
        ));
    }
    let skill = match demo[1] {
        0 => Skill::Baby,
        1 => Skill::Easy,
        2 => Skill::Medium,
        3 => Skill::Hard,
        4 => Skill::Nightmare,
        _ => return Err(format!("bad demo skill {}", demo[1])),
    };
    let episode = u32::from(demo[2]);
    let map = u32::from(demo[3]);
    let deathmatch = demo[4] != 0;
    let respawn = demo[5] != 0;
    let fast = demo[6] != 0;
    let nomonsters = demo[7] != 0;
    Ok((
        skill, episode, map, deathmatch, respawn, fast, nomonsters, 13,
    ))
}

fn game_mode_for_demo(wad: &WadDirectory, episode: u32, map: u32) -> (GameMode, String) {
    let e = format!("E{}M{}", episode, map);
    if wad.check_num_for_name(&e).is_some() {
        let mode = if wad.check_num_for_name("E4M1").is_some()
            && wad.check_num_for_name("doomu.wad").is_some()
        {
            GameMode::Retail
        } else {
            GameMode::Registered
        };
        (mode, e)
    } else {
        (GameMode::Commercial, format!("MAP{:02}", map))
    }
}

/// Play a `VERSION 109` demo synchronously, returning final state and per-tic hashes.
pub fn play_demo(
    wad: &WadDirectory,
    resources: Resources,
    demo: &[u8],
    skill_override: Option<Skill>,
) -> Result<DemoResult, GameError> {
    let (skill, episode, map, deathmatch, respawn, fast, nomonsters, mut offset) =
        parse_demo_header(demo).map_err(GameError::Invalid)?;
    let (game_mode, map_name) = game_mode_for_demo(wad, episode, map);
    let mut state = GameState::new(resources, game_mode, skill_override.unwrap_or(skill));
    state.respawn_parm = respawn;
    state.fast_parm = fast;
    state.nomonsters = nomonsters;
    if deathmatch {
        state.deathmatch = 1;
    }
    state.load_level(wad, &map_name)?;
    // Header's playeringame bytes: only console player (slot 0) is active in
    // single-player demos; keep single-player state but record deathmatch flag.
    let _ = game_mode;
    let mut tics = 0u32;
    let mut hashes = Vec::new();
    while offset < demo.len() {
        if demo[offset] == DEMOMARKER {
            break;
        }
        if offset + 4 > demo.len() {
            return Err(GameError::Invalid("truncated demo ticcmd".into()));
        }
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
        hashes.push(state.trace_hash());
        tics += 1;
        if state.level_completed {
            break;
        }
        if tics >= 50_000 {
            break;
        }
    }
    let final_hash = hashes.last().copied().unwrap_or_else(|| state.trace_hash());
    Ok(DemoResult {
        state,
        tics,
        final_hash,
        hashes,
    })
}

/// Extract a named demo lump (e.g. `DEMO1`) or read a `.lmp` payload.
pub fn demo_lump_or_file(wad: &WadDirectory, name: &str) -> Result<Vec<u8>, String> {
    if name.ends_with(".lmp") || name.contains(std::path::MAIN_SEPARATOR) {
        return std::fs::read(name).map_err(|e| format!("failed to read {name}: {e}"));
    }
    wad.read_lump_by_name(name)
        .map(|b| b.to_vec())
        .map_err(|e| format!("demo lump {name}: {e}"))
}

/// Write a minimal valid 109-version recording of ticcmds for a level.
pub fn encode_demo(skill: Skill, episode: u8, map: u8, tics: &[TicCmd]) -> Vec<u8> {
    let mut out = vec![
        DEMO_VERSION,
        skill as u8,
        episode,
        map,
        0,
        0,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
    ];
    for cmd in tics {
        out.push(cmd.forward_move as u8);
        out.push(cmd.side_move as u8);
        out.push((((cmd.angle_turn + 128) >> 8) & 0xff) as u8);
        out.push(cmd.buttons);
    }
    out.push(DEMOMARKER);
    out
}
