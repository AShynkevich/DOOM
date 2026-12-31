// SPDX-License-Identifier: GPL-2.0-only

//! Headless single-frame renderer command for M3 screenshots and golden
//! checks (`--render-frame` / `--render-demo-frame`).

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use doom_core::wad::WadDirectory;
use doom_engine::demo::{demo_lump_or_file, parse_demo_header};
use doom_engine::game::{GameMode, GameState, Skill, TicCmd};
use doom_engine::gfx::parse_playpal;
use doom_engine::render::{AspectPolicy, RenderTarget, Renderer, ViewSettings};
use doom_engine::resources::Resources;

use crate::cli::{clamp_dimensions, parse_screen_preset};
use crate::map_labels;

#[derive(Debug, Clone)]
pub struct FrameOptions {
    pub width: usize,
    pub height: usize,
    pub aspect: AspectPolicy,
    pub screenblocks: i32,
    pub detail: i32,
    pub tic: u32,
    pub out: Option<PathBuf>,
    pub wad: Option<PathBuf>,
    /// Composite the full M3 session UI/HUD/menu frame instead of world only.
    pub ui: bool,
    /// Benchmark iteration count (`--render-bench`).
    pub frames: u32,
    /// Benchmark warmup iterations (`--render-bench`).
    pub warmup: u32,
}

impl Default for FrameOptions {
    fn default() -> Self {
        Self {
            width: 320,
            height: 200,
            aspect: AspectPolicy::Widescreen,
            screenblocks: 11,
            detail: 0,
            tic: 1,
            out: None,
            wad: None,
            ui: false,
            frames: 60,
            warmup: 5,
        }
    }
}

fn parse_options(args: &[String]) -> Result<(Vec<String>, FrameOptions), String> {
    let mut positional = Vec::new();
    let mut opts = FrameOptions::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some(rest) = arg.strip_prefix("--") {
            let (key, inline) = match rest.split_once('=') {
                Some((k, v)) => (k, Some(v.to_string())),
                None => (rest, None),
            };
            let mut take_value = || -> Result<String, String> {
                if let Some(v) = inline.clone() {
                    return Ok(v);
                }
                i += 1;
                args.get(i)
                    .cloned()
                    .ok_or_else(|| format!("missing value for --{key}"))
            };
            match key {
                "width" | "w" => {
                    opts.width = take_value()?
                        .parse()
                        .map_err(|_| "--width expects a number".to_string())?;
                }
                "height" | "h" => {
                    opts.height = take_value()?
                        .parse()
                        .map_err(|_| "--height expects a number".to_string())?;
                }
                "aspect" => {
                    let value = take_value()?;
                    opts.aspect = match value.to_ascii_lowercase().as_str() {
                        "widescreen" | "wide" | "fov" => AspectPolicy::Widescreen,
                        "pillarbox" | "43" | "4:3" | "classic" => AspectPolicy::Pillarbox43,
                        _ => {
                            return Err(format!("unknown aspect '{value}' (widescreen|pillarbox)"));
                        }
                    };
                }
                "screenblocks" | "blocks" => {
                    opts.screenblocks = take_value()?
                        .parse()
                        .map_err(|_| "--screenblocks expects 3..11".to_string())?;
                    if !(3..=11).contains(&opts.screenblocks) {
                        return Err("--screenblocks must be between 3 and 11".into());
                    }
                }
                "detail" => {
                    let detail: i32 = take_value()?
                        .parse()
                        .map_err(|_| "--detail expects 0, 1, or 2".to_string())?;
                    if !(0..=2).contains(&detail) {
                        return Err("--detail must be 0, 1, or 2".into());
                    }
                    opts.detail = detail;
                }
                "preset" => {
                    let (width, height) = parse_screen_preset(&take_value()?)?;
                    opts.width = width as usize;
                    opts.height = height as usize;
                }
                "ui" | "hud" => {
                    opts.ui = true;
                }
                "mode" => {
                    let value = take_value()?;
                    opts.ui = match value.to_ascii_lowercase().as_str() {
                        "world" => false,
                        "ui" | "hud" => true,
                        other => {
                            return Err(format!("unknown benchmark mode '{other}' (world|ui)"));
                        }
                    };
                }
                "tic" | "tics" => {
                    opts.tic = take_value()?
                        .parse()
                        .map_err(|_| "--tic expects a tic number".to_string())?;
                }
                "out" | "output" => opts.out = Some(PathBuf::from(take_value()?)),
                "wad" | "iwad" => opts.wad = Some(PathBuf::from(take_value()?)),
                "frames" => {
                    opts.frames = take_value()?
                        .parse()
                        .map_err(|_| "--frames expects a positive integer".to_string())?;
                    if opts.frames == 0 {
                        return Err("--frames must be at least 1".into());
                    }
                }
                "warmup" => {
                    opts.warmup = take_value()?
                        .parse()
                        .map_err(|_| "--warmup expects a non-negative integer".to_string())?;
                }
                other => return Err(format!("unknown option --{other}")),
            }
        } else if let Some(rest) = arg.strip_prefix("-res=") {
            let (w, h) = rest
                .split_once('x')
                .ok_or_else(|| "-res= expects WxH".to_string())?;
            opts.width = w.parse().map_err(|_| "bad -res width".to_string())?;
            opts.height = h.parse().map_err(|_| "bad -res height".to_string())?;
        } else if let Some(rest) = arg.strip_prefix("-preset=") {
            let (width, height) = parse_screen_preset(rest)?;
            opts.width = width as usize;
            opts.height = height as usize;
        } else if arg == "-preset" {
            i += 1;
            let value = args
                .get(i)
                .ok_or_else(|| "missing value for -preset".to_string())?;
            let (width, height) = parse_screen_preset(value)?;
            opts.width = width as usize;
            opts.height = height as usize;
        } else if matches!(arg.as_str(), "-2" | "-3" | "-4") {
            let factor: usize = arg[1..].parse().map_err(|_| "bad scale".to_string())?;
            opts.width = 320 * factor;
            opts.height = 200 * factor;
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    // Keep renderer allocations bounded for absurd --width/--height requests.
    let (width, height) = clamp_dimensions(opts.width, opts.height);
    opts.width = width;
    opts.height = height;
    Ok((positional, opts))
}

fn resolve_wad(explicit: Option<&PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path.clone());
    }
    crate::resolve_iwad_path(None).map_err(|_| {
        "no WAD found; pass --wad <path> or set DOOMWADDIR (expected testdata/wads/)".into()
    })
}

fn load_wads(path: &PathBuf) -> Result<WadDirectory, String> {
    let mut wads = WadDirectory::new();
    wads.add_file(path).map_err(|e| e.to_string())?;
    Ok(wads)
}

fn palette0(resources: &Resources) -> [u8; 768] {
    parse_playpal(&resources.playpal)
        .into_iter()
        .next()
        .unwrap_or([0; 768])
}

fn write_frame(
    renderer: &Renderer,
    resources: &Resources,
    default_name: &str,
    out: Option<PathBuf>,
) -> Result<(), String> {
    let out_path = out.unwrap_or_else(|| {
        PathBuf::from("testdata")
            .join("generated")
            .join(format!("{default_name}.bmp"))
    });
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let palette = palette0(resources);
    let bmp = renderer.screen.encode_bmp(&palette);
    fs::write(&out_path, &bmp)
        .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    println!(
        "Wrote {} ({}x{}, view={}x{}+{}+{}, view_hash=0x{:016x}, frame_hash=0x{:016x})",
        out_path.display(),
        renderer.screen.width,
        renderer.screen.height,
        renderer.scaledviewwidth,
        renderer.viewheight,
        renderer.viewwindowx,
        renderer.viewwindowy,
        renderer.view_hash(),
        renderer
            .screen
            .region_hash(0, 0, renderer.screen.width, renderer.screen.height)
    );
    Ok(())
}

/// Render the first-person view for a map (`--render-frame`).
pub fn run_render_frame(args: &[String]) -> Result<(), String> {
    let (positional, opts) = parse_options(args)?;
    let map_name = positional.first().map(String::as_str).unwrap_or("E1M1");
    let wad_path = resolve_wad(opts.wad.as_ref())?;
    let wads = load_wads(&wad_path)?;
    let maps = map_labels(&wads);
    if !maps.iter().any(|m| m == map_name) {
        return Err(format!(
            "map {map_name} not found (available: {})",
            maps.join(" ")
        ));
    }
    let game_mode = crate::cli::detect_game_mode(Some(&wad_path), &wads);
    let target = RenderTarget::new(opts.width, opts.height, opts.aspect);
    if opts.ui {
        let settings = crate::app::SessionSettings {
            target,
            skill: Skill::Medium,
            screenblocks: opts.screenblocks,
            detail: opts.detail,
            start_map: Some(map_name.to_string()),
            ..Default::default()
        };
        let mut session = crate::app::DoomSession::new(wads, game_mode, settings)?;
        session.tick_tics(opts.tic.max(1));
        session.render_frame();
        let out_path = opts.out.unwrap_or_else(|| {
            PathBuf::from("testdata").join("generated").join(format!(
                "{}-ui-{}x{}-blocks{}.bmp",
                map_name.to_ascii_lowercase(),
                opts.width,
                opts.height,
                opts.screenblocks
            ))
        });
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        let palette = session.frame_palette();
        let bmp = session.frame.encode_bmp(&palette);
        fs::write(&out_path, &bmp)
            .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
        println!(
            "Wrote {} ({}x{}, UI composited, screenblocks={}, view_hash=0x{:016x})",
            out_path.display(),
            session.frame.width,
            session.frame.height,
            opts.screenblocks,
            session.renderer.view_hash()
        );
        return Ok(());
    }
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let mut state = GameState::new(resources, game_mode, Skill::Medium);
    state
        .load_level(&wads, map_name)
        .map_err(|e| format!("failed to load {map_name}: {e}"))?;
    let mut renderer = Renderer::new_with_target(
        &state.resources,
        ViewSettings {
            screenblocks: opts.screenblocks,
            detail: opts.detail,
        },
        target,
    );
    let tics = opts.tic.max(1);
    for _ in 0..tics {
        state.tick();
        renderer.render_player_view(&state, 0);
    }
    let name = format!(
        "{}-view-{}x{}",
        map_name.to_ascii_lowercase(),
        opts.width,
        opts.height
    );
    write_frame(&renderer, &state.resources, &name, opts.out)
}

/// Render a frame from demo playback (`--render-demo-frame DEMO1 --tic N`).
pub fn run_render_demo_frame(args: &[String]) -> Result<(), String> {
    let (positional, opts) = parse_options(args)?;
    let demo_name = positional.first().map(String::as_str).unwrap_or("DEMO1");
    let wad_path = resolve_wad(opts.wad.as_ref())?;
    let wads = load_wads(&wad_path)?;
    let demo = demo_lump_or_file(&wads, demo_name)?;
    let (skill, episode, map, _, _, _, _, mut offset) =
        parse_demo_header(&demo).map_err(|e| e.to_string())?;
    let game_mode = if wads.check_num_for_name("MAP01").is_some() {
        GameMode::Commercial
    } else {
        GameMode::Registered
    };
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let mut state = GameState::new(resources, game_mode, skill);
    state
        .load_level(&wads, &format!("E{episode}M{map}"))
        .map_err(|e| format!("failed to load E{episode}M{map}: {e}"))?;
    let target = RenderTarget::new(opts.width, opts.height, opts.aspect);
    let mut renderer = Renderer::new_with_target(
        &state.resources,
        ViewSettings {
            screenblocks: opts.screenblocks,
            detail: opts.detail,
        },
        target,
    );
    let target_tic = opts.tic.max(1);
    let mut tic = 0u32;
    while offset + 4 <= demo.len() && demo[offset] != 0x80 && tic < target_tic {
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
        tic += 1;
    }
    let name = format!(
        "{}-tic{}-{}x{}",
        demo_name.to_ascii_lowercase(),
        tic,
        opts.width,
        opts.height
    );
    write_frame(&renderer, &state.resources, &name, opts.out)
}

/// Benchmark software-renderer frame timings without touching golden hashes.
///
/// `--render-bench [<map>|largest] [--ui] [--frames N] [--warmup N] [render options]`
pub fn run_render_bench(args: &[String]) -> Result<(), String> {
    let (positional, opts) = parse_options(args)?;
    let wad_path = resolve_wad(opts.wad.as_ref())?;
    let wads = load_wads(&wad_path)?;
    let maps = map_labels(&wads);
    if maps.is_empty() {
        return Err("no maps found in WAD".into());
    }
    let map_name = match positional.first().map(String::as_str) {
        None | Some("largest") => {
            let mut best = (maps[0].clone(), 0usize);
            for name in &maps {
                let count = wads.load_map(name).map(|m| m.line_defs.len()).unwrap_or(0);
                if count > best.1 {
                    best = (name.clone(), count);
                }
            }
            best.0
        }
        Some(name) => name.to_string(),
    };
    if !maps.iter().any(|m| m == &map_name) {
        return Err(format!(
            "map {map_name} not found (available: {})",
            maps.join(" ")
        ));
    }
    let game_mode = crate::cli::detect_game_mode(Some(&wad_path), &wads);
    let target = RenderTarget::new(opts.width, opts.height, opts.aspect);
    let warmup = opts.warmup;
    let frames = opts.frames;

    let mut samples_ns: Vec<u64> = Vec::with_capacity(frames as usize);
    let hash_label: String;
    let hash_value: u64;
    if opts.ui {
        let settings = crate::app::SessionSettings {
            target,
            skill: Skill::Medium,
            screenblocks: opts.screenblocks,
            detail: opts.detail,
            start_map: Some(map_name.clone()),
            ..Default::default()
        };
        let mut session = crate::app::DoomSession::new(wads, game_mode, settings)?;
        for _ in 0..warmup {
            session.render_frame();
        }
        for _ in 0..frames {
            let start = Instant::now();
            session.render_frame();
            samples_ns.push(start.elapsed().as_nanos() as u64);
        }
        hash_label = "frame_hash".to_string();
        hash_value = session
            .frame
            .region_hash(0, 0, session.frame.width, session.frame.height);
    } else {
        let resources =
            Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
        let mut state = GameState::new(resources, game_mode, Skill::Medium);
        state
            .load_level(&wads, &map_name)
            .map_err(|e| format!("failed to load {map_name}: {e}"))?;
        let mut renderer = Renderer::new_with_target(
            &state.resources,
            ViewSettings {
                screenblocks: opts.screenblocks,
                detail: opts.detail,
            },
            target,
        );
        for _ in 0..warmup {
            renderer.render_player_view(&state, 0);
        }
        for _ in 0..frames {
            let start = Instant::now();
            renderer.render_player_view(&state, 0);
            samples_ns.push(start.elapsed().as_nanos() as u64);
        }
        hash_label = "frame_hash".to_string();
        hash_value =
            renderer
                .screen
                .region_hash(0, 0, renderer.screen.width, renderer.screen.height);
    }
    samples_ns.sort_unstable();
    let min = *samples_ns.first().unwrap_or(&0) as f64 / 1_000_000.0;
    let max = *samples_ns.last().unwrap_or(&0) as f64 / 1_000_000.0;
    let median = samples_ns.get(samples_ns.len() / 2).copied().unwrap_or(0) as f64 / 1_000_000.0;
    let p95_idx = ((samples_ns.len() * 95) / 100)
        .saturating_sub(1)
        .min(samples_ns.len().saturating_sub(1));
    let p95 = samples_ns.get(p95_idx).copied().unwrap_or(0) as f64 / 1_000_000.0;
    let mean = samples_ns.iter().map(|&v| v as f64).sum::<f64>()
        / (samples_ns.len().max(1) as f64)
        / 1_000_000.0;
    let fps = if median > 0.0 {
        1000.0 / median
    } else {
        f64::INFINITY
    };
    println!(
        "render-bench map={map_name} mode={} {}x{} aspect={:?} screenblocks={} detail={} frames={frames} warmup={warmup}",
        if opts.ui { "ui" } else { "world" },
        opts.width,
        opts.height,
        opts.aspect,
        opts.screenblocks,
        opts.detail
    );
    println!(
        "  min={min:.3} ms median={median:.3} ms p95={p95:.3} ms max={max:.3} ms mean={mean:.3} ms median_fps={fps:.1}"
    );
    println!("  {hash_label}=0x{hash_value:016x}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{MAX_RENDER_HEIGHT, MAX_RENDER_WIDTH};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn render_options_validate_detail_presets_and_clamp_size() {
        let (positional, opts) =
            parse_options(&args(&["E1M1", "--width", "99999", "--height", "99999"])).unwrap();
        assert_eq!(positional, vec!["E1M1"]);
        assert_eq!(
            (opts.width, opts.height),
            (MAX_RENDER_WIDTH, MAX_RENDER_HEIGHT)
        );

        let (_, opts) = parse_options(&args(&["--detail", "2"])).unwrap();
        assert_eq!(opts.detail, 2);
        assert!(parse_options(&args(&["--detail", "3"])).is_err());
        assert!(parse_options(&args(&["--detail", "-1"])).is_err());

        let (_, opts) = parse_options(&args(&["--preset", "800x600"])).unwrap();
        assert_eq!((opts.width, opts.height), (800, 600));
        let (_, opts) = parse_options(&args(&["-preset", "1280x800"])).unwrap();
        assert_eq!((opts.width, opts.height), (1280, 800));
        let (_, opts) = parse_options(&args(&["-preset=1440x900"])).unwrap();
        assert_eq!((opts.width, opts.height), (1440, 900));
        assert!(parse_options(&args(&["--preset", "999x999"])).is_err());

        let (_, opts) = parse_options(&args(&["-res=1024x768", "-4"])).unwrap();
        assert_eq!((opts.width, opts.height), (1280, 800));
        let (_, opts) = parse_options(&args(&["-2"])).unwrap();
        assert_eq!((opts.width, opts.height), (640, 400));
    }
}
