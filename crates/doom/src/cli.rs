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
use doom_engine::game::{GameMode, MAXPLAYERS, Skill};
use doom_engine::net::DEFAULT_DOOM_PORT;
use doom_engine::render::AspectPolicy;
use doom_platform::FitMode;
use doom_platform::paths::{AspectMode, Config, FilterMode, InputBindings, RendererBackend};

/// Requested starting map before the IWAD game mode is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarpSpec {
    /// Explicit map lump name such as `E1M1` or `MAP01`.
    Named(String),
    /// Numeric `-warp` arguments (`-warp 1 2` on Doom 1, `-warp 7` on Doom 2).
    Numeric { first: u32, second: Option<u32> },
}

/// Parsed `-net <consoleplayer> <host>...` argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetCliArgs {
    pub consoleplayer: usize,
    pub hosts: Vec<String>,
}

/// Resolved network-game options for a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetOptions {
    pub consoleplayer: usize,
    /// Remote hosts (excluding self), in node 1.. order.
    pub hosts: Vec<String>,
    pub port: u16,
    pub ticdup: i32,
    pub extratic: bool,
    /// `0` = cooperative, `1` = deathmatch, `2` = altdeath.
    pub deathmatch: i32,
    /// Deathmatch level timer in minutes (`-timer N`, `-avg` = 20).
    pub timer_minutes: Option<u16>,
}

impl NetOptions {
    pub fn numnodes(&self) -> usize {
        self.hosts.len() + 1
    }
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
    pub renderer: Option<RendererBackend>,
    pub filter: Option<FilterMode>,
    pub mouselook: Option<bool>,
    pub mouselook_invert: Option<bool>,
    pub mouselook_sensitivity: Option<i32>,
    pub play_demo: Option<String>,
    pub timedemo: Option<String>,
    pub nomonsters: bool,
    pub fast: bool,
    pub respawn: bool,
    pub nosound: bool,
    pub legacy_scale: Option<u32>,
    /// Raw `-loadgame <arg>` argument (stored verbatim; first char is the slot
    /// in C, or callers may treat it as a save path).
    pub loadgame: Option<String>,
    /// Raw `-record <name>` argument (C appends `.lmp`).
    pub record: Option<String>,
    /// `-maxdemo <N>` size in KiB.
    pub max_demo_kb: Option<u32>,
    /// `-turbo [scale]` clamped to 10..=400; `None` means default 100%.
    pub turbo_scale: Option<i32>,
    /// Canonical `-preset` name (e.g. `800x600`) when selected on the CLI.
    pub screen_preset: Option<String>,
    pub net: Option<NetCliArgs>,
    pub net_port: Option<u16>,
    pub ticdup: Option<i32>,
    pub extratic: bool,
    pub deathmatch: bool,
    pub altdeath: bool,
    pub timer_minutes: Option<u16>,
    pub avg: bool,
    pub nocapture: bool,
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
    pub loadgame: Option<String>,
    pub record: Option<String>,
    pub max_demo_kb: u32,
    pub max_demo_bytes: usize,
    pub turbo_scale: i32,
    pub usegamma: i32,
    pub key_bindings: InputBindings,
    pub mouseb_fire: i32,
    pub mouseb_strafe: i32,
    pub mouseb_forward: i32,
    pub use_mouse: bool,
    pub snd_channels: i32,
    pub screen_preset: Option<String>,
    pub net: Option<NetOptions>,
    pub capture_mouse: bool,
    pub renderer: RendererBackend,
    pub filter: FilterMode,
    pub mouselook: bool,
    pub mouselook_invert: bool,
    pub mouselook_sensitivity: i32,
}

pub const MIN_RENDER_WIDTH: usize = 64;
pub const MAX_RENDER_WIDTH: usize = 7680;
pub const MIN_RENDER_HEIGHT: usize = 48;
pub const MAX_RENDER_HEIGHT: usize = 4320;

/// Default demo recording buffer size (`G_RecordDemo`: `maxsize = 0x20000`).
pub const DEFAULT_MAX_DEMO_BYTES: usize = 0x20000;
/// Default `-maxdemo` size in KiB.
pub const DEFAULT_MAX_DEMO_KB: u32 = (DEFAULT_MAX_DEMO_BYTES / 1024) as u32;
pub const DEFAULT_TURBO_SCALE: i32 = 100;
pub const MIN_TURBO_SCALE: i32 = 10;
pub const MAX_TURBO_SCALE: i32 = 400;

/// C `d_main.c` `-file` registered-IWAD lump check list (23 entries, including
/// the original duplicate `e3m3` and missing `e3m2` typo).
pub const REGISTERED_LUMP_CHECK: [&str; 23] = [
    "e2m1", "e2m2", "e2m3", "e2m4", "e2m5", "e2m6", "e2m7", "e2m8", "e2m9", "e3m1", "e3m3", "e3m3",
    "e3m4", "e3m5", "e3m6", "e3m7", "e3m8", "e3m9", "dphoof", "bfgga0", "heada1", "cybra1",
    "spida1d1",
];

/// C `d_main.c` modified-game validation (shareware `-file` rejection and the
/// registered 23-lump authenticity check).
pub fn validate_modified_game(
    mode: GameMode,
    wads: &WadDirectory,
    modified: bool,
) -> Result<(), String> {
    if !modified {
        return Ok(());
    }
    if mode == GameMode::Shareware {
        return Err("You cannot -file with the shareware version. Register!".into());
    }
    if mode == GameMode::Registered {
        for name in REGISTERED_LUMP_CHECK {
            if wads.check_num_for_name(name).is_none() {
                return Err("This is not the registered version.".into());
            }
        }
    }
    Ok(())
}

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

/// Parse a `-preset` video resolution name, returning `(width, height)`.
///
/// Canonical presets cover classic 4:3 modes, 16:9/16:10/ultrawide, common
/// Retina panel resolutions (`2560x1600`, `2880x1800`, `3024x1964`,
/// `3456x2234`, `5120x2880`, `6016x3384`) and 4K-8K (`3840x2160`,
/// `3840x2400`, `7680x4320`). Common aliases (`720p`, `1080p`, `1440p`, `4k`,
/// `5k`, `6k`, `8k`, `qhd`, `uhd`, `wxga`, `wxga+`, `16:10-1280x800`, ...)
/// are accepted as well.
pub fn parse_screen_preset(text: &str) -> Result<(u32, u32), String> {
    let normalized = text
        .trim()
        .to_ascii_lowercase()
        .replace(' ', "")
        .replace('_', "-")
        .replace(['*', ','], "x");
    let stripped = normalized
        .strip_prefix("16:10-")
        .or_else(|| normalized.strip_prefix("16:10:"))
        .unwrap_or(&normalized);
    let size = match stripped {
        "320x200" | "classic" => (320, 200),
        "640x400" | "2x" | "double" => (640, 400),
        "800x600" | "svga" => (800, 600),
        "1024x768" | "xga" => (1024, 768),
        "1280x720" | "720p" | "hd" => (1280, 720),
        "1280x800" | "wxga" | "16:10" => (1280, 800),
        "1440x900" | "wxga+" => (1440, 900),
        "1600x1200" | "uxga" => (1600, 1200),
        "1920x1080" | "1080p" | "fhd" => (1920, 1080),
        "1920x1200" | "wuxga" => (1920, 1200),
        "2560x1080" | "uwfhd" | "ultrawide" => (2560, 1080),
        "2560x1440" | "1440p" | "qhd" => (2560, 1440),
        "2560x1600" | "wqxga" => (2560, 1600),
        "2880x1800" => (2880, 1800),
        "3024x1964" => (3024, 1964),
        "3456x2234" => (3456, 2234),
        "3840x2160" | "2160p" | "4k" | "uhd" => (3840, 2160),
        "3840x2400" => (3840, 2400),
        "5120x2880" | "5k" => (5120, 2880),
        "6016x3384" | "6k" => (6016, 3384),
        "7680x4320" | "8k" => (7680, 4320),
        "16:9" => (1280, 720),
        _ => {
            return Err(format!(
                "unknown preset '{text}' (expected a resolution such as 320x200, 640x400, 800x600, 1024x768, 1280x720, 1920x1080, 2560x1600, 3840x2160, or 7680x4320)"
            ));
        }
    };
    Ok(size)
}

/// C `atoi` semantics: optional whitespace/sign, leading decimal digits,
/// stopping at the first invalid character; no digits yields 0.
fn c_atoi(text: &str) -> i32 {
    let text = text.trim_start();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let mut value: i64 = 0;
    let mut any = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        any = true;
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(bytes[index] - b'0'));
        index += 1;
    }
    if !any {
        return 0;
    }
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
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

fn skip_optional_value(args: &[String], index: &mut usize, inline: Option<&str>) {
    if inline.is_some() {
        return;
    }
    if let Some(next) = args.get(*index + 1)
        && !next.starts_with('-')
    {
        *index += 1;
    }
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
                    cli.screen_preset = None;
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
                    cli.screen_preset = None;
                }
                "res" | "resolution" => {
                    let value = take_value(args, &mut i, inline, "-res")?;
                    let (width, height) = parse_resolution(&value)?;
                    cli.width = Some(width);
                    cli.height = Some(height);
                    cli.legacy_scale = None;
                    cli.screen_preset = None;
                }
                "preset" => {
                    let value = take_value(args, &mut i, inline, "-preset")?;
                    let (width, height) = parse_screen_preset(&value)?;
                    cli.width = Some(width);
                    cli.height = Some(height);
                    cli.legacy_scale = None;
                    cli.screen_preset = Some(format!("{width}x{height}"));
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
                "renderer" | "backend" => {
                    let value = take_value(args, &mut i, inline, "-renderer")?;
                    cli.renderer = Some(RendererBackend::parse(&value).ok_or_else(|| {
                        format!("unknown renderer '{value}' (expected software or gpu)")
                    })?);
                }
                "filter" => {
                    let value = take_value(args, &mut i, inline, "-filter")?;
                    cli.filter = Some(FilterMode::parse(&value).ok_or_else(|| {
                        format!(
                            "unknown filter '{value}' (expected nearest, sharp, crt, scanlines, green, or amber)"
                        )
                    })?);
                }
                "mouselook" => {
                    cli.mouselook = Some(match inline {
                        Some(v) => parse_bool_value(v)
                            .ok_or_else(|| format!("invalid boolean for -mouselook: '{v}'"))?,
                        None => true,
                    });
                }
                "nomouselook" | "no-mouselook" => cli.mouselook = Some(false),
                "mouselook_invert" | "invert_y" | "mouselook-invert" => {
                    cli.mouselook_invert = Some(match inline {
                        Some(v) => parse_bool_value(v).ok_or_else(|| {
                            format!("invalid boolean for -mouselook_invert: '{v}'")
                        })?,
                        None => true,
                    });
                }
                "nomouselook_invert" | "no-invert-y" | "no-mouselook-invert" => {
                    cli.mouselook_invert = Some(false);
                }
                "mouselook_sensitivity" | "look_sensitivity" => {
                    let value = take_value(args, &mut i, inline, "-mouselook_sensitivity")?;
                    let sensitivity: i32 = value
                        .parse()
                        .map_err(|_| format!("invalid mouselook sensitivity '{value}'"))?;
                    cli.mouselook_sensitivity = Some(sensitivity.clamp(0, 9));
                }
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
                }
                "episode" => {
                    let value = take_value(args, &mut i, inline, "-episode")?;
                    let episode: u32 = value
                        .parse()
                        .map_err(|_| format!("invalid episode '{value}'"))?;
                    cli.episode = Some(episode);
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
                "loadgame" => {
                    cli.loadgame = Some(take_value(args, &mut i, inline, "-loadgame")?);
                }
                "record" => {
                    cli.record = Some(take_value(args, &mut i, inline, "-record")?);
                }
                "maxdemo" => {
                    let value = take_value(args, &mut i, inline, "-maxdemo")?;
                    let kb: i64 = value.trim().parse().map_err(|_| {
                        format!("-maxdemo expects a non-negative number, got '{value}'")
                    })?;
                    if kb < 0 || kb > i64::from(u32::MAX) {
                        return Err(format!("-maxdemo out of range: '{value}'"));
                    }
                    cli.max_demo_kb = Some(kb as u32);
                }
                "turbo" => {
                    let mut scale = 200i32;
                    if let Some(value) = inline {
                        if !value.is_empty() {
                            scale = c_atoi(value);
                        }
                    } else if let Some(next) = args.get(i + 1)
                        && !next.starts_with('-')
                    {
                        scale = c_atoi(next);
                        i += 1;
                    }
                    cli.turbo_scale = Some(scale.clamp(MIN_TURBO_SCALE, MAX_TURBO_SCALE));
                }
                "nomonsters" => cli.nomonsters = true,
                "fast" => cli.fast = true,
                "respawn" => cli.respawn = true,
                "nosound" | "no-sound" | "nosfx" => cli.nosound = true,
                "nocapture" | "no-capture" | "nomousecapture" => cli.nocapture = true,
                "deathmatch" => cli.deathmatch = true,
                "altdeath" => cli.altdeath = true,
                "extratic" => cli.extratic = true,
                "avg" => cli.avg = true,
                "port" => {
                    let value = take_value(args, &mut i, inline, "-port")?;
                    let port: u16 = value
                        .trim()
                        .parse()
                        .map_err(|_| format!("invalid network port '{value}'"))?;
                    if port == 0 {
                        return Err("network port must be non-zero".into());
                    }
                    cli.net_port = Some(port);
                }
                "dup" => {
                    let value = take_value(args, &mut i, inline, "-dup")?;
                    let dup: i32 = value
                        .trim()
                        .parse()
                        .map_err(|_| format!("invalid -dup value '{value}'"))?;
                    cli.ticdup = Some(dup.clamp(1, 9));
                }
                "timer" => {
                    let value = take_value(args, &mut i, inline, "-timer")?;
                    let minutes: u16 = value
                        .trim()
                        .parse()
                        .map_err(|_| format!("invalid -timer minutes '{value}'"))?;
                    cli.timer_minutes = Some(minutes);
                }
                "net" => {
                    let player_token = if let Some(v) = inline {
                        v.to_string()
                    } else {
                        let next = args
                            .get(i + 1)
                            .ok_or_else(|| "missing player number for -net".to_string())?;
                        if next.starts_with('-') {
                            return Err("missing player number for -net".into());
                        }
                        i += 1;
                        next.clone()
                    };
                    let player_num: usize = player_token
                        .trim()
                        .parse()
                        .map_err(|_| format!("invalid -net player number '{player_token}'"))?;
                    if !(1..=MAXPLAYERS).contains(&player_num) {
                        return Err(format!(
                            "-net player number must be 1..={MAXPLAYERS}, got {player_num}"
                        ));
                    }
                    let mut hosts = Vec::new();
                    while let Some(next) = args.get(i + 1)
                        && !next.starts_with('-')
                    {
                        hosts.push(next.clone());
                        i += 1;
                    }
                    if hosts.is_empty() {
                        return Err("-net expects at least one remote host".into());
                    }
                    if hosts.len() + 1 > MAXPLAYERS {
                        return Err(format!("-net supports at most {MAXPLAYERS} players/nodes"));
                    }
                    let consoleplayer = player_num - 1;
                    if consoleplayer > hosts.len() {
                        return Err(format!(
                            "-net player {player_num} out of range for {} nodes",
                            hosts.len() + 1
                        ));
                    }
                    cli.net = Some(NetCliArgs {
                        consoleplayer,
                        hosts,
                    });
                }
                "2" | "3" | "4" if inline.is_none() => {
                    let factor = key.parse::<u32>().unwrap_or(1);
                    cli.width = Some(320 * factor);
                    cli.height = Some(200 * factor);
                    cli.legacy_scale = Some(factor);
                    cli.screen_preset = None;
                }
                // Accepted legacy flags with no gameplay effect yet.
                "devparm" | "nodraw" | "noblit" | "debugfile" | "cdrom" | "shdev" | "regdev"
                | "comdev" => {}
                "statcopy" => {
                    skip_optional_value(args, &mut i, inline);
                }
                "wart" => {
                    if inline.is_none() {
                        let mut consumed = 0usize;
                        while consumed < 2
                            && let Some(next) = args.get(i + 1)
                            && !next.starts_with('-')
                        {
                            i += 1;
                            consumed += 1;
                        }
                    }
                }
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

fn max_episode_for_mode(mode: GameMode) -> u32 {
    match mode {
        GameMode::Shareware => 1,
        GameMode::Retail => 4,
        _ => 3,
    }
}

fn clamp_episode(mode: GameMode, episode: u32) -> u32 {
    episode.clamp(1, max_episode_for_mode(mode))
}

fn default_start_map(mode: GameMode) -> &'static str {
    if mode.is_commercial() {
        "MAP01"
    } else {
        "E1M1"
    }
}

fn parse_episode_map_label(name: &str) -> Option<(u32, u32)> {
    let bytes = name.as_bytes();
    if bytes.len() == 4 && bytes[0] == b'E' && bytes[2] == b'M' {
        let episode = (bytes[1] as char).to_digit(10)?;
        let map = (bytes[3] as char).to_digit(10)?;
        return Some((episode, map));
    }
    None
}

fn parse_commercial_map_label(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("MAP")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u32>().ok()
}

fn resolve_warp(warp: &WarpSpec, mode: GameMode) -> String {
    match warp {
        WarpSpec::Named(name) => {
            let normalized = normalize_map_label(name);
            if mode.is_commercial() {
                if let Some(map) = parse_commercial_map_label(&normalized) {
                    return format!("MAP{:02}", map.clamp(1, 32));
                }
                normalized
            } else {
                if let Some((episode, map)) = parse_episode_map_label(&normalized) {
                    return format!("E{}M{}", clamp_episode(mode, episode), map.clamp(1, 9));
                }
                normalized
            }
        }
        WarpSpec::Numeric { first, second } => {
            if mode.is_commercial() {
                format!("MAP{:02}", (*first).clamp(1, 32))
            } else {
                let episode = clamp_episode(mode, *first);
                let map = second.unwrap_or(1).clamp(1, 9);
                format!("E{episode}M{map}")
            }
        }
    }
}

/// Resolve a `-warp`/`-episode`/`-skill` request to a map lump name for `mode`.
///
/// Precedence matches C `d_main.c`: `-warp` always wins over `-episode`
/// regardless of argument order, then `-episode`, then the implicit autostart
/// of the default map (`E1M1`/`MAP01`) for `-skill` or `-record`. Episode and
/// map numbers are clamped exactly as `G_InitNew` does for each game mode.
pub fn resolve_start_map(cli: &CliArgs, mode: GameMode) -> Option<String> {
    if let Some(warp) = &cli.warp {
        return Some(resolve_warp(warp, mode));
    }
    if let Some(episode) = cli.episode {
        return if mode.is_commercial() {
            Some("MAP01".to_string())
        } else {
            Some(format!("E{}M1", clamp_episode(mode, episode)))
        };
    }
    if cli.skill.is_some() || cli.record.is_some() || cli.net.is_some() {
        return Some(default_start_map(mode).to_string());
    }
    None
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
    let bindings = config.bindings();
    let max_demo_kb = cli.max_demo_kb.unwrap_or(DEFAULT_MAX_DEMO_KB);
    let max_demo_bytes = (max_demo_kb as usize).saturating_mul(1024);
    if cli.net.is_some()
        && (cli.play_demo.is_some()
            || cli.timedemo.is_some()
            || cli.loadgame.is_some()
            || cli.record.is_some())
    {
        return Err("-net cannot be combined with -playdemo/-timedemo/-loadgame/-record".into());
    }
    let net = if let Some(net_cli) = &cli.net {
        let deathmatch = if cli.altdeath {
            2
        } else if cli.deathmatch {
            1
        } else {
            0
        };
        let timer_minutes = if deathmatch != 0 {
            if let Some(minutes) = cli.timer_minutes {
                Some(minutes)
            } else if cli.avg {
                Some(20)
            } else {
                None
            }
        } else {
            None
        };
        Some(NetOptions {
            consoleplayer: net_cli.consoleplayer,
            hosts: net_cli.hosts.clone(),
            port: cli.net_port.unwrap_or(DEFAULT_DOOM_PORT),
            ticdup: cli.ticdup.unwrap_or(1),
            extratic: cli.extratic,
            deathmatch,
            timer_minutes,
        })
    } else {
        None
    };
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
        loadgame: cli.loadgame.clone(),
        record: cli.record.clone(),
        max_demo_kb,
        max_demo_bytes,
        turbo_scale: cli
            .turbo_scale
            .unwrap_or(DEFAULT_TURBO_SCALE)
            .clamp(MIN_TURBO_SCALE, MAX_TURBO_SCALE),
        usegamma: config.usegamma.clamp(0, 4),
        key_bindings: bindings.clone(),
        mouseb_fire: bindings.mouseb_fire,
        mouseb_strafe: bindings.mouseb_strafe,
        mouseb_forward: bindings.mouseb_forward,
        use_mouse: bindings.use_mouse,
        snd_channels: config.snd_channels.clamp(1, 8),
        screen_preset: cli.screen_preset.clone(),
        net,
        capture_mouse: if cli.nocapture {
            false
        } else {
            config.capture_mouse
        },
        renderer: cli.renderer.unwrap_or(config.renderer),
        filter: cli.filter.unwrap_or(config.filter),
        mouselook: cli.mouselook.unwrap_or(config.mouselook),
        mouselook_invert: cli.mouselook_invert.unwrap_or(config.mouselook_invert),
        mouselook_sensitivity: cli
            .mouselook_sensitivity
            .unwrap_or(config.mouselook_sensitivity)
            .clamp(0, 9),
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
    config.capture_mouse = settings.capture_mouse;
    config.renderer = settings.renderer;
    config.filter = settings.filter;
    config.mouselook = settings.mouselook;
    config.mouselook_invert = settings.mouselook_invert;
    config.mouselook_sensitivity = settings.mouselook_sensitivity.clamp(0, 9);
    let mut bindings = settings.key_bindings.clone();
    bindings.mouseb_fire = settings.mouseb_fire;
    bindings.mouseb_strafe = settings.mouseb_strafe;
    bindings.mouseb_forward = settings.mouseb_forward;
    bindings.use_mouse = settings.use_mouse;
    config.set_bindings(&bindings);
    config.usegamma = settings.usegamma.clamp(0, 4);
    config.snd_channels = settings.snd_channels.clamp(1, 8);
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
    fn m8_renderer_filter_and_mouselook_flags_parse_and_resolve() {
        let defaults = resolve_settings(
            &parse_args(&args(&[])).unwrap(),
            &Config::default(),
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!(defaults.renderer, RendererBackend::Software);
        assert_eq!(defaults.filter, FilterMode::Nearest);
        assert!(!defaults.mouselook);
        assert!(!defaults.mouselook_invert);
        assert_eq!(defaults.mouselook_sensitivity, 5);

        let cli = parse_args(&args(&[
            "-renderer",
            "gpu",
            "-filter=sharp-bilinear",
            "-mouselook",
            "-mouselook_invert",
            "-mouselook_sensitivity",
            "8",
        ]))
        .unwrap();
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Registered).unwrap();
        assert_eq!(settings.renderer, RendererBackend::Gpu);
        assert_eq!(settings.filter, FilterMode::Sharp);
        assert!(settings.mouselook);
        assert!(settings.mouselook_invert);
        assert_eq!(settings.mouselook_sensitivity, 8);

        // Config GPU/Amber defaults can be switched back to software/CRT
        // (and every filter alias parses) through CLI overrides.
        for (name, expected) in [
            ("nearest", FilterMode::Nearest),
            ("sharp", FilterMode::Sharp),
            ("crt", FilterMode::Crt),
            ("scanlines", FilterMode::Scanlines),
            ("green", FilterMode::Green),
            ("amber", FilterMode::Amber),
        ] {
            let cli = parse_args(&args(&["-filter", name])).unwrap();
            let settings =
                resolve_settings(&cli, &Config::default(), GameMode::Registered).unwrap();
            assert_eq!(settings.filter, expected);
        }
        let cli = parse_args(&args(&[
            "-renderer",
            "software",
            "-filter",
            "crt",
            "-nomouselook",
            "-mouselook_invert=0",
        ]))
        .unwrap();
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Registered).unwrap();
        assert_eq!(settings.renderer, RendererBackend::Software);
        assert_eq!(settings.filter, FilterMode::Crt);
        assert!(!settings.mouselook);
        assert!(!settings.mouselook_invert);

        // Config provides defaults and CLI overrides them; apply round-trips.
        let config = Config {
            renderer: RendererBackend::Gpu,
            filter: FilterMode::Amber,
            mouselook: true,
            mouselook_invert: true,
            mouselook_sensitivity: 3,
            ..Config::default()
        };
        let settings = resolve_settings(
            &parse_args(&args(&["-filter", "scanlines", "-mouselook=0"])).unwrap(),
            &config,
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!(settings.renderer, RendererBackend::Gpu);
        assert_eq!(settings.filter, FilterMode::Scanlines);
        assert!(!settings.mouselook);
        assert!(settings.mouselook_invert);
        assert_eq!(settings.mouselook_sensitivity, 3);
        let mut out = Config::default();
        apply_settings_to_config(&settings, &mut out);
        assert_eq!(out.renderer, RendererBackend::Gpu);
        assert_eq!(out.filter, FilterMode::Scanlines);
        assert!(!out.mouselook);
        assert!(out.mouselook_invert);
        assert_eq!(out.mouselook_sensitivity, 3);

        for bad in ["-renderer vulkan", "-filter bogus", "-mouselook=maybe"] {
            assert!(parse_args(&args(&[bad])).is_err(), "flag {bad}");
        }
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
        // Registered mode clamps episode 4 to 3 (G_InitNew).
        assert_eq!(settings.start_map.as_deref(), Some("E3M1"));
        let retail = resolve_settings(&cli, &Config::default(), GameMode::Retail).unwrap();
        assert_eq!(retail.start_map.as_deref(), Some("E4M1"));

        let cli = parse_args(&args(&["-res", "99999x99999", "-aspect", "wide"])).unwrap();
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Commercial).unwrap();
        assert_eq!(
            (settings.width, settings.height),
            (MAX_RENDER_WIDTH, MAX_RENDER_HEIGHT)
        );
        assert_eq!(settings.aspect, AspectPolicy::Widescreen);
        // Retina/high-DPI panel sizes beyond the old 4K height cap survive.
        for (w, h) in [(3024, 1964), (3456, 2234), (6016, 3384), (7680, 4320)] {
            let cli = parse_args(&args(&["-res", &format!("{w}x{h}")])).unwrap();
            let settings =
                resolve_settings(&cli, &Config::default(), GameMode::Commercial).unwrap();
            assert_eq!((settings.width, settings.height), (w, h));
        }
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
    fn interpolation_is_enabled_by_default_and_can_be_disabled() {
        let config = Config::default();
        let cli = parse_args(&args(&[])).unwrap();
        let settings = resolve_settings(&cli, &config, GameMode::Registered).unwrap();
        assert!(settings.interpolate);

        let cli = parse_args(&args(&["-nointerpolate"])).unwrap();
        let settings = resolve_settings(&cli, &config, GameMode::Registered).unwrap();
        assert!(!settings.interpolate);

        let cli = parse_args(&args(&["-interpolate=0"])).unwrap();
        let settings = resolve_settings(&cli, &config, GameMode::Registered).unwrap();
        assert!(!settings.interpolate);

        let disabled = Config {
            interpolate: false,
            ..Config::default()
        };
        let cli = parse_args(&args(&[])).unwrap();
        let settings = resolve_settings(&cli, &disabled, GameMode::Registered).unwrap();
        assert!(!settings.interpolate);
        let cli = parse_args(&args(&["-interpolate"])).unwrap();
        let settings = resolve_settings(&cli, &disabled, GameMode::Registered).unwrap();
        assert!(settings.interpolate);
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

    #[test]
    fn parses_record_loadgame_maxdemo_turbo_and_preset_flags() {
        let cli = parse_args(&args(&[
            "-loadgame",
            "3",
            "-record",
            "run1",
            "-maxdemo",
            "256",
            "-turbo",
            "150",
            "-preset",
            "1280x800",
        ]))
        .unwrap();
        assert_eq!(cli.loadgame.as_deref(), Some("3"));
        assert_eq!(cli.record.as_deref(), Some("run1"));
        assert_eq!(cli.max_demo_kb, Some(256));
        assert_eq!(cli.turbo_scale, Some(150));
        assert_eq!(cli.screen_preset.as_deref(), Some("1280x800"));
        assert_eq!((cli.width, cli.height), (Some(1280), Some(800)));
        assert_eq!(cli.legacy_scale, None);

        // -turbo without an argument uses C's 200% default.
        let cli = parse_args(&args(&["-turbo", "-skill", "3"])).unwrap();
        assert_eq!(cli.turbo_scale, Some(200));
        assert_eq!(cli.skill, Some(Skill::Medium));
        // C atoi semantics and 10..400 clamps.
        assert_eq!(
            parse_args(&args(&["-turbo", "5"])).unwrap().turbo_scale,
            Some(10)
        );
        assert_eq!(
            parse_args(&args(&["-turbo", "9999"])).unwrap().turbo_scale,
            Some(400)
        );
        assert_eq!(
            parse_args(&args(&["-turbo", "12abc"])).unwrap().turbo_scale,
            Some(12)
        );
        assert_eq!(
            parse_args(&args(&["-turbo", "bogus"])).unwrap().turbo_scale,
            Some(10)
        );
        assert_eq!(
            parse_args(&args(&["-turbo=250"])).unwrap().turbo_scale,
            Some(250)
        );
        assert_eq!(
            parse_args(&args(&["-maxdemo", "0"])).unwrap().max_demo_kb,
            Some(0)
        );
        assert!(parse_args(&args(&["-maxdemo", "-1"])).is_err());
    }

    #[test]
    fn presets_and_resolution_overrides_are_order_dependent() {
        assert_eq!(parse_screen_preset("320x200").unwrap(), (320, 200));
        assert_eq!(parse_screen_preset("640x400").unwrap(), (640, 400));
        assert_eq!(parse_screen_preset("800x600").unwrap(), (800, 600));
        assert_eq!(parse_screen_preset("1024x768").unwrap(), (1024, 768));
        assert_eq!(parse_screen_preset("1280x720").unwrap(), (1280, 720));
        assert_eq!(parse_screen_preset("1920x1080").unwrap(), (1920, 1080));
        assert_eq!(parse_screen_preset("1280x800").unwrap(), (1280, 800));
        assert_eq!(parse_screen_preset("1440x900").unwrap(), (1440, 900));
        assert_eq!(parse_screen_preset("1600x1200").unwrap(), (1600, 1200));
        assert_eq!(parse_screen_preset("1920x1200").unwrap(), (1920, 1200));
        assert_eq!(parse_screen_preset("2560x1080").unwrap(), (2560, 1080));
        assert_eq!(parse_screen_preset("2560x1440").unwrap(), (2560, 1440));
        assert_eq!(parse_screen_preset("2560x1600").unwrap(), (2560, 1600));
        assert_eq!(parse_screen_preset("2880x1800").unwrap(), (2880, 1800));
        assert_eq!(parse_screen_preset("3024x1964").unwrap(), (3024, 1964));
        assert_eq!(parse_screen_preset("3456x2234").unwrap(), (3456, 2234));
        assert_eq!(parse_screen_preset("3840x2160").unwrap(), (3840, 2160));
        assert_eq!(parse_screen_preset("5120x2880").unwrap(), (5120, 2880));
        assert_eq!(parse_screen_preset("6016x3384").unwrap(), (6016, 3384));
        assert_eq!(parse_screen_preset("7680x4320").unwrap(), (7680, 4320));
        assert_eq!(parse_screen_preset("16:10").unwrap(), (1280, 800));
        assert_eq!(parse_screen_preset("16:10-1280x800").unwrap(), (1280, 800));
        assert_eq!(parse_screen_preset("16:10_1440x900").unwrap(), (1440, 900));
        assert_eq!(parse_screen_preset("720p").unwrap(), (1280, 720));
        assert_eq!(parse_screen_preset("1080p").unwrap(), (1920, 1080));
        assert_eq!(parse_screen_preset("1440p").unwrap(), (2560, 1440));
        assert_eq!(parse_screen_preset("qhd").unwrap(), (2560, 1440));
        assert_eq!(parse_screen_preset("4k").unwrap(), (3840, 2160));
        assert_eq!(parse_screen_preset("uhd").unwrap(), (3840, 2160));
        assert_eq!(parse_screen_preset("5k").unwrap(), (5120, 2880));
        assert_eq!(parse_screen_preset("6k").unwrap(), (6016, 3384));
        assert_eq!(parse_screen_preset("8k").unwrap(), (7680, 4320));
        assert_eq!(parse_screen_preset("WXGA").unwrap(), (1280, 800));
        assert_eq!(parse_screen_preset("WXGA+").unwrap(), (1440, 900));
        assert!(parse_screen_preset("999x999").is_err());
        assert!(parse_screen_preset("nope").is_err());

        let cli = parse_args(&args(&["-preset", "800x600", "-res", "1024x768"])).unwrap();
        assert_eq!((cli.width, cli.height), (Some(1024), Some(768)));
        assert_eq!(cli.screen_preset, None);
        let cli = parse_args(&args(&["-4", "-preset", "800x600"])).unwrap();
        assert_eq!((cli.width, cli.height), (Some(800), Some(600)));
        assert_eq!(cli.legacy_scale, None);
        assert_eq!(cli.screen_preset.as_deref(), Some("800x600"));
        // -preset preserves the config/CLI aspect default unless -aspect is given.
        let settings = resolve_settings(&cli, &Config::default(), GameMode::Registered).unwrap();
        assert_eq!((settings.width, settings.height), (800, 600));
        assert_eq!(settings.screen_preset.as_deref(), Some("800x600"));
        assert_eq!(settings.aspect, AspectPolicy::Widescreen);
    }

    #[test]
    fn nocapture_flag_disables_mouse_capture() {
        let settings = resolve_settings(
            &parse_args(&args(&["-nocapture"])).unwrap(),
            &Config::default(),
            GameMode::Registered,
        )
        .unwrap();
        assert!(!settings.capture_mouse);
        let settings = resolve_settings(
            &parse_args(&args(&[])).unwrap(),
            &Config::default(),
            GameMode::Registered,
        )
        .unwrap();
        assert!(settings.capture_mouse);
    }

    #[test]
    fn parses_network_game_flags_and_resolves_options() {
        let cli = parse_args(&args(&[
            "-net",
            "2",
            "127.0.0.1:2342",
            "127.0.0.1:2343",
            "-port",
            "2344",
            "-dup",
            "12",
            "-extratic",
            "-deathmatch",
            "-altdeath",
            "-timer",
            "15",
            "-avg",
        ]))
        .unwrap_or_else(|e| panic!("unexpected parse error: {e}"));
        let net = cli.net.as_ref().expect("net args");
        assert_eq!(net.consoleplayer, 1);
        assert_eq!(net.hosts, ["127.0.0.1:2342", "127.0.0.1:2343"]);
        assert_eq!(cli.net_port, Some(2344));
        assert_eq!(cli.ticdup, Some(9));
        let settings =
            resolve_settings(&cli, &Config::default(), GameMode::Registered).expect("settings");
        let opts = settings.net.expect("net options");
        assert_eq!(opts.numnodes(), 3);
        assert_eq!(opts.consoleplayer, 1);
        assert_eq!(opts.port, 2344);
        assert_eq!(opts.ticdup, 9);
        assert!(opts.extratic);
        assert_eq!(opts.deathmatch, 2);
        assert_eq!(opts.timer_minutes, Some(15));
        // -net forces autostart at the default map.
        assert_eq!(settings.start_map.as_deref(), Some("E1M1"));

        // -avg supplies a 20 minute deathmatch timer.
        let cli = parse_args(&args(&[
            "-net",
            "1",
            "127.0.0.1:2342",
            "-deathmatch",
            "-avg",
        ]))
        .unwrap();
        let opts = resolve_settings(&cli, &Config::default(), GameMode::Registered)
            .unwrap()
            .net
            .unwrap();
        assert_eq!(opts.deathmatch, 1);
        assert_eq!(opts.timer_minutes, Some(20));
        assert_eq!(opts.port, DEFAULT_DOOM_PORT);
        assert_eq!(opts.ticdup, 1);

        // Invalid forms and conflicting modes are rejected.
        assert!(parse_args(&args(&["-net", "1"])).is_err());
        assert!(parse_args(&args(&["-net", "0", "remote"])).is_err());
        assert!(parse_args(&args(&["-net", "5", "a", "b", "c", "d"])).is_err());
        assert!(parse_args(&args(&["-net", "1", "a", "b", "c", "d"])).is_err());
        assert!(parse_args(&args(&["-port", "0"])).is_err());
        assert!(parse_args(&args(&["-timer", "x"])).is_err());
        let cli = parse_args(&args(&[
            "-net", "1", "remote", "-warp", "E1M1", "-record", "demo",
        ]))
        .unwrap();
        assert!(resolve_settings(&cli, &Config::default(), GameMode::Registered).is_err());
    }

    #[test]
    fn accepts_legacy_noop_flags_with_arguments_and_rejects_unknown() {
        let cli = parse_args(&args(&[
            "-nodraw",
            "-noblit",
            "-debugfile",
            "-deathmatch",
            "-altdeath",
            "-net",
            "1",
            "localhost",
            "-port",
            "2342",
            "-dup",
            "2",
            "-extratic",
            "-timer",
            "10",
            "-avg",
            "-cdrom",
            "-statcopy",
            "1234",
            "-shdev",
            "-regdev",
            "-comdev",
            "-wart",
            "1",
            "2",
            "-warp",
            "E1M1",
            "-skill",
            "3",
        ]))
        .unwrap();
        assert_eq!(cli.warp, Some(WarpSpec::Named("E1M1".into())));
        assert_eq!(cli.skill, Some(Skill::Medium));
        assert!(parse_args(&args(&["-totallyunknown"])).is_err());
    }

    #[test]
    fn warp_overrides_episode_regardless_of_order_and_modes_clamp() {
        let cli = parse_args(&args(&["-episode", "4", "-warp", "2", "3"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E2M3")
        );
        let cli = parse_args(&args(&["-warp", "2", "3", "-episode", "4"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Shareware).as_deref(),
            Some("E1M3")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E2M3")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E2M3")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Commercial).as_deref(),
            Some("MAP02")
        );

        // -skill or -record alone autostarts the default map.
        for (mode, expected) in [
            (GameMode::Shareware, "E1M1"),
            (GameMode::Registered, "E1M1"),
            (GameMode::Retail, "E1M1"),
            (GameMode::Commercial, "MAP01"),
        ] {
            let cli = parse_args(&args(&["-skill", "3"])).unwrap();
            assert_eq!(resolve_start_map(&cli, mode).as_deref(), Some(expected));
            let cli = parse_args(&args(&["-record", "demo"])).unwrap();
            assert_eq!(resolve_start_map(&cli, mode).as_deref(), Some(expected));
        }
        let cli = parse_args(&args(&["-loadgame", "0"])).unwrap();
        assert_eq!(resolve_start_map(&cli, GameMode::Registered), None);

        let cli = parse_args(&args(&["-episode", "4"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Shareware).as_deref(),
            Some("E1M1")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E3M1")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E4M1")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Commercial).as_deref(),
            Some("MAP01")
        );
        let cli = parse_args(&args(&["-episode", "9"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E4M1")
        );

        let cli = parse_args(&args(&["-warp", "4", "9"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Shareware).as_deref(),
            Some("E1M9")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E3M9")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E4M9")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Commercial).as_deref(),
            Some("MAP04")
        );

        let cli = parse_args(&args(&["-warp", "99"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Commercial).as_deref(),
            Some("MAP32")
        );

        let cli = parse_args(&args(&["-warp", "E4M2"])).unwrap();
        assert_eq!(
            resolve_start_map(&cli, GameMode::Shareware).as_deref(),
            Some("E1M2")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Registered).as_deref(),
            Some("E3M2")
        );
        assert_eq!(
            resolve_start_map(&cli, GameMode::Retail).as_deref(),
            Some("E4M2")
        );
    }

    #[test]
    fn runtime_settings_resolve_new_config_fields_and_apply_back() {
        let config = Config {
            usegamma: 3,
            snd_channels: 5,
            use_mouse: false,
            mouseb_fire: 2,
            mouseb_strafe: 0,
            mouseb_forward: 1,
            key_fire: b'f',
            key_speed: b'S',
            ..Config::default()
        };
        let cli = parse_args(&args(&[
            "-loadgame",
            "2",
            "-record",
            "demo1",
            "-maxdemo",
            "256",
            "-turbo",
            "150",
        ]))
        .unwrap();
        let settings = resolve_settings(&cli, &config, GameMode::Registered).unwrap();
        assert_eq!(settings.loadgame.as_deref(), Some("2"));
        assert_eq!(settings.record.as_deref(), Some("demo1"));
        assert_eq!(settings.max_demo_kb, 256);
        assert_eq!(settings.max_demo_bytes, 256 * 1024);
        assert_eq!(settings.turbo_scale, 150);
        assert_eq!(settings.usegamma, 3);
        assert_eq!(settings.key_bindings, config.bindings());
        assert_eq!(settings.key_bindings.key_fire, b'f');
        assert_eq!(settings.mouseb_fire, 2);
        assert_eq!(settings.mouseb_strafe, 0);
        assert_eq!(settings.mouseb_forward, 1);
        assert!(!settings.use_mouse);
        assert_eq!(settings.snd_channels, 5);
        assert_eq!(settings.start_map.as_deref(), Some("E1M1"));

        let defaults = resolve_settings(
            &parse_args(&args(&[])).unwrap(),
            &Config::default(),
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!(defaults.max_demo_kb, DEFAULT_MAX_DEMO_KB);
        assert_eq!(defaults.max_demo_bytes, DEFAULT_MAX_DEMO_BYTES);
        assert_eq!(defaults.max_demo_bytes, 0x20000);
        assert_eq!(defaults.turbo_scale, 100);
        assert_eq!(defaults.usegamma, 0);
        assert_eq!(defaults.snd_channels, 3);
        assert_eq!(defaults.key_bindings, InputBindings::c_default());
        assert_eq!(defaults.screen_preset, None);

        // Out-of-range config values are clamped in runtime settings.
        let weird = Config {
            usegamma: 99,
            snd_channels: 0,
            ..Config::default()
        };
        let clamped = resolve_settings(
            &parse_args(&args(&[])).unwrap(),
            &weird,
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!(clamped.usegamma, 4);
        assert_eq!(clamped.snd_channels, 1);

        let mut saved = Config::default();
        apply_settings_to_config(&settings, &mut saved);
        assert_eq!(saved.key_fire, b'f');
        assert_eq!(saved.key_speed, b'S');
        assert_eq!(saved.mouseb_fire, 2);
        assert!(!saved.use_mouse);
        assert_eq!(saved.usegamma, 3);
        assert_eq!(saved.snd_channels, 5);
    }

    #[test]
    fn validate_modified_game_matches_c_lump_checks() {
        use doom_core::wad::LumpName;

        fn synthetic(names: &[&str]) -> WadDirectory {
            let mut wads = WadDirectory::new();
            for name in names {
                wads.add_single_lump(name, LumpName::from_str_lossy(name), Vec::new());
            }
            wads
        }

        let empty = WadDirectory::new();
        assert!(validate_modified_game(GameMode::Shareware, &empty, false).is_ok());
        assert!(validate_modified_game(GameMode::Registered, &empty, false).is_ok());

        let err = validate_modified_game(GameMode::Shareware, &empty, true).unwrap_err();
        assert!(err.contains("shareware"));
        assert!(err.contains("-file"));

        // All 23 C entries (duplicate e3m3 included) present -> accepted.
        let all = synthetic(&REGISTERED_LUMP_CHECK);
        assert!(validate_modified_game(GameMode::Registered, &all, true).is_ok());
        // Missing e3m3 fails.
        let without_e3m3: Vec<&str> = REGISTERED_LUMP_CHECK
            .into_iter()
            .filter(|name| *name != "e3m3")
            .collect();
        let err = validate_modified_game(GameMode::Registered, &synthetic(&without_e3m3), true)
            .unwrap_err();
        assert_eq!(err, "This is not the registered version.");
        // Missing e2m1 fails.
        let without_e2m1: Vec<&str> = REGISTERED_LUMP_CHECK
            .into_iter()
            .filter(|name| *name != "e2m1")
            .collect();
        assert!(
            validate_modified_game(GameMode::Registered, &synthetic(&without_e2m1), true).is_err()
        );
        // C typo quirk: the list duplicates e3m3 and never checks e3m2.
        assert!(!REGISTERED_LUMP_CHECK.contains(&"e3m2"));
        assert_eq!(
            REGISTERED_LUMP_CHECK
                .iter()
                .filter(|name| **name == "e3m3")
                .count(),
            2
        );
        let without_e3m2: Vec<&str> = REGISTERED_LUMP_CHECK
            .into_iter()
            .filter(|name| *name != "e3m2")
            .collect();
        assert!(
            validate_modified_game(GameMode::Registered, &synthetic(&without_e3m2), true).is_ok()
        );
        // Other modes have no shareware/registered lump check.
        assert!(validate_modified_game(GameMode::Retail, &empty, true).is_ok());
        assert!(validate_modified_game(GameMode::Commercial, &empty, true).is_ok());
    }

    #[test]
    fn malformed_resolution_aspect_fit_and_config_ranges_are_safe() {
        assert!(parse_resolution("800").is_err());
        assert!(parse_resolution("0x600").is_err());
        assert!(parse_resolution("800x0").is_err());
        assert!(parse_resolution("-1x600").is_err());
        assert!(parse_resolution("800x999999999999999999999999").is_err());
        assert!(parse_aspect("bogus").is_err());
        assert!(parse_args(&args(&["-aspect", "bogus"])).is_err());
        assert!(parse_args(&args(&["-fit", "bogus"])).is_err());
        assert!(parse_args(&args(&["-res", "bad"])).is_err());
        assert!(parse_args(&args(&["-res", "800x600x"])).is_err());

        let zero = Config {
            screen_width: 0,
            screen_height: 0,
            screenblocks: -5,
            detaillevel: -9,
            mouse_sensitivity: -2,
            sfx_volume: 99,
            music_volume: -7,
            max_fps: 100_000,
            ..Config::default()
        };
        let settings = resolve_settings(
            &parse_args(&args(&[])).unwrap(),
            &zero,
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!(
            (settings.width, settings.height),
            (MIN_RENDER_WIDTH, MIN_RENDER_HEIGHT)
        );
        assert_eq!(settings.screenblocks, 3);
        assert_eq!(settings.detail, 0);
        assert_eq!(settings.mouse_sensitivity, 0);
        assert_eq!(settings.sfx_volume, 15);
        assert_eq!(settings.music_volume, 0);
        assert_eq!(settings.max_fps, 1000);

        // A lone -width keeps the config/default height.
        let cfg = Config {
            screen_width: 320,
            screen_height: 200,
            ..Config::default()
        };
        let settings = resolve_settings(
            &parse_args(&args(&["-width", "1024"])).unwrap(),
            &cfg,
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!((settings.width, settings.height), (1024, 200));

        // -preset followed by -aspect applies both independently.
        let settings = resolve_settings(
            &parse_args(&args(&["-preset", "1920x1080", "-aspect", "pillarbox"])).unwrap(),
            &cfg,
            GameMode::Registered,
        )
        .unwrap();
        assert_eq!((settings.width, settings.height), (1920, 1080));
        assert_eq!(settings.aspect, AspectPolicy::Pillarbox43);
        assert_eq!(settings.screen_preset.as_deref(), Some("1920x1080"));
    }

    #[test]
    fn response_file_errors_and_depth_limit() {
        let tmp =
            std::env::temp_dir().join(format!("doom-cli-response-errors-{}", std::process::id()));
        let missing = tmp.join("missing.rsp");
        assert!(expand_response_files(&args(&[&format!("@{}", missing.display())])).is_err());

        let empty = tmp.join("empty.rsp");
        let _ = fs::create_dir_all(&tmp);
        fs::write(&empty, "   \n\t  ").unwrap();
        assert_eq!(
            expand_response_files(&args(&[&format!("@{}", empty.display())])).unwrap(),
            Vec::<String>::new()
        );

        let loop_a = tmp.join("a.rsp");
        let loop_b = tmp.join("b.rsp");
        fs::write(&loop_a, format!("@{}", loop_b.display())).unwrap();
        fs::write(&loop_b, format!("@{}", loop_a.display())).unwrap();
        assert!(expand_response_files(&args(&[&format!("@{}", loop_a.display())])).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }
}
