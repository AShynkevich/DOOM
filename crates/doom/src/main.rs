// SPDX-License-Identifier: GPL-2.0-only

//! Early command-line entrypoint for the Rust DOOM port.
//!
//! The playable game loop is still being ported; this binary currently wires
//! up WAD discovery and map validation so the foundation can be exercised on
//! real IWADs.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use doom_core::wad::{LumpName, WadDirectory};
use doom_engine::game::{GameMode, GameState, Skill};
use doom_engine::resources::Resources;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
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
    let (command, path) = match args.as_slice() {
        [] => ("status", None),
        [one] if one == "--help" || one == "-h" => {
            print_usage();
            return Ok(());
        }
        [one] => {
            if one.starts_with('-') {
                (one.as_str(), None)
            } else {
                ("status", Some(PathBuf::from(one)))
            }
        }
        [cmd, path, ..] => (cmd.as_str(), Some(PathBuf::from(path))),
    };

    let wad_path = match path {
        Some(path) => path,
        None => find_iwad().ok_or_else(|| {
            "no WAD found; pass a path or set DOOMWADDIR (expected testdata/wads/)".to_string()
        })?,
    };
    let mut wads = WadDirectory::new();
    wads.add_file(&wad_path).map_err(|e| e.to_string())?;

    match command {
        "status" => {
            println!("Rust DOOM port (foundation stage)");
            println!("Loaded WAD: {}", wad_path.display());
            print_wad_summary(&wads, &wad_path);
            println!("Game simulation/renderer port is in progress; see doc/rust-port-plan.md.");
            Ok(())
        }
        "--wad-info" => {
            print_wad_summary(&wads, &wad_path);
            let maps = map_labels(&wads);
            println!("maps ({}): {}", maps.len(), maps.join(" "));
            Ok(())
        }
        "--validate-maps" => {
            print_wad_summary(&wads, &wad_path);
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
        other => {
            print_usage();
            Err(format!("unknown command: {other}"))
        }
    }
}

fn resolve_wad(wad_arg: Option<&String>) -> Result<PathBuf, String> {
    match wad_arg {
        Some(path) => Ok(PathBuf::from(path)),
        None => find_iwad().ok_or_else(|| {
            "no WAD found; pass a path or set DOOMWADDIR (expected testdata/wads/)".to_string()
        }),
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

fn print_usage() {
    println!(
        "Usage: doom [--wad-info <wad> | --validate-maps <wad>]\n\
         \x20      doom --spawn-preview <map> [<wad>]\n\
         \x20      doom --map-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --walk-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --shoot-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --monster-preview <map> [<wad>] [<out.bmp>]\n\
         \x20      doom --play-demo <DEMO1|file.lmp> [<wad>]\n\
         \n\
         Without arguments, finds an IWAD in DOOMWADDIR, the current directory,\n\
         or testdata/wads/."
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

fn map_labels(wads: &WadDirectory) -> Vec<String> {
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

/// Find an IWAD using a deterministic search order similar to modern Doom
/// ports: DOOMWADDIR, cwd, executable dir, then repo `testdata/wads/`.
fn find_iwad() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = env::var("DOOMWADDIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = env::current_dir() {
        dirs.push(cwd.clone());
        dirs.push(cwd.join("testdata").join("wads"));
    }
    if let Ok(exe) = env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.to_path_buf());
    }
    if let Some(workspace) = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
    {
        dirs.push(workspace.join("testdata").join("wads"));
    }

    const PRIORITY: [&str; 7] = [
        "doom2f.wad",
        "doom2.wad",
        "plutonia.wad",
        "tnt.wad",
        "doomu.wad",
        "doom.wad",
        "doom1.wad",
    ];

    for dir in dirs {
        if let Some(found) = find_iwad_in_dir(&dir, &PRIORITY) {
            return Some(found);
        }
    }
    None
}

fn find_iwad_in_dir(dir: &Path, priority: &[&str]) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut wads: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
        })
        .collect();
    wads.sort();
    for wanted in priority {
        if let Some(path) = wads.iter().find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(wanted))
        }) {
            return Some(path.clone());
        }
    }
    wads.into_iter().next()
}
