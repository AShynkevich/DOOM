// SPDX-License-Identifier: GPL-2.0-only

//! Startup argument parsing and config/CLI option resolution for the playable
//! binary.
//!
//! The parser accepts the original Linux Doom parameter names (`-warp`,
//! `-skill`, `-file`, `-playdemo`, `-timedemo`, `-2`/`-3`/`-4`, `@response`)
//! alongside the M3 high-resolution/widescreen options (`-width`/`-height`,
//! `-res WxH`, `-aspect`, `-fullscreen`, `-config`, ...).

use std::fs;
use std::path::{Path, PathBuf};

use doom_core::wad::WadDirectory;
use doom_engine::game::{GameMode, Skill};
use doom_engine::render::AspectPolicy;
use doom_platform::FitMode;
use doom_platform::paths::{AspectMode, Config};

/// Requested starting map before the IWAD game mode is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarpSpec {
    /// Explicit map lump name such as `E1M1` or `MAP01`.
    Named(String),
    /// Numeric `-warp` arguments (`-warp 1 2` on Doom 1, `-warp 7` on Doom 2).
    Numeric { first: u32, second: Option<u32> },
}

/// Parsed interactive command-line overrides (before loading `.doomrc`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    pub help: bool,
    pub wad: Option<PathBuf>,
    pub pwads: Vec<PathBuf>,
    pub config: Option<PathBuf>,
    pub warp: Option<WarpSpec>,
    pub episode: Option<u32>,
    pub skill: Option<Skill>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub aspect: Option<AspectPolicy>,
    pub fullscreen: Option<bool>,
    pub fit: Option<FitMode>,
    pub screenblocks: Option<i32>,
    pub detail: Option<i32>,
    pub max_fps: Option<u32>,
    pub show_messages: Option<bool>,
    pub mouse_sensitivity: Option<i32>,
    pub sfx_volume: Option<i32>,
    pub music_volume: Option<i32>,
    pub interpolate: Option<bool>,
    pub play_demo: Option<String>,
    pub timedemo: Option<String>,
    pub nomonsters: bool,
    pub fast: bool,
    pub respawn: bool,
    pub nosound: bool,
    pub legacy_scale: Option<u32>,
}

/// Fully resolved runtime settings (CLI overrides applied over `.doomrc`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSettings {
    pub width: usize,
    pub height: usize,
    pub aspect: AspectPolicy,
    pub fullscreen: bool,
    pub fit: FitMode,
    pub max_fps: u32,
    pub screenblocks: i32,
    pub detail: i32,
    pub show_messages: bool,
    pub mouse_sensitivity: i32,
    pub sfx_volume: i32,
    pub music_volume: i32,
    pub interpolate: bool,
    pub skill: Skill,
    /// Explicit map to start immediately (ignored when a demo is requested).
    pub start_map: Option<String>,
    pub play_demo: Option<String>,
    pub timedemo: Option<String>,
    pub nomonsters: bool,
    pub fast: bool,
    pub respawn: bool,
    /// Whether interactive audio output should be opened (false for -nosound).
    pub audio: bool,
}

pub const MIN_RENDER_WIDTH: usize = 64;
pub const MAX_RENDER_WIDTH: usize = 3840;
pub const MIN_RENDER_HEIGHT: usize = 48;
pub const MAX_RENDER_HEIGHT: usize = 2160;

/// Clamp a requested internal render resolution to sane allocation bounds.
pub fn clamp_dimensions(width: usize, height: usize) -> (usize, usize) {
    (
        width.clamp(MIN_RENDER_WIDTH, MAX_RENDER_WIDTH),
        height.clamp(MIN_RENDER_HEIGHT, MAX_RENDER_HEIGHT),
    )
}

fn parse_bool_value(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_skill(text: &str) -> Result<Skill, String> {
    match text.trim() {
        "1" => Ok(Skill::Baby),
        "2" => Ok(Skill::Easy),
        "3" => Ok(Skill::Medium),
        "4" => Ok(Skill::Hard),
        "5" => Ok(Skill::Nightmare),
        other => Err(format!("-skill expects 1..5, got '{other}'")),
    }
}

pub fn parse_aspect(text: &str) -> Result<AspectPolicy, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "widescreen" | "wide" | "fov" | "extend" => Ok(AspectPolicy::Widescreen),
        "pillarbox" | "pillarbox43" | "4:3" | "43" | "classic" => Ok(AspectPolicy::Pillarbox43),
        other => Err(format!(
            "unknown aspect '{other}' (expected widescreen or pillarbox)"
        )),
    }
}

pub fn parse_resolution(text: &str) -> Result<(u32, u32), String> {
    let lower = text.trim().to_ascii_lowercase();
    let (w, h) = lower
        .split_once('x')
        .or_else(|| lower.split_once('*'))
        .or_else(|| lower.split_once(','))
        .ok_or_else(|| format!("resolution expects WxH, got '{text}'"))?;
    let width: u32 = w
        .trim()
        .parse()
        .map_err(|_| format!("invalid resolution width in '{text}'"))?;
    let height: u32 = h
        .trim()
        .parse()
        .map_err(|_| format!("invalid resolution height in '{text}'"))?;
    if width == 0 || height == 0 {
        return Err(format!("resolution must be non-zero, got '{text}'"));
    }
    Ok((width, height))
}

fn is_map_label(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() == 4
        && bytes[0] == b'E'
        && (b'1'..=b'9').contains(&bytes[1])
        && bytes[2] == b'M'
        && (b'1'..=b'9').contains(&bytes[3])
    {
        return true;
    }
    (4..=5).contains(&bytes.len())
        && bytes.starts_with(b"MAP")
        && bytes[3..].iter().all(u8::is_ascii_digit)
}

fn normalize_map_label(label: &str) -> String {
    let upper = label.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("MAP")
        && rest.len() == 1
        && rest.as_bytes()[0].is_ascii_digit()
    {
        format!("MAP0{rest}")
    } else {
        upper
    }
}

/// Split a response file into whitespace-separated tokens, honoring simple
/// double quotes so paths with spaces work.
fn split_response_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Expand `@responsefile` arguments recursively (bounded depth).
pub fn expand_response_files(args: &[String]) -> Result<Vec<String>, String> {
    fn expand(args: &[String], depth: usize, out: &mut Vec<String>) -> Result<(), String> {
        if depth > 8 {
            return Err("response files nested too deeply".into());
        }
        for arg in args {
            if let Some(path) = arg.strip_prefix('@') {
                if path.is_empty() {
                    return Err("empty response file name".into());
                }
                let text = fs::read_to_string(path)
                    .map_err(|err| format!("failed to read response file {path}: {err}"))?;
                let tokens = split_response_tokens(&text);
                expand(&tokens, depth + 1, out)?;
            } else {
                out.push(arg.clone());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    expand(args, 0, &mut out)?;
    Ok(out)
}

fn take_value(
    args: &[String],
    index: &mut usize,
    inline: Option<&str>,
    flag: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        if value.is_empty() {
            return Err(format!("missing value for {flag}"));
        }
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

/// Parse expanded arguments (without `argv[0]`).
pub fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    let mut cli = CliArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let raw = &args[i];
        if raw == "-?" || raw.eq_ignore_ascii_case("--help") || raw.eq_ignore_ascii_case("-help") {
            cli.help = true;
            i += 1;
            continue;
        }
        if raw.starts_with('-') && raw.len() > 1 {
            let stripped = raw.trim_start_matches('-');
            let (key_raw, inline) = match stripped.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (stripped, None),
            };
            let key = key_raw.to_ascii_lowercase();
            match key.as_str() {
                "width" | "w" => {
                    let value = take_value(args, &mut i, inline, "-width")?;
                    let width: u32 = value
                        .parse()
                        .map_err(|_| format!("-width expects a number, got '{value}'"))?;
                    if width == 0 {
                        return Err("-width must be greater than zero".into());
                    }
                    cli.width = Some(width);
                    cli.legacy_scale = None;
                }
                "height" => {
                    let value = take_value(args, &mut i, inline, "-height")?;
                    let height: u32 = value
                        .parse()
                        .map_err(|_| format!("-height expects a number, got '{value}'"))?;
                    if height == 0 {
                        return Err("-height must be greater than zero".into());
                    }
                    cli.height = Some(height);
                    cli.legacy_scale = None;
                }
                "res" | "resolution" => {
                    let value = take_value(args, &mut i, inline, "-res")?;
                    let (width, height) = parse_resolution(&value)?;
                    cli.width = Some(width);
                    cli.height = Some(height);
                    cli.legacy_scale = None;
                }
                "aspect" => {
                    let value = take_value(args, &mut i, inline, "-aspect")?;
                    cli.aspect = Some(parse_aspect(&value)?);
                }
                "fullscreen" | "fs" => {
                    cli.fullscreen = Some(match inline {
                        Some(v) => parse_bool_value(v)
                            .ok_or_else(|| format!("invalid boolean for -fullscreen: '{v}'"))?,
                        None => true,
                    });
                }
                "windowed" => {
                    cli.fullscreen = Some(match inline {
                        Some(v) => parse_bool_value(v)
                            .ok_or_else(|| format!("invalid boolean for -windowed: '{v}'"))?,
                        None => false,
                    });
                }
                "fit" => {
                    let value = take_value(args, &mut i, inline, "-fit")?;
                    cli.fit = Some(
                        FitMode::parse(&value)
                            .ok_or_else(|| format!("unknown fit mode '{value}'"))?,
                    );
                }
                "screenblocks" | "blocks" => {
                    let value = take_value(args, &mut i, inline, "-screenblocks")?;
                    let blocks: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid screenblocks '{value}'"))?;
                    if !(3..=11).contains(&blocks) {
                        return Err("-screenblocks must be between 3 and 11".into());
                    }
                    cli.screenblocks = Some(blocks);
                }
                "detail" | "detaillevel" => {
                    let value = take_value(args, &mut i, inline, "-detail")?;
                    let detail: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid detail level '{value}'"))?;
                    if !(0..=2).contains(&detail) {
                        return Err("-detail must be 0, 1, or 2".into());
                    }
                    cli.detail = Some(detail);
                }
                "maxfps" | "max_fps" | "fps" => {
                    let value = take_value(args, &mut i, inline, "-maxfps")?;
                    let fps: u32 = value
                        .parse()
                        .map_err(|_| format!("invalid max fps '{value}'"))?;
                    if fps > 1000 {
                        return Err("-maxfps must be between 0 and 1000".into());
                    }
                    cli.max_fps = Some(fps);
                }
                "interpolate" => {
                    cli.interpolate = Some(match inline {
                        Some(v) => parse_bool_value(v)
                            .ok_or_else(|| format!("invalid boolean for -interpolate: '{v}'"))?,
                        None => true,
                    });
                }
                "nointerpolate" | "no-interpolate" => cli.interpolate = Some(false),
                "show_messages" | "messages" => {
                    let value = take_value(args, &mut i, inline, "-show_messages")?;
                    cli.show_messages = Some(
                        parse_bool_value(&value)
                            .ok_or_else(|| format!("invalid boolean '{value}'"))?,
                    );
                }
                "mouse_sensitivity" | "sensitivity" => {
                    let value = take_value(args, &mut i, inline, "-mouse_sensitivity")?;
                    let sensitivity: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid mouse sensitivity '{value}'"))?;
                    cli.mouse_sensitivity = Some(sensitivity.clamp(0, 9));
                }
                "sfx_volume" => {
                    let value = take_value(args, &mut i, inline, "-sfx_volume")?;
                    let volume: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid sfx volume '{value}'"))?;
                    cli.sfx_volume = Some(volume.clamp(0, 15));
                }
                "music_volume" => {
                    let value = take_value(args, &mut i, inline, "-music_volume")?;
                    let volume: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid music volume '{value}'"))?;
                    cli.music_volume = Some(volume.clamp(0, 15));
                }
                "skill" => {
                    let value = take_value(args, &mut i, inline, "-skill")?;
                    cli.skill = Some(parse_skill(&value)?);
                }
                "warp" => {
                    let first = take_value(args, &mut i, inline, "-warp")?;
                    if is_map_label(&first) {
                        cli.warp = Some(WarpSpec::Named(normalize_map_label(&first)));
                    } else if let Ok(first_num) = first.parse::<u32>() {
                        let second = args
                            .get(i + 1)
                            .filter(|arg| !arg.starts_with('-'))
                            .and_then(|arg| arg.parse::<u32>().ok());
                        if second.is_some() {
                            i += 1;
                        }
                        cli.warp = Some(WarpSpec::Numeric {
                            first: first_num,
                            second,
                        });
                    } else {
                        return Err(format!(
                            "-warp expects a map label or number, got '{first}'"
                        ));
                    }
                    cli.episode = None;
                }
                "episode" => {
                    let value = take_value(args, &mut i, inline, "-episode")?;
                    let episode: u32 = value
                        .parse()
                        .map_err(|_| format!("invalid episode '{value}'"))?;
                    if !(1..=4).contains(&episode) {
                        return Err("-episode must be between 1 and 4".into());
                    }
                    cli.episode = Some(episode);
                    cli.warp = None;
                }
                "file" => {
                    if let Some(value) = inline {
                        cli.pwads.push(PathBuf::from(value));
                    } else {
                        let mut consumed = false;
                        while let Some(arg) = args.get(i + 1) {
                            if arg.starts_with('-') {
                                break;
                            }
                            cli.pwads.push(PathBuf::from(arg));
                            i += 1;
                            consumed = true;
                        }
                        if !consumed {
                            return Err("-file expects at least one WAD path".into());
                        }
                    }
                }
                "iwad" => {
                    let value = take_value(args, &mut i, inline, "-iwad")?;
                    cli.wad = Some(PathBuf::from(value));
                }
                "config" => {
                    let value = take_value(args, &mut i, inline, "-config")?;
                    cli.config = Some(PathBuf::from(value));
                }
                "playdemo" | "play-demo" => {
                    cli.play_demo = Some(take_value(args, &mut i, inline, "-playdemo")?);
                    cli.timedemo = None;
                }
                "timedemo" => {
                    cli.timedemo = Some(take_value(args, &mut i, inline, "-timedemo")?);
                    cli.play_demo = None;
                }
                "nomonsters" => cli.nomonsters = true,
                "fast" => cli.fast = true,
                "respawn" => cli.respawn = true,
                "nosound" | "no-sound" | "nosfx" => cli.nosound = true,
                "2" | "3" | "4" if inline.is_none() => {
                    let factor = key.parse::<u32>().unwrap_or(1);
                    cli.width = Some(320 * factor);
                    cli.height = Some(200 * factor);
                    cli.legacy_scale = Some(factor);
                }
                // Accepted legacy flags with no gameplay effect yet.
                "devparm" | "cdrom" | "timer" | "avg" | "statcopy" => {}
                other => return Err(format!("unknown option -{other}")),
            }
            i += 1;
            continue;
        }

        // A bare path is accepted as an IWAD for convenience.
        if cli.wad.is_none()
            && Path::new(raw)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wad"))
        {
            cli.wad = Some(PathBuf::from(raw));
            i += 1;
            continue;
        }
        return Err(format!("unexpected positional argument '{raw}'"));
    }
    Ok(cli)
}

/// Resolve a `-warp`/`-episode` request to a map lump name for `mode`.
pub fn resolve_start_map(cli: &CliArgs, mode: GameMode) -> Option<String> {
    if let Some(episode) = cli.episode {
        return if mode.is_commercial() {
            Some("MAP01".to_string())
        } else {
            Some(format!("E{episode}M1"))
        };
    }
    match &cli.warp {
        Some(WarpSpec::Named(name)) => Some(name.clone()),
        Some(WarpSpec::Numeric { first, second }) => {
            if mode.is_commercial() {
                Some(format!("MAP{:02}", (*first).clamp(1, 32)))
            } else {
                let episode = (*first).clamp(1, 4);
                let map = second.unwrap_or(1).clamp(1, 9);
                Some(format!("E{episode}M{map}"))
            }
        }
        None => None,
    }
}

/// Resolve experience defaults + CLI overrides into runtime settings.
pub fn resolve_settings(
    cli: &CliArgs,
    config: &Config,
    mode: GameMode,
) -> Result<RuntimeSettings, String> {
    let width = cli.width.unwrap_or(config.screen_width) as usize;
    let height = cli.height.unwrap_or(config.screen_height) as usize;
    let (width, height) = clamp_dimensions(width, height);
    let aspect = match cli.aspect {
        Some(aspect) => aspect,
        None => match config.aspect {
            AspectMode::Widescreen => AspectPolicy::Widescreen,
            AspectMode::Pillarbox43 => AspectPolicy::Pillarbox43,
        },
    };
    let screenblocks = cli.screenblocks.unwrap_or(config.screenblocks).clamp(3, 11);
    let detail = cli.detail.unwrap_or(config.detaillevel).clamp(0, 2);
    let max_fps = cli.max_fps.unwrap_or(config.max_fps).min(1000);
    Ok(RuntimeSettings {
        width,
        height,
        aspect,
        fullscreen: cli.fullscreen.unwrap_or(config.fullscreen),
        fit: cli.fit.unwrap_or(config.fit),
        max_fps,
        screenblocks,
        detail,
        show_messages: cli.show_messages.unwrap_or(config.show_messages),
        mouse_sensitivity: cli
            .mouse_sensitivity
            .unwrap_or(config.mouse_sensitivity)
            .clamp(0, 9),
        sfx_volume: cli.sfx_volume.unwrap_or(config.sfx_volume).clamp(0, 15),
        music_volume: cli.music_volume.unwrap_or(config.music_volume).clamp(0, 15),
        interpolate: cli.interpolate.unwrap_or(config.interpolate),
        skill: cli.skill.unwrap_or(Skill::Medium),
        start_map: resolve_start_map(cli, mode),
        play_demo: cli.play_demo.clone(),
        timedemo: cli.timedemo.clone(),
        nomonsters: cli.nomonsters,
        fast: cli.fast,
        respawn: cli.respawn,
        audio: !cli.nosound,
    })
}

/// Copy resolved settings back into a `.doomrc` config before saving.
pub fn apply_settings_to_config(settings: &RuntimeSettings, config: &mut Config) {
    config.screenblocks = settings.screenblocks;
    config.detaillevel = settings.detail;
    config.screen_width = settings.width as u32;
    config.screen_height = settings.height as u32;
    config.fullscreen = settings.fullscreen;
    config.fit = settings.fit;
    config.aspect = match settings.aspect {
        AspectPolicy::Widescreen => AspectMode::Widescreen,
        AspectPolicy::Pillarbox43 => AspectMode::Pillarbox43,
    };
    config.show_messages = settings.show_messages;
    config.mouse_sensitivity = settings.mouse_sensitivity;
    config.sfx_volume = settings.sfx_volume;
    config.music_volume = settings.music_volume;
    config.max_fps = settings.max_fps;
    config.interpolate = settings.interpolate;
}

/// Detect the game mode from the primary IWAD filename where possible, falling
/// back to map-lump presence for renamed files.
pub fn detect_game_mode(path: Option<&Path>, wads: &WadDirectory) -> GameMode {
    if let Some(name) = path.and_then(Path::file_name).and_then(|n| n.to_str()) {
        match name.to_ascii_lowercase().as_str() {
            "doom2f.wad" | "doom2.wad" | "plutonia.wad" | "tnt.wad" => {
                return GameMode::Commercial;
            }
            "doomu.wad" => return GameMode::Retail,
            "doom.wad" => return GameMode::Registered,
            "doom1.wad" => return GameMode::Shareware,
            _ => {}
        }
    }
    if wads.check_num_for_name("MAP01").is_some() {
        GameMode::Commercial
    } else if wads.check_num_for_name("E4M1").is_some() {
        GameMode::Retail
    } else if wads.check_num_for_name("E2M1").is_some() {
        GameMode::Registered
    } else {
        GameMode::Shareware
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_classic_and_modern_render_options() {
        let cli = parse_args(&args(&[
            "-warp",
            "2",
            "3",
            "-skill",
            "4",
            "-width",
            "800",
            "-height",
            "600",
            "-aspect",
            "pillarbox",
            "-fullscreen",
            "-fit",
            "integer",
            "-nomonsters",
            "-fast",
            "-respawn",
        ]))
        .unwrap();
        assert_eq!(
            cli.warp,
            Some(WarpSpec::Numeric {
                first: 2,
                second: Some(3)
            })
        );
        assert_eq!(cli.skill, Some(Skill::Hard));
        assert_eq!(cli.width, Some(800));
        assert_eq!(cli.height, Some(600));
        assert_eq!(cli.aspect, Some(AspectPolicy::Pillarbox43));
        assert_eq!(cli.fullscreen, Some(true));
        assert_eq!(cli.fit, Some(FitMode::Integer));
        assert!(cli.nomonsters && cli.fast && cli.respawn);
    }

    #[test]
    fn resolution_and_legacy_scale_flags_override_each_other_in_order() {
        let cli = parse_args(&args(&["-2"])).unwrap();
        assert_eq!((cli.width, cli.height), (Some(640), Some(400)));
        assert_eq!(cli.legacy_scale, Some(2));

        let cli = parse_args(&args(&[
            "-4",
            "-res",
            "800x600",
            "--width=1024",
            "--height=768",
        ]))
        .unwrap();
        assert_eq!((cli.width, cli.height), (Some(1024), Some(768)));
        assert_eq!(cli.legacy_scale, None);

        let cli = parse_args(&args(&["-res=1280x720"])).unwrap();
        assert_eq!((cli.width, cli.height), (Some(1280), Some(720)));
        assert_eq!(parse_resolution("1920X1080").unwrap(), (1920, 1080));
    }

    #[test]
    fn file_lists_until_next_flag_and_named_warp_normalizes() {
        let cli = parse_args(&args(&[
            "-file",
            "a.wad",
            "b.wad",
            "-warp",
            "map1",
            "-iwad",
            "doom.wad",
            "-config",
            "custom.cfg",
        ]))
        .unwrap();
        assert_eq!(
            cli.pwads,
            vec![PathBuf::from("a.wad"), PathBuf::from("b.wad")]
        );
        assert_eq!(cli.warp, Some(WarpSpec::Named("MAP01".into())));
        assert_eq!(cli.wad, Some(PathBuf::from("doom.wad")));
        assert_eq!(cli.config, Some(PathBuf::from("custom.cfg")));
    }

    #[test]
    fn settings_resolution_applies_config_overrides_and_clamps() {
        let config = Config {
            screen_width: 1280,
            screen_height: 720,
            screenblocks: 10,
            aspect: AspectMode::Pillarbox43,
            fullscreen: true,
            ..Config::default()
        };
        let cli = parse_args(&args(&["-warp", "4", "-skill", "5"])).unwrap();
        let settings = resolve_settings(&cli, &config, GameMode::Registered).unwrap();
        assert_eq!((settings.width, settings.height), (1280, 720));
        assert_eq!(settings.aspect, AspectPolicy::Pillarbox43);
        assert_eq!(settings.screenblocks, 10);
        assert!(settings.fullscreen);
        assert_eq!(settings.skill, Skill::Nightmare);
        assert_eq!(settings.start_map.as_deref(), Some("E4M1"));

        let cli = parse_args(&args(&["-res", "99999x99999", "-aspect", "wide"])).unwrap();
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Commercial).unwrap();
        assert_eq!(
            (settings.width, settings.height),
            (MAX_RENDER_WIDTH, MAX_RENDER_HEIGHT)
        );
        assert_eq!(settings.aspect, AspectPolicy::Widescreen);
    }

    #[test]
    fn commercial_numbered_warp_and_episode_resolution() {
        let cli = parse_args(&args(&["-warp", "7"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Commercial).as_deref(),
            Some("MAP07")
        );
        let cli = parse_args(&args(&["-warp", "2", "5"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E2M5")
        );
        let cli = parse_args(&args(&["-episode", "3"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E3M1")
        );
    }

    #[test]
    fn response_file_tokenizer_handles_quotes_and_expansion() {
        assert_eq!(
            split_response_tokens("-width 800 \"two words\" -warp E1M1"),
            vec!["-width", "800", "two words", "-warp", "E1M1"]
        );
        let tmp =
            std::env::temp_dir().join(format!("doom-cli-response-{}.txt", std::process::id()));
        fs::write(&tmp, "-skill 3\n-res 800x600\n").unwrap();
        let expanded =
            expand_response_files(&args(&[&format!("@{}", tmp.display()), "-nomonsters"])).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(
            expanded,
            vec!["-skill", "3", "-res", "800x600", "-nomonsters"]
        );
        let cli = parse_args(&expanded).unwrap();
        assert_eq!(cli.skill, Some(Skill::Medium));
        assert_eq!((cli.width, cli.height), (Some(800), Some(600)));
        assert!(cli.nomonsters);
    }

    #[test]
    fn nosound_flag_disables_audio_only() {
        let cli = parse_args(&args(&["-nosound", "-warp", "E1M1"])).unwrap();
        assert!(cli.nosound);
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Registered).unwrap();
        assert!(!settings.audio);
        assert_eq!(settings.start_map.as_deref(), Some("E1M1"));
        let cli = parse_args(&args(&["-warp", "E1M1"])).unwrap();
        assert!(
            resolve_settings(&cli, &Config::default(), GameMode::Registered)
                .unwrap()
                .audio
        );
    }

    #[test]
    fn config_round_trip_preserves_extended_settings() {
        let config = Config {
            aspect: AspectMode::Pillarbox43,
            max_fps: 75,
            interpolate: true,
            ..Config::default()
        };
        let parsed = Config::parse(&config.to_text());
        assert_eq!(parsed, config);
    }
}
