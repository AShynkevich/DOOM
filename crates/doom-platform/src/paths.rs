// SPDX-License-Identifier: GPL-2.0-only

//! Per-OS config/save/WAD path resolution and `.doomrc`-compatible config I/O.
//!
//! Linux keeps the historical `~/.doomrc` fallback and uses XDG directories for
//! new installs. macOS uses `~/Library/Application Support/DOOM/`, and Windows
//! uses `%APPDATA%\DOOM\` for configuration and `%LOCALAPPDATA%\DOOM\` for
//! data/saves. All resolution logic is available with an injected
//! [`EnvContext`] so tests never depend on the process environment.

use std::env;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::input::{
    KEY_DOWNARROW, KEY_LEFTARROW, KEY_RALT, KEY_RCTRL, KEY_RIGHTARROW, KEY_RSHIFT, KEY_UPARROW,
};
use crate::presenter::FitMode;

/// Name of the configuration file inside the native per-user config directory.
pub const CONFIG_FILE_NAME: &str = "doomrc";

/// Number of save slots in the original load/save menus (`m_menu.c: load_end`).
pub const SAVE_SLOTS: u32 = 6;

/// Original savegame file name for `slot` (`doomsav%d.dsg`).
pub fn save_slot_filename(slot: u32) -> String {
    format!("doomsav{slot}.dsg")
}

/// Native savegame path for `slot` in the given environment context.
///
/// When no per-user data directory can be derived (e.g. a bare test context
/// without `HOME`), fall back to the cwd (if known) or a bare relative name.
pub fn save_slot_path(slot: u32, env: &EnvContext) -> PathBuf {
    let name = save_slot_filename(slot);
    if let Some(dir) = save_dir_for(env) {
        return dir.join(name);
    }
    match &env.cwd {
        Some(cwd) => cwd.join(name),
        None => PathBuf::from(name),
    }
}

/// Resolve the path used to load savegame `slot`.
///
/// Legacy saves live in the current working directory as `doomsavN.dsg`; if
/// such a file exists it takes priority over the native per-user save
/// directory. Otherwise the native save path is returned (whether or not the
/// file currently exists, so callers can report a missing-save error).
pub fn resolve_load_save_path(slot: u32, env: &EnvContext) -> PathBuf {
    let name = save_slot_filename(slot);
    if let Some(cwd) = &env.cwd {
        let legacy = cwd.join(&name);
        if legacy.is_file() {
            return legacy;
        }
    }
    save_slot_path(slot, env)
}

/// Original `d_main.c:IdentifyVersion` IWAD probe order (lowercase names).
pub const IWAD_NAMES: [&str; 7] = [
    "doom2f.wad",
    "doom2.wad",
    "plutonia.wad",
    "tnt.wad",
    "doomu.wad",
    "doom.wad",
    "doom1.wad",
];

/// Operating system whose path conventions should be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Linux,
    MacOs,
    Windows,
}

impl HostOs {
    /// The OS this binary was built for.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Snapshot of the environment variables and paths needed for resolution.
///
/// `os` defaults to [`HostOs::current`] when `None`. Tests can fill the fields
/// directly instead of mutating the process environment.
#[derive(Debug, Clone, Default)]
pub struct EnvContext {
    pub os: Option<HostOs>,
    pub home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub localappdata: Option<PathBuf>,
    pub doomwaddir: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
}

impl EnvContext {
    /// Capture the current process environment.
    pub fn from_process() -> Self {
        let home = env_path("HOME").or_else(|| env_path("USERPROFILE"));
        let cwd = env::current_dir().ok();
        let exe_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        Self {
            os: Some(HostOs::current()),
            home,
            xdg_config_home: env_path("XDG_CONFIG_HOME"),
            xdg_data_home: env_path("XDG_DATA_HOME"),
            appdata: env_path("APPDATA"),
            localappdata: env_path("LOCALAPPDATA"),
            doomwaddir: env_path("DOOMWADDIR"),
            cwd,
            exe_dir,
        }
    }

    pub fn host_os(&self) -> HostOs {
        self.os.unwrap_or_else(HostOs::current)
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

impl EnvContext {
    fn config_dir_linux(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.xdg_config_home
            && dir.is_absolute()
        {
            return Some(dir.join("doom"));
        }
        self.home
            .as_ref()
            .map(|home| home.join(".config").join("doom"))
    }

    fn data_dir_linux(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.xdg_data_home
            && dir.is_absolute()
        {
            return Some(dir.join("doom"));
        }
        self.home
            .as_ref()
            .map(|home| home.join(".local").join("share").join("doom"))
    }

    fn mac_app_dir(&self) -> Option<PathBuf> {
        self.home.as_ref().map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("DOOM")
        })
    }

    fn windows_config_dir(&self) -> Option<PathBuf> {
        self.appdata.as_ref().map(|dir| dir.join("DOOM"))
    }

    fn windows_data_dir(&self) -> Option<PathBuf> {
        self.localappdata
            .as_ref()
            .or(self.appdata.as_ref())
            .map(|dir| dir.join("DOOM"))
    }
}

/// Native per-user configuration directory.
pub fn config_dir_for(env: &EnvContext) -> Option<PathBuf> {
    match env.host_os() {
        HostOs::Linux => env.config_dir_linux(),
        HostOs::MacOs => env.mac_app_dir(),
        HostOs::Windows => env.windows_config_dir(),
    }
}

/// Native per-user data directory (WADs and saves).
pub fn data_dir_for(env: &EnvContext) -> Option<PathBuf> {
    match env.host_os() {
        HostOs::Linux => env.data_dir_linux(),
        HostOs::MacOs => env.mac_app_dir(),
        HostOs::Windows => env.windows_data_dir(),
    }
}

/// Native save-game directory.
///
/// Linux keeps saves directly in `$XDG_DATA_HOME/doom/` (the historical flat
/// save location); macOS and Windows use a `saves/` subdirectory.
pub fn save_dir_for(env: &EnvContext) -> Option<PathBuf> {
    match env.host_os() {
        HostOs::Linux => env.data_dir_linux(),
        HostOs::MacOs => env.mac_app_dir().map(|dir| dir.join("saves")),
        HostOs::Windows => env.windows_data_dir().map(|dir| dir.join("saves")),
    }
}

/// Legacy `~/.doomrc` path (Linux compatibility fallback).
pub fn legacy_config_path_for(env: &EnvContext) -> Option<PathBuf> {
    env.home.as_ref().map(|home| home.join(".doomrc"))
}

/// Primary native config file path (without legacy fallback).
pub fn native_config_path_for(env: &EnvContext) -> Option<PathBuf> {
    config_dir_for(env).map(|dir| dir.join(CONFIG_FILE_NAME))
}

/// Resolve the config file path: explicit override, then on Linux an existing
/// `~/.doomrc`, otherwise the native per-user config path.
pub fn config_path_for(explicit: Option<&Path>, env: &EnvContext) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(path.to_path_buf());
    }
    if env.host_os() == HostOs::Linux
        && let Some(legacy) = legacy_config_path_for(env)
        && legacy.is_file()
    {
        return Some(legacy);
    }
    native_config_path_for(env)
}

/// Process-environment convenience wrapper for [`config_path_for`].
pub fn resolve_config_path(explicit: Option<&Path>) -> Option<PathBuf> {
    config_path_for(explicit, &EnvContext::from_process())
}

/// Process-environment convenience wrapper for [`config_dir_for`].
pub fn config_dir() -> Option<PathBuf> {
    config_dir_for(&EnvContext::from_process())
}

/// Process-environment convenience wrapper for [`data_dir_for`].
pub fn data_dir() -> Option<PathBuf> {
    data_dir_for(&EnvContext::from_process())
}

/// Process-environment convenience wrapper for [`save_dir_for`].
pub fn save_dir() -> Option<PathBuf> {
    save_dir_for(&EnvContext::from_process())
}

/// Process-environment convenience wrapper for [`config_path_for`] with no
/// explicit override.
pub fn default_config_path() -> Option<PathBuf> {
    config_path_for(None, &EnvContext::from_process())
}

/// Create `dir` (and parents) if needed.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// Create the parent directory for `path`, if it has one.
pub fn ensure_parent_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

/// Ensure the parent directory of the resolved config path exists and return
/// that path. Returns `Ok(None)` when no config path can be resolved.
pub fn ensure_config_path_for(
    explicit: Option<&Path>,
    env: &EnvContext,
) -> io::Result<Option<PathBuf>> {
    let Some(path) = config_path_for(explicit, env) else {
        return Ok(None);
    };
    ensure_parent_dir(&path)?;
    Ok(Some(path))
}

/// Ensure the native config directory exists for the process environment.
pub fn ensure_config_dir() -> io::Result<Option<PathBuf>> {
    let env = EnvContext::from_process();
    let Some(dir) = config_dir_for(&env) else {
        return Ok(None);
    };
    fs::create_dir_all(&dir)?;
    Ok(Some(dir))
}

/// Search directories for IWAD discovery in deterministic priority order:
/// `$DOOMWADDIR`, current working directory, executable directory, per-OS data
/// directory. Empty and duplicate entries are omitted; directories that do
/// not exist are skipped during probing.
pub fn wad_search_dirs_for(env: &EnvContext) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |path: Option<PathBuf>| {
        if let Some(path) = path
            && !path.as_os_str().is_empty()
            && !dirs.contains(&path)
        {
            dirs.push(path);
        }
    };
    push(env.doomwaddir.clone());
    push(env.cwd.clone());
    push(env.exe_dir.clone());
    push(data_dir_for(env));
    dirs
}

/// Like [`wad_search_dirs_for`] but prepends an explicit directory (e.g. from
/// `-iwad <dir>`) before the standard search order.
pub fn wad_search_dirs_with(explicit_dir: Option<&Path>, env: &EnvContext) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = explicit_dir
        && !dir.as_os_str().is_empty()
    {
        dirs.push(dir.to_path_buf());
    }
    for dir in wad_search_dirs_for(env) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Probe one directory using the original `IdentifyVersion` order, returning
/// the first existing regular file. Case sensitivity is left to the OS.
pub fn find_iwad_in_dir(dir: &Path) -> Option<PathBuf> {
    for name in IWAD_NAMES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Search directories in order; within each directory probe [`IWAD_NAMES`] in
/// the original game-mode selection order.
pub fn find_iwad_in_dirs<'a, I>(dirs: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = &'a Path>,
{
    for dir in dirs {
        if let Some(found) = find_iwad_in_dir(dir) {
            return Some(found);
        }
    }
    None
}

/// Discover an IWAD.
///
/// If `explicit` is a regular file it is returned directly (even when it does
/// not use one of the standard names). If it is a directory, that directory is
/// searched (with [`IWAD_NAMES`] order) before the standard search directories.
/// A non-existent explicit path yields `None` so callers can report the
/// requested `-iwad` path as missing.
pub fn find_iwad_with(explicit: Option<&Path>, env: &EnvContext) -> Option<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
        if path.is_dir() {
            let mut dirs = vec![path.to_path_buf()];
            for dir in wad_search_dirs_for(env) {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
            return find_iwad_in_dirs(dirs.iter().map(PathBuf::as_path));
        }
        return None;
    }
    let dirs = wad_search_dirs_for(env);
    find_iwad_in_dirs(dirs.iter().map(PathBuf::as_path))
}

/// Process-environment convenience wrapper for [`find_iwad_with`].
pub fn find_iwad(explicit: Option<&Path>) -> Option<PathBuf> {
    find_iwad_with(explicit, &EnvContext::from_process())
}

/// Aspect/framing preference for the software renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AspectMode {
    /// Extend horizontal FOV to fill wide targets (default).
    #[default]
    Widescreen,
    /// Keep 4:3 framing centered with pillarbox bars on wider targets.
    Pillarbox43,
}

impl AspectMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Widescreen => "widescreen",
            Self::Pillarbox43 => "pillarbox",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "widescreen" | "wide" | "fov" | "extend" | "16:9" | "16:10" => Some(Self::Widescreen),
            "pillarbox" | "pillarbox43" | "4:3" | "43" | "classic" => Some(Self::Pillarbox43),
            _ => None,
        }
    }
}

impl fmt::Display for AspectMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Keyboard/mouse bindings with the original Linux Doom `.doomrc` defaults
/// (`m_misc.c` `defaults[]`, `NORMALUNIX` section).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputBindings {
    pub key_right: u8,
    pub key_left: u8,
    pub key_up: u8,
    pub key_down: u8,
    pub key_strafeleft: u8,
    pub key_straferight: u8,
    pub key_fire: u8,
    pub key_use: u8,
    pub key_strafe: u8,
    pub key_speed: u8,
    /// Mouse button indices (0 = left, 1 = middle, 2 = right).
    pub mouseb_fire: i32,
    pub mouseb_strafe: i32,
    pub mouseb_forward: i32,
    pub use_mouse: bool,
}

impl Default for InputBindings {
    fn default() -> Self {
        Self::c_default()
    }
}

impl InputBindings {
    /// The exact `m_misc.c` defaults.
    pub const fn c_default() -> Self {
        Self {
            key_right: KEY_RIGHTARROW,
            key_left: KEY_LEFTARROW,
            key_up: KEY_UPARROW,
            key_down: KEY_DOWNARROW,
            key_strafeleft: b',',
            key_straferight: b'.',
            key_fire: KEY_RCTRL,
            key_use: b' ',
            key_strafe: KEY_RALT,
            key_speed: KEY_RSHIFT,
            mouseb_fire: 0,
            mouseb_strafe: 1,
            mouseb_forward: 2,
            use_mouse: true,
        }
    }
}

/// `.doomrc`-compatible key/value configuration.
///
/// Known C defaults have typed fields (including the original key and mouse
/// bindings). Unknown keys are preserved verbatim in `extras` so rewriting a
/// config file does not drop legacy settings such as `chatmacro*`, `mousedev`,
/// or `sndserver`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub screenblocks: i32,
    pub detaillevel: i32,
    pub screen_width: u32,
    pub screen_height: u32,
    pub fullscreen: bool,
    pub fit: FitMode,
    pub aspect: AspectMode,
    pub widen: bool,
    pub show_messages: bool,
    pub mouse_sensitivity: i32,
    pub sfx_volume: i32,
    pub music_volume: i32,
    pub max_fps: u32,
    pub interpolate: bool,
    // Original C default key bindings (Doom key codes, `u8`).
    pub key_right: u8,
    pub key_left: u8,
    pub key_up: u8,
    pub key_down: u8,
    pub key_strafeleft: u8,
    pub key_straferight: u8,
    pub key_fire: u8,
    pub key_use: u8,
    pub key_strafe: u8,
    pub key_speed: u8,
    // Original C default mouse bindings and options.
    pub mouseb_fire: i32,
    pub mouseb_strafe: i32,
    pub mouseb_forward: i32,
    pub use_mouse: bool,
    /// Palette gamma correction index, 0..=4 (`usegamma`).
    pub usegamma: i32,
    /// Logical sound channels (`snd_channels`, default 3).
    pub snd_channels: i32,
    /// Unknown/legacy keys in original file order, value text trimmed.
    pub extras: Vec<(String, String)>,
}

impl Default for Config {
    fn default() -> Self {
        let bindings = InputBindings::default();
        Self {
            screenblocks: 9,
            detaillevel: 0,
            screen_width: 320,
            screen_height: 200,
            fullscreen: false,
            fit: FitMode::Fit,
            aspect: AspectMode::Widescreen,
            widen: false,
            show_messages: true,
            mouse_sensitivity: 5,
            sfx_volume: 8,
            music_volume: 8,
            max_fps: 120,
            // Smooth 60/120 Hz presentation by default; opt out with
            // `-nointerpolate` / `interpolate 0`.
            interpolate: true,
            key_right: bindings.key_right,
            key_left: bindings.key_left,
            key_up: bindings.key_up,
            key_down: bindings.key_down,
            key_strafeleft: bindings.key_strafeleft,
            key_straferight: bindings.key_straferight,
            key_fire: bindings.key_fire,
            key_use: bindings.key_use,
            key_strafe: bindings.key_strafe,
            key_speed: bindings.key_speed,
            mouseb_fire: bindings.mouseb_fire,
            mouseb_strafe: bindings.mouseb_strafe,
            mouseb_forward: bindings.mouseb_forward,
            use_mouse: bindings.use_mouse,
            usegamma: 0,
            snd_channels: 3,
            extras: Vec::new(),
        }
    }
}

/// C-compatible integer parser (`sscanf("%i")`/`sscanf("%x")` subset):
/// optional sign, `0x`/`0X` hex, leading-zero octal, otherwise decimal.
/// Parsing stops at the first character that is not a valid digit; returns
/// `None` when no digit is present.
pub fn parse_c_int(text: &str) -> Option<i32> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    let (negative, rest) = match text.as_bytes()[0] {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (radix, digits) =
        if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            (16, hex)
        } else if rest.starts_with('0') {
            (8, rest)
        } else {
            (10, rest)
        };
    let mut any = false;
    let mut acc: i64 = 0;
    for ch in digits.chars() {
        let Some(digit) = ch.to_digit(radix) else {
            break;
        };
        any = true;
        acc = acc
            .saturating_mul(i64::from(radix))
            .saturating_add(i64::from(digit));
    }
    if !any {
        return None;
    }
    let value = if negative { -acc } else { acc };
    Some(value as i32)
}

/// Strip surrounding double quotes from a config string value, matching
/// `M_LoadDefaults`' handling of quoted string defaults.
pub fn parse_c_string(text: &str) -> String {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('"') {
        match rest.strip_suffix('"') {
            Some(inner) => inner.to_string(),
            None => rest.to_string(),
        }
    } else {
        text.to_string()
    }
}

fn parse_int(text: &str) -> Option<i32> {
    parse_c_int(text)
}

fn parse_u32(text: &str) -> Option<u32> {
    parse_c_int(text).and_then(|value| u32::try_from(value).ok())
}

fn parse_bool(text: &str) -> Option<bool> {
    let text = text.trim();
    match text.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => parse_int(text).map(|value| value != 0),
    }
}

fn parse_key_code(text: &str) -> Option<u8> {
    parse_int(text).and_then(|value| u8::try_from(value).ok())
}

fn format_bool(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

impl Config {
    /// Keyboard/mouse bindings currently stored in this config.
    pub fn bindings(&self) -> InputBindings {
        InputBindings {
            key_right: self.key_right,
            key_left: self.key_left,
            key_up: self.key_up,
            key_down: self.key_down,
            key_strafeleft: self.key_strafeleft,
            key_straferight: self.key_straferight,
            key_fire: self.key_fire,
            key_use: self.key_use,
            key_strafe: self.key_strafe,
            key_speed: self.key_speed,
            mouseb_fire: self.mouseb_fire,
            mouseb_strafe: self.mouseb_strafe,
            mouseb_forward: self.mouseb_forward,
            use_mouse: self.use_mouse,
        }
    }

    /// Replace all keyboard/mouse bindings.
    pub fn set_bindings(&mut self, bindings: &InputBindings) {
        self.key_right = bindings.key_right;
        self.key_left = bindings.key_left;
        self.key_up = bindings.key_up;
        self.key_down = bindings.key_down;
        self.key_strafeleft = bindings.key_strafeleft;
        self.key_straferight = bindings.key_straferight;
        self.key_fire = bindings.key_fire;
        self.key_use = bindings.key_use;
        self.key_strafe = bindings.key_strafe;
        self.key_speed = bindings.key_speed;
        self.mouseb_fire = bindings.mouseb_fire;
        self.mouseb_strafe = bindings.mouseb_strafe;
        self.mouseb_forward = bindings.mouseb_forward;
        self.use_mouse = bindings.use_mouse;
    }

    /// Parse `.doomrc` text. Accepts LF and CRLF, tabs or spaces, blank lines,
    /// `#`/`;` comments, quoted values, and C-style integers (decimal, `0x`
    /// hex, leading-zero octal, optional sign).
    pub fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for raw_line in text.split('\n') {
            let line = raw_line.trim_end_matches('\r').trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some(split) = line.find(char::is_whitespace) else {
                continue;
            };
            let key = line[..split].trim();
            let value = line[split..].trim();
            if key.is_empty() || value.is_empty() {
                continue;
            }
            if !config.apply_known(key, value) {
                config.extras.push((key.to_string(), value.to_string()));
            }
        }
        config
    }

    fn apply_known(&mut self, key: &str, value: &str) -> bool {
        match key {
            "screenblocks" => parse_int(value).map(|v| self.screenblocks = v).is_some(),
            "detaillevel" => parse_int(value).map(|v| self.detaillevel = v).is_some(),
            "screen_width" => parse_u32(value).map(|v| self.screen_width = v).is_some(),
            "screen_height" => parse_u32(value).map(|v| self.screen_height = v).is_some(),
            "fullscreen" => parse_bool(value).map(|v| self.fullscreen = v).is_some(),
            "fit" => FitMode::parse(value).map(|v| self.fit = v).is_some(),
            "aspect" => AspectMode::parse(value).map(|v| self.aspect = v).is_some(),
            "widen" => parse_bool(value).map(|v| self.widen = v).is_some(),
            "show_messages" => parse_bool(value).map(|v| self.show_messages = v).is_some(),
            "mouse_sensitivity" => parse_int(value)
                .map(|v| self.mouse_sensitivity = v)
                .is_some(),
            "sfx_volume" => parse_int(value).map(|v| self.sfx_volume = v).is_some(),
            "music_volume" => parse_int(value).map(|v| self.music_volume = v).is_some(),
            "max_fps" | "maxfps" => parse_u32(value).map(|v| self.max_fps = v).is_some(),
            "interpolate" => parse_bool(value).map(|v| self.interpolate = v).is_some(),
            "key_right" => parse_key_code(value).map(|v| self.key_right = v).is_some(),
            "key_left" => parse_key_code(value).map(|v| self.key_left = v).is_some(),
            "key_up" => parse_key_code(value).map(|v| self.key_up = v).is_some(),
            "key_down" => parse_key_code(value).map(|v| self.key_down = v).is_some(),
            "key_strafeleft" => parse_key_code(value)
                .map(|v| self.key_strafeleft = v)
                .is_some(),
            "key_straferight" => parse_key_code(value)
                .map(|v| self.key_straferight = v)
                .is_some(),
            "key_fire" => parse_key_code(value).map(|v| self.key_fire = v).is_some(),
            "key_use" => parse_key_code(value).map(|v| self.key_use = v).is_some(),
            "key_strafe" => parse_key_code(value).map(|v| self.key_strafe = v).is_some(),
            "key_speed" => parse_key_code(value).map(|v| self.key_speed = v).is_some(),
            "mouseb_fire" => parse_int(value).map(|v| self.mouseb_fire = v).is_some(),
            "mouseb_strafe" => parse_int(value).map(|v| self.mouseb_strafe = v).is_some(),
            "mouseb_forward" => parse_int(value).map(|v| self.mouseb_forward = v).is_some(),
            "use_mouse" => parse_bool(value).map(|v| self.use_mouse = v).is_some(),
            "usegamma" => parse_int(value)
                .map(|v| self.usegamma = v.clamp(0, 4))
                .is_some(),
            "snd_channels" => parse_int(value).map(|v| self.snd_channels = v).is_some(),
            _ => false,
        }
    }

    /// Look up a preserved unknown key.
    pub fn extra(&self, key: &str) -> Option<&str> {
        self.extras
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    /// Look up a preserved unknown string key with surrounding quotes stripped
    /// (e.g. `chatmacro0` -> `No`).
    pub fn extra_string(&self, key: &str) -> Option<String> {
        self.extra(key).map(parse_c_string)
    }

    /// Set or add a preserved unknown key.
    pub fn set_extra(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some(entry) = self.extras.iter_mut().rev().find(|(name, _)| *name == key) {
            entry.1 = value;
        } else {
            self.extras.push((key, value));
        }
    }

    /// Set or add a preserved unknown string key, serializing it quoted like
    /// `M_SaveDefaults` does for string defaults.
    pub fn set_extra_string(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let value = value.into();
        let quoted = if value.starts_with('"') {
            value
        } else {
            format!("\"{value}\"")
        };
        self.set_extra(key, quoted);
    }

    /// Serialize to `.doomrc` text (`key\t\tvalue\n`, matching `M_SaveDefaults`).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let mut push = |key: &str, value: &str| {
            out.push_str(key);
            out.push_str("\t\t");
            out.push_str(value);
            out.push('\n');
        };
        push("mouse_sensitivity", &self.mouse_sensitivity.to_string());
        push("sfx_volume", &self.sfx_volume.to_string());
        push("music_volume", &self.music_volume.to_string());
        push("show_messages", format_bool(self.show_messages));
        push("key_right", &self.key_right.to_string());
        push("key_left", &self.key_left.to_string());
        push("key_up", &self.key_up.to_string());
        push("key_down", &self.key_down.to_string());
        push("key_strafeleft", &self.key_strafeleft.to_string());
        push("key_straferight", &self.key_straferight.to_string());
        push("key_fire", &self.key_fire.to_string());
        push("key_use", &self.key_use.to_string());
        push("key_strafe", &self.key_strafe.to_string());
        push("key_speed", &self.key_speed.to_string());
        push("use_mouse", format_bool(self.use_mouse));
        push("mouseb_fire", &self.mouseb_fire.to_string());
        push("mouseb_strafe", &self.mouseb_strafe.to_string());
        push("mouseb_forward", &self.mouseb_forward.to_string());
        push("screenblocks", &self.screenblocks.to_string());
        push("detaillevel", &self.detaillevel.to_string());
        push("snd_channels", &self.snd_channels.to_string());
        push("usegamma", &self.usegamma.to_string());
        push("screen_width", &self.screen_width.to_string());
        push("screen_height", &self.screen_height.to_string());
        push("fullscreen", format_bool(self.fullscreen));
        push("fit", self.fit.as_str());
        push("aspect", self.aspect.as_str());
        push("widen", format_bool(self.widen));
        push("max_fps", &self.max_fps.to_string());
        push("interpolate", format_bool(self.interpolate));
        for (key, value) in &self.extras {
            push(key, value);
        }
        out
    }

    /// Read and parse a config file.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        Ok(Self::parse(&text))
    }

    /// Read a config file, returning defaults when it does not exist.
    pub fn load_or_default(path: &Path) -> io::Result<Self> {
        match Self::load(path) {
            Ok(config) => Ok(config),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err),
        }
    }

    /// Write the config to `path`, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        ensure_parent_dir(path)?;
        fs::write(path, self.to_text())
    }
}

impl fmt::Display for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                env::temp_dir().join(format!("doom-platform-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, b"PWAD").expect("write fixture");
    }

    #[test]
    fn linux_paths_prefer_xdg_and_legacy_doomrc_when_present() {
        let tmp = TempDir::new("linux-paths");
        let home = tmp.path().join("home");
        let xdg_config = tmp.path().join("xdg-config");
        let xdg_data = tmp.path().join("xdg-data");
        let env = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(home.clone()),
            xdg_config_home: Some(xdg_config.clone()),
            xdg_data_home: Some(xdg_data.clone()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&env), Some(xdg_config.join("doom")));
        assert_eq!(data_dir_for(&env), Some(xdg_data.join("doom")));
        assert_eq!(save_dir_for(&env), Some(xdg_data.join("doom")));
        assert_eq!(
            config_path_for(None, &env),
            Some(xdg_config.join("doom").join(CONFIG_FILE_NAME))
        );

        let legacy = home.join(".doomrc");
        touch(&legacy);
        assert_eq!(config_path_for(None, &env), Some(legacy.clone()));
        let explicit = tmp.path().join("custom.cfg");
        assert_eq!(config_path_for(Some(&explicit), &env), Some(explicit));

        // Without XDG overrides, fall back to ~/.config and ~/.local/share.
        let bare = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(home.clone()),
            ..EnvContext::default()
        };
        assert_eq!(
            config_dir_for(&bare),
            Some(home.join(".config").join("doom"))
        );
        assert_eq!(
            data_dir_for(&bare),
            Some(home.join(".local").join("share").join("doom"))
        );
    }

    #[test]
    fn macos_and_windows_use_native_application_dirs() {
        let tmp = TempDir::new("native-paths");
        let home = tmp.path().join("home");
        let mac = EnvContext {
            os: Some(HostOs::MacOs),
            home: Some(home.clone()),
            ..EnvContext::default()
        };
        let app = home
            .join("Library")
            .join("Application Support")
            .join("DOOM");
        assert_eq!(config_dir_for(&mac), Some(app.clone()));
        assert_eq!(data_dir_for(&mac), Some(app.clone()));
        assert_eq!(save_dir_for(&mac), Some(app.join("saves")));
        assert_eq!(
            config_path_for(None, &mac),
            Some(app.join(CONFIG_FILE_NAME))
        );

        let appdata = tmp.path().join("roaming");
        let local = tmp.path().join("local");
        let win = EnvContext {
            os: Some(HostOs::Windows),
            appdata: Some(appdata.clone()),
            localappdata: Some(local.clone()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&win), Some(appdata.join("DOOM")));
        assert_eq!(data_dir_for(&win), Some(local.join("DOOM")));
        assert_eq!(save_dir_for(&win), Some(local.join("DOOM").join("saves")));
        assert_eq!(
            config_path_for(None, &win),
            Some(appdata.join("DOOM").join(CONFIG_FILE_NAME))
        );
    }

    #[test]
    fn interpolation_defaults_on_and_can_be_disabled() {
        assert!(Config::default().interpolate);
        assert!(Config::parse("screenblocks 9\n").interpolate);
        assert!(!Config::parse("interpolate 0\n").interpolate);
        assert!(!Config::parse("interpolate no\n").interpolate);
        assert!(Config::parse("interpolate 1\n").interpolate);
    }

    #[test]
    fn config_round_trips_and_tolerates_crlf_and_unknown_keys() {
        let tmp = TempDir::new("config");
        let path = tmp.path().join("nested").join("doomrc");
        let mut config = Config {
            screenblocks: 11,
            detaillevel: 2,
            screen_width: 1280,
            screen_height: 720,
            fullscreen: true,
            fit: FitMode::Integer,
            aspect: AspectMode::Pillarbox43,
            widen: true,
            show_messages: false,
            mouse_sensitivity: 7,
            sfx_volume: 5,
            music_volume: 6,
            max_fps: 90,
            interpolate: true,
            key_fire: 0x9d,
            mouseb_fire: 2,
            usegamma: 3,
            snd_channels: 5,
            ..Config::default()
        };
        config.set_extra("custom_extra", "0x2a");
        config.set_extra("chatmacro0", "\"No\"");
        config.save(&path).expect("save config");
        let loaded = Config::load(&path).expect("load config");
        assert_eq!(loaded, config);

        let crlf = "screenblocks\t10\r\n\
                    detaillevel 1\r\n\
                    screen_width\t\t800\r\n\
                    screen_height 600\r\n\
                    fullscreen yes\r\n\
                    fit stretch\r\n\
                    aspect pillarbox\r\n\
                    widen 0\r\n\
                    max_fps 60\r\n\
                    interpolate 1\r\n\
                    show_messages off\r\n\
                    mouse_sensitivity 0x4\r\n\
                    sfx_volume 3\r\n\
                    music_volume 2\r\n\
                    key_fire 0x9d\r\n\
                    chatmacro0 \"No\"\r\n\
                    # comment\r\n\
                    ; another comment\r\n\
                    malformed_line_without_value\r\n";
        let parsed = Config::parse(crlf);
        assert_eq!(parsed.screenblocks, 10);
        assert_eq!(parsed.detaillevel, 1);
        assert_eq!(parsed.screen_width, 800);
        assert_eq!(parsed.screen_height, 600);
        assert!(parsed.fullscreen);
        assert_eq!(parsed.fit, FitMode::Stretch);
        assert_eq!(parsed.aspect, AspectMode::Pillarbox43);
        assert!(!parsed.widen);
        assert!(!parsed.show_messages);
        assert_eq!(parsed.mouse_sensitivity, 4);
        assert_eq!(parsed.max_fps, 60);
        assert!(parsed.interpolate);
        assert_eq!(parsed.sfx_volume, 3);
        assert_eq!(parsed.music_volume, 2);
        assert_eq!(parsed.key_fire, 0x9d);
        assert_eq!(parsed.extra("key_fire"), None);
        assert_eq!(parsed.extra("chatmacro0"), Some("\"No\""));
        assert_eq!(parsed.extra_string("chatmacro0").as_deref(), Some("No"));
        // CRLF input round-trips through text output.
        let reparsed = Config::parse(&parsed.to_text());
        assert_eq!(reparsed, parsed);

        let missing = Config::load_or_default(&tmp.path().join("missing.cfg")).unwrap();
        assert_eq!(missing, Config::default());
    }

    #[test]
    fn c_number_parser_matches_scanf_base_zero() {
        assert_eq!(parse_c_int("0"), Some(0));
        assert_eq!(parse_c_int("42"), Some(42));
        assert_eq!(parse_c_int("+42"), Some(42));
        assert_eq!(parse_c_int("-42"), Some(-42));
        assert_eq!(parse_c_int("0x9d"), Some(0x9d));
        assert_eq!(parse_c_int("0X1f"), Some(0x1f));
        assert_eq!(parse_c_int("-0x10"), Some(-16));
        assert_eq!(parse_c_int("010"), Some(8));
        assert_eq!(parse_c_int("-010"), Some(-8));
        assert_eq!(parse_c_int("08"), Some(0));
        assert_eq!(parse_c_int("12abc"), Some(12));
        assert_eq!(parse_c_int("abc"), None);
        assert_eq!(parse_c_int("0x"), None);
        assert_eq!(parse_c_int(""), None);
    }

    #[test]
    fn bindings_default_to_c_values_and_round_trip() {
        let defaults = Config::default();
        assert_eq!(defaults.key_right, KEY_RIGHTARROW);
        assert_eq!(defaults.key_left, KEY_LEFTARROW);
        assert_eq!(defaults.key_up, KEY_UPARROW);
        assert_eq!(defaults.key_down, KEY_DOWNARROW);
        assert_eq!(defaults.key_strafeleft, b',');
        assert_eq!(defaults.key_straferight, b'.');
        assert_eq!(defaults.key_fire, KEY_RCTRL);
        assert_eq!(defaults.key_use, b' ');
        assert_eq!(defaults.key_strafe, KEY_RALT);
        assert_eq!(defaults.key_speed, KEY_RSHIFT);
        assert_eq!(defaults.mouseb_fire, 0);
        assert_eq!(defaults.mouseb_strafe, 1);
        assert_eq!(defaults.mouseb_forward, 2);
        assert!(defaults.use_mouse);
        assert_eq!(defaults.usegamma, 0);
        assert_eq!(defaults.snd_channels, 3);
        assert_eq!(defaults.bindings(), InputBindings::c_default());

        let mut changed = Config::default();
        let bindings = InputBindings {
            key_fire: b'f',
            key_speed: KEY_RALT,
            mouseb_fire: 2,
            use_mouse: false,
            ..InputBindings::default()
        };
        changed.set_bindings(&bindings);
        assert_eq!(changed.bindings(), bindings);
        changed.usegamma = 4;
        changed.snd_channels = 7;
        assert_eq!(Config::parse(&changed.to_text()), changed);
    }

    #[test]
    fn legacy_doomrc_parse_save_round_trip() {
        let legacy = "\
mouse_sensitivity\t\t5
sfx_volume\t\t8
music_volume\t\t8
show_messages\t\t1
key_right\t\t0xae
key_left\t\t0xac
key_up\t\t0xad
key_down\t\t0xaf
key_strafeleft\t\t0x2c
key_straferight\t\t0x2e
key_fire\t\t0x9d
key_use\t\t0x20
key_strafe\t\t0xb8
key_speed\t\t0xb6
sndserver\t\t\"sndserver\"
mb_used\t\t2
mousedev\t\t\"/dev/ttyS0\"
mousetype\t\t\"microsoft\"
use_mouse\t\t1
mouseb_fire\t\t0
mouseb_strafe\t\t1
mouseb_forward\t\t2
use_joystick\t\t0
joyb_fire\t\t0
joyb_strafe\t\t1
joyb_use\t\t3
joyb_speed\t\t2
screenblocks\t\t9
detaillevel\t\t0
snd_channels\t\t3
usegamma\t\t0
chatmacro0\t\t\"No\"
chatmacro1\t\t\"I'm ready for action!\"
chatmacro2\t\t\"I need health!\"
";
        let parsed = Config::parse(legacy);
        assert_eq!(parsed.key_right, 0xae);
        assert_eq!(parsed.key_left, 0xac);
        assert_eq!(parsed.key_up, 0xad);
        assert_eq!(parsed.key_down, 0xaf);
        assert_eq!(parsed.key_strafeleft, 0x2c);
        assert_eq!(parsed.key_straferight, 0x2e);
        assert_eq!(parsed.key_fire, 0x9d);
        assert_eq!(parsed.key_use, 0x20);
        assert_eq!(parsed.key_strafe, 0xb8);
        assert_eq!(parsed.key_speed, 0xb6);
        assert_eq!(parsed.mouseb_fire, 0);
        assert_eq!(parsed.mouseb_strafe, 1);
        assert_eq!(parsed.mouseb_forward, 2);
        assert!(parsed.use_mouse);
        assert_eq!(parsed.screenblocks, 9);
        assert_eq!(parsed.detaillevel, 0);
        assert_eq!(parsed.snd_channels, 3);
        assert_eq!(parsed.usegamma, 0);
        assert_eq!(parsed.extra("sndserver"), Some("\"sndserver\""));
        assert_eq!(
            parsed.extra_string("sndserver").as_deref(),
            Some("sndserver")
        );
        assert_eq!(parsed.extra("mb_used"), Some("2"));
        assert_eq!(
            parsed.extra_string("mousedev").as_deref(),
            Some("/dev/ttyS0")
        );
        assert_eq!(parsed.extra("chatmacro0"), Some("\"No\""));
        assert_eq!(
            parsed.extra_string("chatmacro1").as_deref(),
            Some("I'm ready for action!")
        );
        let saved = parsed.to_text();
        let reparsed = Config::parse(&saved);
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn save_slot_paths_and_legacy_load_preference() {
        assert_eq!(SAVE_SLOTS, 6);
        assert_eq!(save_slot_filename(0), "doomsav0.dsg");
        assert_eq!(save_slot_filename(5), "doomsav5.dsg");

        let tmp = TempDir::new("save-slots");
        let cwd = tmp.path().join("cwd");
        let xdg_data = tmp.path().join("xdg-data");
        fs::create_dir_all(&cwd).unwrap();
        let env = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(tmp.path().join("home")),
            xdg_data_home: Some(xdg_data.clone()),
            cwd: Some(cwd.clone()),
            ..EnvContext::default()
        };
        let native = xdg_data.join("doom").join("doomsav3.dsg");
        assert_eq!(save_slot_path(3, &env), native);

        // No legacy cwd save: load resolves to the native slot path.
        assert_eq!(resolve_load_save_path(3, &env), native);

        // Existing legacy cwd save wins over the native one.
        let legacy = cwd.join("doomsav3.dsg");
        touch(&legacy);
        touch(&native);
        assert_eq!(resolve_load_save_path(3, &env), legacy);
        // Other slots remain native.
        assert_eq!(
            resolve_load_save_path(4, &env),
            xdg_data.join("doom").join("doomsav4.dsg")
        );

        // macOS puts saves under saves/.
        let mac = EnvContext {
            os: Some(HostOs::MacOs),
            home: Some(tmp.path().join("mac-home")),
            cwd: Some(cwd.clone()),
            ..EnvContext::default()
        };
        assert_eq!(
            save_slot_path(1, &mac),
            tmp.path()
                .join("mac-home")
                .join("Library")
                .join("Application Support")
                .join("DOOM")
                .join("saves")
                .join("doomsav1.dsg")
        );
        assert_eq!(
            resolve_load_save_path(1, &mac),
            save_slot_path(1, &mac),
            "slot 1 has no legacy cwd save"
        );
    }

    #[test]
    fn wad_discovery_preserves_probe_and_directory_order() {
        let tmp = TempDir::new("wads");
        let explicit = tmp.path().join("explicit");
        let waddir = tmp.path().join("waddir");
        let cwd = tmp.path().join("cwd");
        let exe = tmp.path().join("exe");
        let data = tmp.path().join("data");
        for dir in [&explicit, &waddir, &cwd, &exe, &data] {
            fs::create_dir_all(dir).unwrap();
        }

        let env = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(tmp.path().join("home")),
            xdg_data_home: Some(tmp.path().join("xdg-data")),
            doomwaddir: Some(waddir.clone()),
            cwd: Some(cwd.clone()),
            exe_dir: Some(exe.clone()),
            ..EnvContext::default()
        };
        // Data dir comes from XDG in this context.
        let xdg_data_doom = tmp.path().join("xdg-data").join("doom");
        fs::create_dir_all(&xdg_data_doom).unwrap();

        // Probe order inside one directory: doom2f beats everything below it.
        touch(&waddir.join("doom1.wad"));
        touch(&waddir.join("doom.wad"));
        touch(&cwd.join("doomu.wad"));
        touch(&exe.join("tnt.wad"));
        touch(&xdg_data_doom.join("plutonia.wad"));
        assert_eq!(
            find_iwad_with(None, &env),
            Some(waddir.join("doom.wad")),
            "doom.wad must beat doom1.wad and DOOMWADDIR must beat cwd"
        );
        touch(&waddir.join("doomu.wad"));
        assert_eq!(find_iwad_with(None, &env), Some(waddir.join("doomu.wad")));
        touch(&waddir.join("tnt.wad"));
        assert_eq!(find_iwad_with(None, &env), Some(waddir.join("tnt.wad")));
        touch(&waddir.join("plutonia.wad"));
        assert_eq!(
            find_iwad_with(None, &env),
            Some(waddir.join("plutonia.wad"))
        );
        touch(&waddir.join("doom2.wad"));
        assert_eq!(find_iwad_with(None, &env), Some(waddir.join("doom2.wad")));
        touch(&waddir.join("doom2f.wad"));
        assert_eq!(find_iwad_with(None, &env), Some(waddir.join("doom2f.wad")));

        // Explicit directory takes priority over DOOMWADDIR.
        touch(&explicit.join("doom1.wad"));
        assert_eq!(
            find_iwad_with(Some(&explicit), &env),
            Some(explicit.join("doom1.wad"))
        );
        // Explicit file bypasses standard naming.
        let custom = tmp.path().join("my-iwad.wad");
        touch(&custom);
        assert_eq!(find_iwad_with(Some(&custom), &env), Some(custom.clone()));
        // Missing explicit path does not silently fall back.
        assert_eq!(
            find_iwad_with(Some(&tmp.path().join("missing.wad")), &env),
            None
        );

        // Directory order: DOOMWADDIR, cwd, exe dir, data dir.
        let env2 = EnvContext {
            os: Some(HostOs::Linux),
            doomwaddir: Some(tmp.path().join("empty-waddir")),
            cwd: Some(cwd.clone()),
            exe_dir: Some(exe.clone()),
            xdg_data_home: Some(tmp.path().join("xdg-data")),
            ..EnvContext::default()
        };
        assert_eq!(
            wad_search_dirs_for(&env2),
            vec![
                tmp.path().join("empty-waddir"),
                cwd,
                exe,
                tmp.path().join("xdg-data").join("doom"),
            ]
        );
        assert_eq!(
            find_iwad_with(None, &env2),
            Some(tmp.path().join("cwd").join("doomu.wad"))
        );
        assert_eq!(find_iwad_in_dir(&tmp.path().join("empty-waddir")), None);
    }

    #[test]
    fn ensure_config_path_creates_parent_directories() {
        let tmp = TempDir::new("ensure-config");
        let env = EnvContext {
            os: Some(HostOs::MacOs),
            home: Some(tmp.path().join("home")),
            ..EnvContext::default()
        };
        let path = ensure_config_path_for(None, &env).unwrap().expect("path");
        assert!(path.parent().unwrap().is_dir());
        assert_eq!(path.file_name().unwrap(), CONFIG_FILE_NAME);
        let explicit = tmp.path().join("deep").join("dir").join("doomrc");
        let resolved = ensure_config_path_for(Some(&explicit), &env)
            .unwrap()
            .unwrap();
        assert_eq!(resolved, explicit);
        assert!(resolved.parent().unwrap().is_dir());
    }
}
