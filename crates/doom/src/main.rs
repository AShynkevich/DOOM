// SPDX-License-Identifier: GPL-2.0-only

//! Command-line entrypoint for the Rust DOOM port.
//!
//! With no arguments (or with `-warp`/`-res`/`-playdemo`/... flags) this opens
//! the playable native window. Headless inspection, preview, demo-trace, and
//! single-frame renderer commands remain available via `--...` flags.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use doom_core::wad::{LumpName, WadDirectory};
use doom_engine::game::{GameMode, GameState, Skill};
use doom_engine::resources::Resources;

mod app;
mod audio;
mod cli;
mod net_runtime;
mod render_cmd;

fn main() -> ExitCode {
    // C `I_Error` prints `Error: ...` to stderr and exits with -1 (255).
    // Route unexpected panics through the same fatal-error path so malformed
    // external data never leaks a Rust panic message/exit code 101.
    std::panic::set_hook(Box::new(|info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "fatal internal error".to_string()
        };
        eprintln!("Error: {msg}");
        std::process::exit(255);
    }));
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::from(255)
        }
    }
}

fn run() -> Result<(), String> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let args = if raw_args.iter().any(|arg| arg.starts_with('@')) {
        crate::cli::expand_response_files(&raw_args)?
    } else {
        raw_args
    };
    if args.first().is_some_and(|arg| arg == "--render-frame") {
        return render_cmd::run_render_frame(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--render-demo-frame") {
        return render_cmd::run_render_demo_frame(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--render-bench") {
        return render_cmd::run_render_bench(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "--spawn-preview") {
        return spawn_preview(
            args.get(1).map(String::as_str).unwrap_or("E1M1"),
            args.get(2),
        );
    }
    if args.first().is_some_and(|arg| arg == "--map-preview") {
        return map_preview(
            args.get(1).map(String::as_str).unwrap_or("E1M1"),
            args.get(2),
            args.get(3),
        );
    }
    if args.first().is_some_and(|arg| arg == "--walk-preview") {
        return walk_preview(
            args.get(1).map(String::as_str).unwrap_or("E1M1"),
            args.get(2),
            args.get(3),
        );
    }
    if args.first().is_some_and(|arg| arg == "--shoot-preview") {
        return shoot_preview(
            args.get(1).map(String::as_str).unwrap_or("E1M1"),
            args.get(2),
            args.get(3),
        );
    }
    if args.first().is_some_and(|arg| arg == "--play-demo") {
        return play_demo_cli(
            args.get(1).map(String::as_str).unwrap_or("DEMO1"),
            args.get(2),
        );
    }
    if args.first().is_some_and(|arg| arg == "--monster-preview") {
        return monster_preview(
            args.get(1).map(String::as_str).unwrap_or("E1M1"),
            args.get(2),
            args.get(3),
        );
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--help" || arg == "-h" || arg == "-?")
    {
        print_usage();
        return Ok(());
    }

    let first = args.first().map(String::as_str);
    if matches!(
        first,
        Some("--wad-info") | Some("--validate-maps") | Some("status")
    ) {
        let command = first.unwrap();
        let path = args.get(1).map(PathBuf::from);
        let wad_path = match path {
            Some(path) => path,
            None => find_iwad().ok_or_else(|| {
                "no WAD found; pass a path, set DOOMWADDIR, or put an IWAD in main_wads/"
                    .to_string()
            })?,
        };
        let mut wads = WadDirectory::new();
        wads.add_file(&wad_path).map_err(|e| e.to_string())?;
        print_wad_summary(&wads, &wad_path);
        return match command {
            "status" => {
                println!(
                    "Rust DOOM port: playable Doom 1.10 parity port (M7); see README.md and doc/rust-port-plan.md."
                );
                Ok(())
            }
            "--wad-info" => {
                let maps = map_labels(&wads);
                println!("maps ({}): {}", maps.len(), maps.join(" "));
                Ok(())
            }
            "--validate-maps" => {
                let maps = map_labels(&wads);
                if maps.is_empty() {
                    return Err("no map labels found in WAD".into());
                }
                for name in &maps {
                    let map = wads.load_map(name).map_err(|e| e.to_string())?;
                    map.validate()
                        .map_err(|e| format!("map {name} failed validation: {e}"))?;
                    println!(
                        "map {name}: {} vertices, {} sectors, {} linedefs, {} sidedefs, {} segs, {} subsectors, {} nodes, {} things",
                        map.vertices.len(),
                        map.sectors.len(),
                        map.line_defs.len(),
                        map.side_defs.len(),
                        map.segs.len(),
                        map.sub_sectors.len(),
                        map.nodes.len(),
                        map.things.len()
                    );
                }
                Ok(())
            }
            _ => unreachable!(),
        };
    }

    app::run_interactive(&args)
}

pub(crate) fn resolve_iwad_path(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        if path.is_dir() {
            let env = doom_platform::EnvContext::from_process();
            if let Some(found) = doom_platform::find_iwad_with(Some(path), &env) {
                return Ok(found);
            }
        }
        return Err(format!("IWAD not found: {}", path.display()));
    }
    find_iwad().ok_or_else(|| {
        "no WAD found; pass -iwad <path>, set DOOMWADDIR, or place an IWAD in main_wads/"
            .to_string()
    })
}

pub(crate) fn resolve_wad(wad_arg: Option<&String>) -> Result<PathBuf, String> {
    match wad_arg {
        Some(path) => Ok(PathBuf::from(path)),
        None => resolve_iwad_path(None),
    }
}

fn load_game_state(map_name: &str, wad_arg: Option<&String>) -> Result<GameState, String> {
    let wad_path = resolve_wad(wad_arg)?;
    let mut wads = WadDirectory::new();
    wads.add_file(&wad_path).map_err(|e| e.to_string())?;
    let game_mode = if wads.check_num_for_name("MAP01").is_some() {
        GameMode::Commercial
    } else {
        GameMode::Registered
    };
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let mut state = GameState::new(resources, game_mode, Skill::Medium);
    state
        .load_level(&wads, map_name)
        .map_err(|e| format!("failed to load level {map_name}: {e}"))?;
    Ok(state)
}

fn spawn_preview(map_name: &str, wad_arg: Option<&String>) -> Result<(), String> {
    let mut state = load_game_state(map_name, wad_arg)?;
    let game_mode = state.game_mode;
    let texture_count = state.resources.textures.len();
    let flat_count = state.resources.flats.len();
    {
        let level = state.level.as_ref().expect("level loaded");
        println!(
            "Loaded {map_name} ({game_mode:?}) — {} vertices, {} sectors, {} linedefs, {} subsectors, {} nodes",
            level.vertices.len(),
            level.sectors.len(),
            level.lines.len(),
            level.subsectors.len(),
            level.nodes.len()
        );
    }
    println!(
        "Resources: {texture_count} textures, {flat_count} flats; spawned {} mobjs ({} thinkers)",
        state.mobjs.len(),
        state.thinkers.len()
    );
    println!(
        "Totals: {} kills, {} items, {} secrets",
        state.totalkills, state.totalitems, state.totalsecret
    );
    if let Some(mobj_id) = state.players[0].mo {
        let mo = &state.mobjs[mobj_id.index()];
        let sector = state.level.as_ref().unwrap().sector_for_point(mo.x, mo.y);
        println!(
            "Player: mobj #{} at map ({}, {}), z={}, health={}, sector={}, state={}",
            mobj_id.index(),
            mo.x >> 16,
            mo.y >> 16,
            mo.z >> 16,
            mo.health,
            sector.index(),
            mo.state
        );
    }
    // Run one second of simulation tics.
    for _ in 0..35 {
        state.tick();
    }
    let active = state.mobjs.iter().filter(|m| !m.removed).count();
    println!(
        "Ran 35 tics: leveltime={}, active mobjs={}, thinkers={}, rng_idx={}",
        state.leveltime,
        active,
        state.thinkers.len(),
        state.rng.prnd_index()
    );
    Ok(())
}

fn map_preview(
    map_name: &str,
    wad_arg: Option<&String>,
    out_arg: Option<&String>,
) -> Result<(), String> {
    let state = load_game_state(map_name, wad_arg)?;
    let bmp =
        doom_engine::preview::render_map_bmp(&state, 1000, 1000).map_err(|e| e.to_string())?;
    let out_path = match out_arg {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from("testdata")
            .join("generated")
            .join(format!("{map_name}.bmp")),
    };
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&out_path, &bmp)
        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    let active = state.mobjs.iter().filter(|m| !m.removed).count();
    println!(
        "Wrote {} (1000x1000 top-down preview: {}, {} sectors, {} lines, {} spawned mobjs)",
        out_path.display(),
        map_name,
        state.level.as_ref().unwrap().sectors.len(),
        state.level.as_ref().unwrap().lines.len(),
        active
    );
    println!("Open it with: open {}", out_path.display());
    Ok(())
}

fn walk_preview(
    map_name: &str,
    wad_arg: Option<&String>,
    out_arg: Option<&String>,
) -> Result<(), String> {
    let mut state = load_game_state(map_name, wad_arg)?;
    let player = state.players[0]
        .mo
        .ok_or_else(|| format!("{map_name} has no single-player start"))?;
    let (start_x, start_y) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y)
    };
    let mut trail = vec![(start_x, start_y)];
    state.players[0].cmd.forward_move = 50;
    for _ in 0..70 {
        state.tick();
        let mo = &state.mobjs[player.index()];
        trail.push((mo.x, mo.y));
    }
    let (end_x, end_y) = *trail.last().unwrap();
    let bmp = doom_engine::preview::render_map_bmp_with_trail(&state, 1000, 1000, &trail)
        .map_err(|e| e.to_string())?;
    let out_path = match out_arg {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from("testdata")
            .join("generated")
            .join(format!("{map_name}-walk.bmp")),
    };
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&out_path, &bmp)
        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    let dx = (end_x - start_x) >> 16;
    let dy = (end_y - start_y) >> 16;
    println!(
        "Simulated 70 tics holding forward: player map start ({}, {}) -> end ({}, {}) (moved {}, {} units)",
        start_x >> 16,
        start_y >> 16,
        end_x >> 16,
        end_y >> 16,
        dx,
        dy
    );
    let active = state.mobjs.iter().filter(|m| !m.removed).count();
    println!(
        "Trail points: {}, leveltime: {}, active mobjs: {}",
        trail.len(),
        state.leveltime,
        active
    );
    let player_state = &state.players[0];
    println!(
        "Player: health={}, armor={}, ammo(clip/shell/cell/rocket)={:?}, kills={}, items={}, message={:?}",
        player_state.health,
        player_state.armor_points,
        player_state.ammo,
        player_state.kill_count,
        player_state.item_count,
        player_state.message
    );
    println!("Wrote {}", out_path.display());
    println!("Open it with: open {}", out_path.display());
    Ok(())
}

fn shoot_preview(
    map_name: &str,
    wad_arg: Option<&String>,
    out_arg: Option<&String>,
) -> Result<(), String> {
    use doom_core::fixed::{FRACUNIT, fixed_mul};
    use doom_core::info::MT_POSSESSED;
    use doom_core::tables::ANGLETOFINESHIFT;
    use doom_engine::maputl::{fine_angle_cos, fine_angle_sin};
    use doom_engine::player::BT_ATTACK;

    let mut state = load_game_state(map_name, wad_arg)?;
    for _ in 0..20 {
        state.tick();
    }
    let player = state.players[0]
        .mo
        .ok_or_else(|| format!("{map_name} has no single-player start"))?;
    let (px, py, angle) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y, mo.angle)
    };
    let fine = (angle >> ANGLETOFINESHIFT) as usize;
    let dist = 64 * FRACUNIT;
    let tx = px.wrapping_add(fixed_mul(dist, fine_angle_cos(fine)));
    let ty = py.wrapping_add(fixed_mul(dist, fine_angle_sin(fine)));
    let target = state
        .spawn_mobj(tx, ty, doom_engine::game::ONFLOORZ, MT_POSSESSED)
        .map_err(|e| format!("failed to spawn target: {e}"))?;
    let ammo_before = state.players[0].ammo[0];
    state.players[0].cmd.buttons = BT_ATTACK;
    let mut fired = false;
    for _ in 0..20 {
        state.tick();
        if state.players[0].ammo[0] < ammo_before {
            fired = true;
            break;
        }
    }
    let ammo_after = state.players[0].ammo[0];
    let (target_health, target_dead) = {
        let t = &state.mobjs[target.index()];
        (
            t.health,
            t.flags & doom_core::info::MF_CORPSE != 0 || t.removed,
        )
    };
    let bmp =
        doom_engine::preview::render_map_bmp(&state, 1000, 1000).map_err(|e| e.to_string())?;
    let out_path = match out_arg {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from("testdata")
            .join("generated")
            .join(format!("{map_name}-shoot.bmp")),
    };
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&out_path, &bmp)
        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    println!(
        "Fired pistol: {} (ammo {} -> {}), target health {} (dead={}), kills={}, mobjs={}",
        if fired { "yes" } else { "no" },
        ammo_before,
        ammo_after,
        target_health,
        target_dead,
        state.players[0].kill_count,
        state.mobjs.len()
    );
    println!("Wrote {}", out_path.display());
    println!("Open it with: open {}", out_path.display());
    Ok(())
}

fn monster_preview(
    map_name: &str,
    wad_arg: Option<&String>,
    out_arg: Option<&String>,
) -> Result<(), String> {
    use doom_core::fixed::{FRACUNIT, fixed_mul};
    use doom_core::info::MT_POSSESSED;
    use doom_core::tables::ANGLETOFINESHIFT;
    use doom_engine::maputl::{fine_angle_cos, fine_angle_sin};

    let mut state = load_game_state(map_name, wad_arg)?;
    for _ in 0..20 {
        state.tick();
    }
    let player = state.players[0]
        .mo
        .ok_or_else(|| format!("{map_name} has no single-player start"))?;
    let (px, py, angle) = {
        let mo = &state.mobjs[player.index()];
        (mo.x, mo.y, mo.angle)
    };
    let fine = (angle >> ANGLETOFINESHIFT) as usize;
    let dist = 64 * FRACUNIT;
    let tx = px.wrapping_add(fixed_mul(dist, fine_angle_cos(fine)));
    let ty = py.wrapping_add(fixed_mul(dist, fine_angle_sin(fine)));
    let monster = state
        .spawn_mobj(tx, ty, doom_engine::game::ONFLOORZ, MT_POSSESSED)
        .map_err(|e| format!("failed to spawn monster: {e}"))?;
    let start = (
        state.mobjs[monster.index()].x >> 16,
        state.mobjs[monster.index()].y >> 16,
    );
    let health_before = state.players[0].health;
    for _ in 0..250 {
        state.tick();
    }
    let (mx, my) = {
        let m = &state.mobjs[monster.index()];
        (m.x >> 16, m.y >> 16)
    };
    let has_target = state.mobjs[monster.index()].target == Some(player);
    let health_after = state.players[0].health;
    let bmp =
        doom_engine::preview::render_map_bmp(&state, 1000, 1000).map_err(|e| e.to_string())?;
    let out_path = match out_arg {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from("testdata")
            .join("generated")
            .join(format!("{map_name}-monster.bmp")),
    };
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&out_path, &bmp)
        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    println!(
        "Simulated 270 tics: possessed ({}, {}) -> ({}, {}), acquired_target={}, player health {} -> {}",
        start.0, start.1, mx, my, has_target, health_before, health_after
    );
    println!("Wrote {}", out_path.display());
    println!("Open it with: open {}", out_path.display());
    Ok(())
}

fn play_demo_cli(demo_name: &str, wad_arg: Option<&String>) -> Result<(), String> {
    use doom_engine::demo::{demo_lump_or_file, play_demo};
    let wad_path = resolve_wad(wad_arg)?;
    let mut wads = WadDirectory::new();
    wads.add_file(&wad_path).map_err(|e| e.to_string())?;
    let demo = demo_lump_or_file(&wads, demo_name)?;
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let result = play_demo(&wads, resources, &demo, None).map_err(|e| e.to_string())?;
    println!(
        "Demo {} finished: {} tics, final trace hash {:#018x}, leveltime {}",
        demo_name, result.tics, result.final_hash, result.state.leveltime
    );
    Ok(())
}

pub(crate) fn print_usage() {
    println!(
        "Usage: doom [interactive] [-iwad <wad>] [-file <pwad>...] [-warp <map>] [-skill 1-5]\n\
         \x20             [-res WxH | -preset NAME | -width W -height H | -2|-3|-4]\n\
         \x20             [-aspect widescreen|pillarbox] [-fullscreen] [-fit fit|integer|stretch]\n\
         \x20             [-screenblocks 3-11] [-playdemo <name>] [-timedemo <name>]\n\
         \x20             [-loadgame <slot>] [-record <name> [-maxdemo N]] [-turbo [scale]]\n\
         \x20             [-config <path>] [-maxfps N] [-nointerpolate] [-nocapture] [-nosound]\n\
         \x20             [-detail 0-2] [-show_messages] [-mouse_sensitivity N]\n\
         \x20             [-sfx_volume N] [-music_volume N] [-windowed]\n\
         \x20             [-net <player 1-4> <host>...] [-port N] [-dup 1-9] [-extratic]\n\
         \x20             [-deathmatch|-altdeath] [-timer N] [-avg]\n\
         \x20      doom --wad-info [<wad>] | --validate-maps [<wad>]\n\
         \x20      doom --spawn-preview <map> [<wad>]\n\
         \x20      doom --map-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --walk-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --shoot-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --monster-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --play-demo <DEMO1|file.lmp> [<wad>]\n\
         \x20      doom --render-frame <map> [--ui] [--width W --height H --aspect widescreen|pillarbox]\n\
         \x20           [--screenblocks N] [--wad <wad>] [--out <out.bmp>]\n\
         \x20      doom --render-demo-frame <DEMO1|file.lmp> [--tic N] [same render options]\n\
         \x20      doom --render-bench [<map>|largest] [--ui] [--frames N] [--warmup N]\n\
         \x20           [--width W --height H | --preset NAME] [--aspect ...] [--wad <wad>]\n\
         \n\
         Without arguments, opens the native window and searches for an IWAD in\n\
         DOOMWADDIR, main_wads/ (next to the executable/current directory or\n\
         per-OS data dir), the current directory, the executable directory, or\n\
         the per-OS data directory.  WADs in custom_wads/ are auto-loaded like\n\
         -file mods."
    );
    println!();
}

fn print_wad_summary(wads: &WadDirectory, wad_path: &Path) {
    let source_count = wads.source_count();
    for (i, (name, header)) in wads.sources().enumerate() {
        match header {
            Some(header) => println!(
                "source[{i}]: {name} ({}, {} lumps, directory at {})",
                header.identification_str(),
                header.num_lumps,
                header.info_table_offset
            ),
            None => println!("source[{i}]: {name} (single lump)"),
        }
    }
    println!(
        "WAD: {} — {} source(s), {} lumps total",
        wad_path.display(),
        source_count,
        wads.num_lumps()
    );
}

pub(crate) fn map_labels(wads: &WadDirectory) -> Vec<String> {
    let mut maps = Vec::new();
    for index in 0..wads.num_lumps() {
        let Ok(name) = wads.lump_name(index) else {
            continue;
        };
        if !is_map_label(&name) {
            continue;
        }
        if index + 1 < wads.num_lumps()
            && wads
                .lump_name(index + 1)
                .is_ok_and(|n| n == LumpName::from_str_lossy("THINGS"))
        {
            maps.push(name.as_str().to_string());
        }
    }
    maps
}

fn is_map_label(name: &LumpName) -> bool {
    let bytes = name.as_bytes();
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(8);
    match len {
        4 => {
            bytes[0] == b'E'
                && (b'1'..=b'4').contains(&bytes[1])
                && bytes[2] == b'M'
                && (b'1'..=b'9').contains(&bytes[3])
        }
        5 => bytes[0..3] == *b"MAP" && bytes[3].is_ascii_digit() && bytes[4].is_ascii_digit(),
        _ => false,
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, path: PathBuf) {
    if !path.as_os_str().is_empty() && !dirs.contains(&path) {
        dirs.push(path);
    }
}

/// Directories searched for an IWAD, in priority order:
/// explicit `DOOMWADDIR`, `main_wads/` next to the executable/cwd/per-OS data
/// dir, then cwd, executable dir, and per-OS data dir themselves.
pub(crate) fn main_wad_search_dirs(env: &doom_platform::EnvContext) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = &env.doomwaddir {
        push_unique_dir(&mut dirs, dir.clone());
    }
    let data_dir = doom_platform::paths::data_dir_for(env);
    for base in [env.exe_dir.as_ref(), env.cwd.as_ref(), data_dir.as_ref()]
        .into_iter()
        .flatten()
    {
        push_unique_dir(&mut dirs, base.join("main_wads"));
    }
    for base in [env.cwd.as_ref(), env.exe_dir.as_ref(), data_dir.as_ref()]
        .into_iter()
        .flatten()
    {
        push_unique_dir(&mut dirs, base.clone());
    }
    dirs
}

pub(crate) fn find_iwad_for(env: &doom_platform::EnvContext) -> Option<PathBuf> {
    let dirs = main_wad_search_dirs(env);
    doom_platform::paths::find_iwad_in_dirs(dirs.iter().map(PathBuf::as_path))
}

/// Find an IWAD using [`main_wad_search_dirs`].
pub(crate) fn find_iwad() -> Option<PathBuf> {
    find_iwad_for(&doom_platform::EnvContext::from_process())
}

/// `custom_wads/` directories scanned for auto-loaded PWAD mods/extensions.
pub(crate) fn custom_wad_search_dirs(env: &doom_platform::EnvContext) -> Vec<PathBuf> {
    let data_dir = doom_platform::paths::data_dir_for(env);
    let mut dirs = Vec::new();
    for base in [env.exe_dir.as_ref(), env.cwd.as_ref(), data_dir.as_ref()]
        .into_iter()
        .flatten()
    {
        push_unique_dir(&mut dirs, base.join("custom_wads"));
    }
    dirs
}

/// Sorted `.wad` files found in the `custom_wads/` directories (deduplicated).
pub(crate) fn find_custom_wads_for(env: &doom_platform::EnvContext) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in custom_wad_search_dirs(env) {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wad"))
            })
            .collect();
        files.sort_by(|a, b| {
            let an = a.file_name().map(|n| n.to_string_lossy().to_lowercase());
            let bn = b.file_name().map(|n| n.to_string_lossy().to_lowercase());
            an.cmp(&bn).then_with(|| a.cmp(b))
        });
        for path in files {
            let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                out.push(path);
            }
        }
    }
    out
}

pub(crate) fn find_custom_wads() -> Vec<PathBuf> {
    find_custom_wads_for(&doom_platform::EnvContext::from_process())
}

#[cfg(test)]
mod tests {
    use super::*;
    use doom_platform::paths::HostOs;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "doom-main-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn iwad_search_uses_main_wads_and_has_no_testdata_fallback() {
        let root = temp_dir("wad-search");
        let exe = root.join("exe");
        let cwd = root.join("cwd");
        fs::create_dir_all(exe.join("main_wads")).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        let env = doom_platform::EnvContext {
            os: Some(HostOs::Linux),
            cwd: Some(cwd.clone()),
            exe_dir: Some(exe.clone()),
            ..Default::default()
        };

        // Only testdata/wads (the removed dev fallback) -> not found.
        fs::create_dir_all(cwd.join("testdata").join("wads")).unwrap();
        fs::write(cwd.join("testdata").join("wads").join("DOOM.WAD"), b"x").unwrap();
        assert_eq!(find_iwad_for(&env), None);

        // main_wads next to the executable wins over cwd/testdata and cwd.
        let exe_iwad = exe.join("main_wads").join("DOOM.WAD");
        fs::write(&exe_iwad, b"x").unwrap();
        fs::write(cwd.join("doom1.wad"), b"x").unwrap();
        assert_eq!(find_iwad_for(&env), Some(exe_iwad.clone()));

        // cwd/main_wads is probed when the executable dir has none.
        fs::remove_file(&exe_iwad).unwrap();
        let cwd_main = cwd.join("main_wads");
        fs::create_dir_all(&cwd_main).unwrap();
        let cwd_iwad = cwd_main.join("doom2.wad");
        fs::write(&cwd_iwad, b"x").unwrap();
        assert_eq!(find_iwad_for(&env), Some(cwd_iwad));

        // DOOMWADDIR still has highest priority.
        let wad_dir = root.join("waddir");
        fs::create_dir_all(&wad_dir).unwrap();
        let override_wad = wad_dir.join("doom.wad");
        fs::write(&override_wad, b"x").unwrap();
        let mut env2 = env.clone();
        env2.doomwaddir = Some(wad_dir);
        assert_eq!(find_iwad_for(&env2), Some(override_wad));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_wads_scan_wad_files_sorted_and_deduped() {
        let root = temp_dir("custom-wads");
        let exe = root.join("exe");
        let cwd = root.join("cwd");
        let exe_dir = exe.join("custom_wads");
        let cwd_dir = cwd.join("custom_wads");
        fs::create_dir_all(exe_dir.join("folder.wad")).unwrap();
        fs::create_dir_all(&cwd_dir).unwrap();
        for name in ["b.WAD", "a.wad", "notes.txt"] {
            fs::write(exe_dir.join(name), b"x").unwrap();
        }
        fs::write(cwd_dir.join("c.wad"), b"x").unwrap();
        let env = doom_platform::EnvContext {
            os: Some(HostOs::Linux),
            cwd: Some(cwd.clone()),
            exe_dir: Some(exe.clone()),
            ..Default::default()
        };
        let found = find_custom_wads_for(&env);
        assert_eq!(
            found,
            vec![
                exe_dir.join("a.wad"),
                exe_dir.join("b.WAD"),
                cwd_dir.join("c.wad"),
            ]
        );
        // Same directory reached as both exe_dir and cwd is scanned once.
        let mut same = env.clone();
        same.cwd = Some(exe.clone());
        let found = find_custom_wads_for(&same);
        assert_eq!(found, vec![exe_dir.join("a.wad"), exe_dir.join("b.WAD")]);
        let _ = fs::remove_dir_all(&root);
    }
}
