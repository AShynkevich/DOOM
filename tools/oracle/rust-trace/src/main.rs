// SPDX-License-Identifier: GPL-2.0-only

//! External trace helper for the oracle comparison (tools/oracle only).
//!
//! Uses the existing public Rust engine API without modifying it, replaying a
//! demo with the same loop as `doom_engine::demo::play_demo` and printing a
//! per-tic line in the same format as the C oracle's `oracle_trace.c`.

use std::env;
use std::fs;
use std::process::ExitCode;

use doom_core::wad::WadDirectory;
use doom_engine::demo::parse_demo_header;
use doom_engine::game::{GameMode, GameState, PlayerState, TicCmd};
use doom_engine::render::{Renderer, ViewSettings};
use doom_engine::resources::Resources;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

fn mix(h: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn mix_player_fields(h: &mut u64, g: &GameState, i: usize) {
    let p = &g.players[i];
    mix(h, p.health as u32 as u64);
    mix(h, p.armor_points as u32 as u64);
    mix(h, p.armor_type as u32 as u64);
    for a in p.ammo {
        mix(h, a as u32 as u64);
    }
    for w in p.weapon_owned {
        mix(h, w as u64);
    }
    mix(h, p.ready_weapon as u64);
    mix(h, p.pending_weapon as u64);
    mix(h, p.kill_count as u32 as u64);
    mix(h, p.item_count as u32 as u64);
    mix(h, p.secret_count as u32 as u64);
    if let Some(id) = p.mo {
        let mo = &g.mobjs[id.index()];
        mix(h, mo.x as u32 as u64);
        mix(h, mo.y as u32 as u64);
        mix(h, mo.z as u32 as u64);
        mix(h, mo.angle as u64);
        mix(h, mo.state as u64);
    }
}

fn mix_mobj(h: &mut u64, mo: &doom_engine::game::Mobj) {
    mix(h, mo.removed as u64);
    mix(h, mo.mobj_type as u64);
    mix(h, mo.x as u32 as u64);
    mix(h, mo.y as u32 as u64);
    mix(h, mo.z as u32 as u64);
    mix(h, mo.angle as u64);
    mix(h, mo.state as u64);
    mix(h, mo.tics as u32 as u64);
    mix(h, mo.health as u32 as u64);
    mix(h, mo.flags as u64);
    mix(h, mo.momx as u32 as u64);
    mix(h, mo.momy as u32 as u64);
    mix(h, mo.momz as u32 as u64);
}

fn mix_world(h: &mut u64, g: &GameState) {
    if let Some(level) = &g.level {
        for s in &level.sectors {
            mix(h, s.floor_height as u32 as u64);
            mix(h, s.ceiling_height as u32 as u64);
            mix(h, s.floor_pic as u64);
            mix(h, s.ceiling_pic as u64);
            mix(h, s.light_level as u16 as u64);
            mix(h, s.special as u16 as u64);
        }
        for l in &level.lines {
            mix(h, l.special as u16 as u64);
            mix(h, l.dx as u32 as u64);
            mix(h, l.dy as u32 as u64);
        }
        for sd in &level.sides {
            mix(h, sd.top_texture as u64);
            mix(h, sd.mid_texture as u64);
            mix(h, sd.bottom_texture as u64);
            mix(h, sd.texture_offset as u32 as u64);
            mix(h, sd.row_offset as u32 as u64);
        }
    }
}

fn trace_hash_players(g: &GameState) -> u64 {
    let mut h = FNV_OFFSET;
    for i in 0..doom_engine::game::MAXPLAYERS {
        if !g.player_in_game[i] {
            continue;
        }
        mix(&mut h, g.players[i].player_state as u64);
        mix_player_fields(&mut h, g, i);
    }
    h
}

fn trace_hash_mobjs(g: &GameState) -> u64 {
    let mut h = FNV_OFFSET;
    for mo in &g.mobjs {
        mix_mobj(&mut h, mo);
    }
    h
}

fn trace_hash_world(g: &GameState) -> u64 {
    let mut h = FNV_OFFSET;
    mix_world(&mut h, g);
    h
}

/// Canonical gameplay hash: exact trace_hash field list minus rnd_index,
/// skipping inactive player slots.
fn trace_hash_sim(g: &GameState) -> u64 {
    let mut h = FNV_OFFSET;
    mix(&mut h, g.leveltime as u32 as u64);
    mix(&mut h, g.rng.prnd_index() as u64);
    mix(&mut h, g.totalkills as u32 as u64);
    mix(&mut h, g.totalitems as u32 as u64);
    mix(&mut h, g.totalsecret as u32 as u64);
    for i in 0..doom_engine::game::MAXPLAYERS {
        if !g.player_in_game[i] {
            continue;
        }
        mix(&mut h, 1);
        mix(&mut h, g.players[i].player_state as u64);
        mix_player_fields(&mut h, g, i);
    }
    for mo in &g.mobjs {
        mix_mobj(&mut h, mo);
    }
    mix_world(&mut h, g);
    h
}

fn player_state_id(ps: PlayerState) -> u8 {
    match ps {
        PlayerState::Live => 0,
        PlayerState::Dead => 1,
        PlayerState::Reborn => 2,
    }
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

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: oracle-rust-trace <wad> <DEMO1|file.lmp>".into());
    }
    let wad_path = &args[0];
    let demo_arg = &args[1];

    let mut wad = WadDirectory::new();
    wad.add_file(wad_path).map_err(|e| e.to_string())?;
    let demo: Vec<u8> = if demo_arg.ends_with(".lmp") || demo_arg.contains('/') {
        fs::read(demo_arg).map_err(|e| format!("failed to read {demo_arg}: {e}"))?
    } else {
        wad.read_lump_by_name(demo_arg)
            .map(|b| b.to_vec())
            .map_err(|e| format!("demo lump {demo_arg}: {e}"))?
    };
    let resources = Resources::load(&wad).map_err(|e| e.to_string())?;
    let (skill, episode, map, deathmatch, respawn, fast, nomonsters, mut offset) =
        parse_demo_header(&demo)?;
    let (game_mode, map_name) = game_mode_for_demo(&wad, episode, map);
    let mut state = GameState::new(resources, game_mode, skill);
    state.respawn_parm = respawn;
    state.fast_parm = fast;
    state.nomonsters = nomonsters;
    if deathmatch {
        state.deathmatch = 1;
    }
    state
        .load_level(&wad, &map_name)
        .map_err(|e| format!("failed to load {map_name}: {e}"))?;
    let mut renderer = Renderer::new(&state.resources, ViewSettings { screenblocks: 11, detail: 0 });

    if env::var_os("ORACLE_TRACE_DUMP").is_some() {
        let active = state.mobjs.iter().filter(|m| !m.removed).count();
        eprintln!(
            "DUMP init prnd={} rnd={} mobjs={} active={} hash_sim=0x{:016x} \
hash_players=0x{:016x} hash_mobjs=0x{:016x} hash_world=0x{:016x}",
            state.rng.prnd_index(),
            state.rng.rnd_index(),
            state.mobjs.len(),
            active,
            trace_hash_sim(&state),
            trace_hash_players(&state),
            trace_hash_mobjs(&state),
            trace_hash_world(&state)
        );
    }

    let mut tics = 0u32;
    while offset < demo.len() {
        if demo[offset] == 0x80 {
            break;
        }
        if offset + 4 > demo.len() {
            return Err("truncated demo ticcmd".into());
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
        renderer.render_player_view(&state, 0);
        tics += 1;

        let p = &state.players[0];
        let (has_mo, mx, my, mz, mangle, mstate) = match p.mo {
            Some(id) => {
                let mo = &state.mobjs[id.index()];
                (
                    1,
                    mo.x as i32,
                    mo.y as i32,
                    mo.z as i32,
                    mo.angle,
                    mo.state,
                )
            }
            None => (0, 0, 0, 0, 0, 0),
        };
        let active = state.mobjs.iter().filter(|m| !m.removed).count();
        if tics == 1 && env::var_os("ORACLE_TRACE_DUMP").is_some() {
            if let Some(level) = &state.level {
                for (i, s) in level.sectors.iter().enumerate() {
                    eprintln!(
                        "DUMP sector {} {} {} {} {} {} {}",
                        i,
                        s.floor_height,
                        s.ceiling_height,
                        s.floor_pic,
                        s.ceiling_pic,
                        s.light_level as u16,
                        s.special as u16
                    );
                }
                for (i, l) in level.lines.iter().enumerate() {
                    eprintln!(
                        "DUMP line {} {} {} {}",
                        i,
                        l.special as u16,
                        l.dx,
                        l.dy
                    );
                }
                for (i, sd) in level.sides.iter().enumerate() {
                    eprintln!(
                        "DUMP side {} {} {} {} {} {}",
                        i,
                        sd.top_texture,
                        sd.mid_texture,
                        sd.bottom_texture,
                        sd.texture_offset,
                        sd.row_offset
                    );
                }
            }
        }
        let hash_players = trace_hash_players(&state);
        let hash_mobjs = trace_hash_mobjs(&state);
        let hash_world = trace_hash_world(&state);
        println!(
            "tic={} leveltime={} rnd={} prnd={} kills={} items={} secrets={} \
p0_state={} p0_health={} p0_armor={} p0_ammo={},{},{},{} p0_ready={} p0_pending={} \
p0_hasmo={} p0_mx={} p0_my={} p0_mz={} p0_angle={} p0_mstate={} \
p0_armortype={} p0_weapons={} p0_killcount={} p0_itemcount={} p0_secretcount={} \
p0_ps0_state={} p0_ps0_tics={} p0_ps1_state={} p0_ps1_tics={} p0_powers={} \
mobjs={} active={} hash=0x{:016x} hash_sim=0x{:016x} \
hash_players=0x{:016x} hash_mobjs=0x{:016x} hash_world=0x{:016x} \
view={}x{}+{}+{} view_hash=0x{:016x} frame_hash=0x{:016x}",
            tics,
            state.leveltime,
            state.rng.rnd_index(),
            state.rng.prnd_index(),
            state.totalkills,
            state.totalitems,
            state.totalsecret,
            player_state_id(p.player_state),
            p.health,
            p.armor_points,
            p.ammo[0],
            p.ammo[1],
            p.ammo[2],
            p.ammo[3],
            p.ready_weapon,
            p.pending_weapon,
            has_mo,
            mx,
            my,
            mz,
            mangle,
            mstate,
            p.armor_type,
            p.weapon_owned.iter().enumerate().fold(0u32, |acc, (i, &w)| acc | if w { 1 << i } else { 0 }),
            p.kill_count,
            p.item_count,
            p.secret_count,
            p.psprites[0].state.unwrap_or(0),
            p.psprites[0].tics,
            p.psprites[1].state.unwrap_or(0),
            p.psprites[1].tics,
            p.powers.iter().enumerate().fold(0u32, |acc, (i, &v)| acc | if v != 0 { 1 << i } else { 0 }),
            state.mobjs.len(),
            active,
            state.trace_hash(),
            trace_hash_sim(&state),
            hash_players,
            hash_mobjs,
            hash_world,
            renderer.scaledviewwidth,
            renderer.viewheight,
            renderer.viewwindowx,
            renderer.viewwindowy,
            renderer.view_hash(),
            renderer.screen.region_hash(0, 0, 320, 200),
        );

        if state.level_completed || tics >= 50_000 {
            break;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("oracle-rust-trace: {err}");
            ExitCode::FAILURE
        }
    }
}
