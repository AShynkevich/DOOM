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
use std::io::{self, Write};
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

/// Resolve the path used to write savegame `slot`.
///
/// Mirrors [`resolve_load_save_path`]: when a legacy save already exists in
/// the current working directory (`doomsavN.dsg`), writes go to that file so
/// saves and loads continue to agree; otherwise the native save slot path is
/// returned.
pub fn resolve_save_write_path(slot: u32, env: &EnvContext) -> PathBuf {
    let name = save_slot_filename(slot);
    if let Some(cwd) = &env.cwd {
        let legacy = cwd.join(&name);
        if legacy.is_file() {
            return legacy;
        }
    }
    save_slot_path(slot, env)
}

/// Resolve the path used to load savegame `slot`.
///
/// Legacy saves live in the current working directory as `doomsavN.dsg`; if
/// such a file exists it takes priority over the native per-user save
/// directory. Otherwise the native save path is returned (whether or not the
/// file currently exists, so callers can report a missing-save error).
pub fn resolve_load_save_path(slot: u32, env: &EnvContext) -> PathBuf {
    resolve_save_write_path(slot, env)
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

/// Pick the home directory from the environment variables.
///
/// Windows prefers the native `USERPROFILE` (a `HOME` inherited from
/// MSYS/Cygwin may point into a POSIX-style tree), while Unix platforms keep
/// `HOME` first and fall back to `USERPROFILE`.
fn select_home(os: HostOs, home: Option<PathBuf>, userprofile: Option<PathBuf>) -> Option<PathBuf> {
    if os == HostOs::Windows {
        userprofile.or(home)
    } else {
        home.or(userprofile)
    }
}

impl EnvContext {
    /// Capture the current process environment.
    pub fn from_process() -> Self {
        let os = HostOs::current();
        let home = select_home(os, env_path("HOME"), env_path("USERPROFILE"));
        let cwd = env::current_dir().ok();
        let exe_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        Self {
            os: Some(os),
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

fn non_empty(path: &Option<PathBuf>) -> Option<&Path> {
    path.as_deref().filter(|path| !path.as_os_str().is_empty())
}

impl EnvContext {
    fn config_dir_linux(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.xdg_config_home
            && dir.is_absolute()
        {
            return Some(dir.join("doom"));
        }
        non_empty(&self.home).map(|home| home.join(".config").join("doom"))
    }

    fn data_dir_linux(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.xdg_data_home
            && dir.is_absolute()
        {
            return Some(dir.join("doom"));
        }
        non_empty(&self.home).map(|home| home.join(".local").join("share").join("doom"))
    }

    fn mac_app_dir(&self) -> Option<PathBuf> {
        non_empty(&self.home).map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("DOOM")
        })
    }

    fn windows_config_dir(&self) -> Option<PathBuf> {
        non_empty(&self.appdata).map(|dir| dir.join("DOOM"))
    }

    fn windows_data_dir(&self) -> Option<PathBuf> {
        non_empty(&self.localappdata)
            .or_else(|| non_empty(&self.appdata))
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
    non_empty(&env.home).map(|home| home.join(".doomrc"))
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
/// the first existing regular file. Filenames are matched case-insensitively
/// within the directory (so `DOOM.WAD` works on case-sensitive filesystems),
/// while never selecting arbitrary `.wad` files outside [`IWAD_NAMES`].
pub fn find_iwad_in_dir(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<(String, PathBuf)> = match fs::read_dir(dir) {
        Ok(read_dir) => read_dir
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if !path.is_file() {
                    return None;
                }
                let name = entry.file_name().into_string().ok()?;
                Some((name, path))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    for wanted in IWAD_NAMES {
        if let Some((_, path)) = entries.iter().find(|(name, _)| name == wanted) {
            return Some(path.clone());
        }
        let mut matches: Vec<&(String, PathBuf)> = entries
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .collect();
        // Deterministic tie-break if a directory contains several case
        // variants of the same IWAD name.
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, path)) = matches.first() {
            return Some(path.clone());
        }
        if entries.is_empty() {
            // read_dir may fail on exotic permissions; keep exact probing as
            // a best-effort fallback.
            let candidate = dir.join(wanted);
            if candidate.is_file() {
                return Some(candidate);
            }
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

/// Presentation backend selected by `-renderer` / `renderer` config.
/// `Software` (softbuffer + CPU palette/upscale) is the faithful default;
/// `Gpu` uploads the palette-indexed frame and performs palette lookup/upscale
/// and presentation filters in a wgpu shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererBackend {
    #[default]
    Software,
    Gpu,
}

impl RendererBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Software => "software",
            Self::Gpu => "gpu",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "software" | "sw" | "softbuffer" | "cpu" | "0" => Some(Self::Software),
            "gpu" | "wgpu" | "hardware" | "accelerated" | "1" => Some(Self::Gpu),
            _ => None,
        }
    }
}

impl fmt::Display for RendererBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Presentation-only post-process filter (`-filter` / `filter` config).
/// Filters never touch the indexed render buffer or simulation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterMode {
    /// Exact nearest-neighbor sampling (default; matches M7 presentation).
    #[default]
    Nearest,
    /// Sharp-bilinear upscale: crisp source pixels with antialiased edges.
    Sharp,
    /// Sharp-bilinear plus CRT scanlines and subtle aperture mask.
    Crt,
    /// Nearest-neighbor plus scanline darkening.
    Scanlines,
    /// Nearest-neighbor with green monochrome palette effect.
    Green,
    /// Nearest-neighbor with amber monochrome palette effect.
    Amber,
}

impl FilterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nearest => "nearest",
            Self::Sharp => "sharp",
            Self::Crt => "crt",
            Self::Scanlines => "scanlines",
            Self::Green => "green",
            Self::Amber => "amber",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text
            .trim()
            .to_ascii_lowercase()
            .replace(['_', ' '], "-")
            .as_str()
        {
            "nearest" | "none" | "off" | "point" | "pixel" | "0" => Some(Self::Nearest),
            "sharp" | "sharp-bilinear" | "bilinear" | "upscale" | "1" => Some(Self::Sharp),
            "crt" | "crt-scanlines" | "2" => Some(Self::Crt),
            "scanlines" | "scanline" | "3" => Some(Self::Scanlines),
            "green" | "gameboy" | "gb" | "palette-green" | "4" => Some(Self::Green),
            "amber" | "palette-amber" | "5" => Some(Self::Amber),
            _ => None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Nearest => 0,
            Self::Sharp => 1,
            Self::Crt => 2,
            Self::Scanlines => 3,
            Self::Green => 4,
            Self::Amber => 5,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Sharp,
            2 => Self::Crt,
            3 => Self::Scanlines,
            4 => Self::Green,
            5 => Self::Amber,
            _ => Self::Nearest,
        }
    }
}

impl fmt::Display for FilterMode {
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

    /// Modern WASD movement layout: W/S move forward/back, A/D strafe
    /// left/right, arrows still turn; fire/use/run/strafe-modifier retain the
    /// C defaults, as do the mouse bindings.
    pub const fn wasd() -> Self {
        Self {
            key_right: KEY_RIGHTARROW,
            key_left: KEY_LEFTARROW,
            key_up: b'w',
            key_down: b's',
            key_strafeleft: b'a',
            key_straferight: b'd',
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
    pub capture_mouse: bool,
    /// Opt-in M8 presentation/controls settings (off/software/nearest by
    /// default so the M7 parity path is unchanged).
    pub renderer: RendererBackend,
    pub filter: FilterMode,
    pub mouselook: bool,
    pub mouselook_invert: bool,
    pub mouselook_sensitivity: i32,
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
            capture_mouse: true,
            renderer: RendererBackend::Software,
            filter: FilterMode::Nearest,
            mouselook: false,
            mouselook_invert: false,
            mouselook_sensitivity: 5,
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
/// `None` when no digit is present. Values outside the `i32` range saturate
/// deterministically at [`i32::MIN`]/[`i32::MAX`] instead of wrapping.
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
    let value = if negative { acc.saturating_neg() } else { acc };
    let clamped = value.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    Some(clamped as i32)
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
            "capture_mouse" => parse_bool(value).map(|v| self.capture_mouse = v).is_some(),
            "renderer" => RendererBackend::parse(value)
                .map(|v| self.renderer = v)
                .is_some(),
            "filter" => FilterMode::parse(value).map(|v| self.filter = v).is_some(),
            "mouselook" => parse_bool(value).map(|v| self.mouselook = v).is_some(),
            "mouselook_invert" | "invert_y" => parse_bool(value)
                .map(|v| self.mouselook_invert = v)
                .is_some(),
            "mouselook_sensitivity" => parse_int(value)
                .map(|v| self.mouselook_sensitivity = v.clamp(0, 9))
                .is_some(),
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
        push("capture_mouse", format_bool(self.capture_mouse));
        push("renderer", self.renderer.as_str());
        push("filter", self.filter.as_str());
        push("mouselook", format_bool(self.mouselook));
        push("mouselook_invert", format_bool(self.mouselook_invert));
        push(
            "mouselook_sensitivity",
            &self.mouselook_sensitivity.to_string(),
        );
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

    /// Write the config to `path` atomically: a uniquely named temporary file
    /// is created in the same directory, fully written and flushed, then
    /// renamed over `path`. Parent directories are created as needed.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_file_atomic(path, self.to_text().as_bytes())
    }
}

/// Write `contents` to `path` via a unique temporary file in the same
/// directory followed by a rename, so readers never observe a partial file.
/// Existing destination files are replaced and a failed write/rename removes
/// the temporary file. Parent directories are created as needed.
pub fn write_file_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    ensure_parent_dir(path)?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot atomically write a path without a file name",
        )
    })?;
    let name_lossy = file_name.to_string_lossy();
    static NEXT_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut attempts = 0u32;
    let (temp_path, mut file) = loop {
        let id = NEXT_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_name = format!(".{}.tmp.{}.{}", name_lossy, std::process::id(), id);
        let temp_path = parent.join(temp_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempts < 16 => {
                attempts += 1;
            }
            Err(err) => return Err(err),
        }
    };
    let write_result = (|| -> io::Result<()> {
        file.write_all(contents)?;
        file.sync_all()
    })();
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }
    Ok(())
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
        let wasd = InputBindings::wasd();
        assert_eq!(wasd.key_up, b'w');
        assert_eq!(wasd.key_down, b's');
        assert_eq!(wasd.key_strafeleft, b'a');
        assert_eq!(wasd.key_straferight, b'd');
        assert_eq!(wasd.key_left, KEY_LEFTARROW);
        assert_eq!(wasd.key_right, KEY_RIGHTARROW);
        assert_eq!(wasd.key_fire, KEY_RCTRL);
        assert_eq!(wasd.key_use, b' ');
        assert_eq!(wasd.key_speed, KEY_RSHIFT);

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

    #[test]
    fn iwad_discovery_is_case_insensitive_and_never_picks_arbitrary_wads() {
        let tmp = TempDir::new("iwad-case");
        let explicit = tmp.path().join("explicit");
        let cwd = tmp.path().join("cwd");
        fs::create_dir_all(&explicit).unwrap();
        fs::create_dir_all(&cwd).unwrap();

        // An arbitrary .wad file is never selected.
        touch(&explicit.join("custom.wad"));
        assert_eq!(find_iwad_in_dir(&explicit), None);

        // Uppercase DOOM.WAD is found both directly and via -iwad <dir>.
        touch(&explicit.join("DOOM.WAD"));
        assert_eq!(find_iwad_in_dir(&explicit), Some(explicit.join("DOOM.WAD")));
        let env = EnvContext {
            os: Some(HostOs::Linux),
            cwd: Some(cwd.clone()),
            ..EnvContext::default()
        };
        assert_eq!(
            find_iwad_with(Some(&explicit), &env),
            Some(explicit.join("DOOM.WAD"))
        );

        // Mixed-case names still honor the original priority order.
        let mixed = tmp.path().join("mixed");
        fs::create_dir_all(&mixed).unwrap();
        touch(&mixed.join("DOOM1.WAD"));
        assert_eq!(find_iwad_in_dir(&mixed), Some(mixed.join("DOOM1.WAD")));
        touch(&mixed.join("Doom.WAD"));
        assert_eq!(find_iwad_in_dir(&mixed), Some(mixed.join("Doom.WAD")));
        touch(&mixed.join("DOOM2.WAD"));
        assert_eq!(find_iwad_in_dir(&mixed), Some(mixed.join("DOOM2.WAD")));
        touch(&mixed.join("Doom2F.WAD"));
        assert_eq!(find_iwad_in_dir(&mixed), Some(mixed.join("Doom2F.WAD")));

        // Case-insensitive discovery also applies to standard search dirs.
        let cwd_mixed = tmp.path().join("cwd-mixed");
        fs::create_dir_all(&cwd_mixed).unwrap();
        touch(&cwd_mixed.join("Plutonia.WAD"));
        let env = EnvContext {
            os: Some(HostOs::Linux),
            cwd: Some(cwd_mixed.clone()),
            ..EnvContext::default()
        };
        assert_eq!(
            find_iwad_with(None, &env),
            Some(cwd_mixed.join("Plutonia.WAD"))
        );
        assert_eq!(find_iwad_in_dir(&tmp.path().join("missing-dir")), None);
    }

    #[test]
    fn home_selection_prefers_userprofile_on_windows_and_home_elsewhere() {
        let home = PathBuf::from("/posix/home");
        let userprofile = PathBuf::from("C:\\Users\\doom");
        assert_eq!(
            select_home(
                HostOs::Windows,
                Some(home.clone()),
                Some(userprofile.clone())
            ),
            Some(userprofile.clone())
        );
        assert_eq!(
            select_home(HostOs::Windows, None, Some(userprofile.clone())),
            Some(userprofile.clone())
        );
        // HOME is still a fallback when USERPROFILE is absent.
        assert_eq!(
            select_home(HostOs::Windows, Some(home.clone()), None),
            Some(home.clone())
        );
        assert_eq!(select_home(HostOs::Windows, None, None), None);

        // Unix platforms prefer HOME and fall back to USERPROFILE.
        assert_eq!(
            select_home(HostOs::Linux, Some(home.clone()), Some(userprofile.clone())),
            Some(home.clone())
        );
        assert_eq!(
            select_home(HostOs::Linux, None, Some(userprofile.clone())),
            Some(userprofile.clone())
        );
        assert_eq!(
            select_home(HostOs::MacOs, Some(home.clone()), Some(userprofile.clone())),
            Some(home.clone())
        );
        assert_eq!(select_home(HostOs::MacOs, None, None), None);
    }

    #[test]
    fn windows_env_fallbacks_and_missing_home_are_handled() {
        let tmp = TempDir::new("win-env");
        let appdata = tmp.path().join("roaming");
        let local = tmp.path().join("local");

        // Missing LOCALAPPDATA falls back to APPDATA for data/saves.
        let no_local = EnvContext {
            os: Some(HostOs::Windows),
            appdata: Some(appdata.clone()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&no_local), Some(appdata.join("DOOM")));
        assert_eq!(data_dir_for(&no_local), Some(appdata.join("DOOM")));
        assert_eq!(
            save_dir_for(&no_local),
            Some(appdata.join("DOOM").join("saves"))
        );

        // Missing APPDATA removes config dir but LOCALAPPDATA can still store
        // data and saves.
        let no_roaming = EnvContext {
            os: Some(HostOs::Windows),
            localappdata: Some(local.clone()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&no_roaming), None);
        assert_eq!(native_config_path_for(&no_roaming), None);
        assert_eq!(config_path_for(None, &no_roaming), None);
        assert_eq!(data_dir_for(&no_roaming), Some(local.join("DOOM")));
        assert_eq!(
            save_dir_for(&no_roaming),
            Some(local.join("DOOM").join("saves"))
        );

        // Missing both variables (and no usable home) yields no native dirs.
        let missing = EnvContext {
            os: Some(HostOs::Windows),
            home: Some(tmp.path().join("home")),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&missing), None);
        assert_eq!(data_dir_for(&missing), None);
        assert_eq!(save_dir_for(&missing), None);
        assert_eq!(save_slot_path(2, &missing), PathBuf::from("doomsav2.dsg"));
        let cwd = tmp.path().join("cwd");
        let with_cwd = EnvContext {
            cwd: Some(cwd.clone()),
            ..missing.clone()
        };
        assert_eq!(save_slot_path(2, &with_cwd), cwd.join("doomsav2.dsg"));
        assert_eq!(
            resolve_save_write_path(2, &with_cwd),
            cwd.join("doomsav2.dsg")
        );

        // Empty path values behave like missing variables.
        let empty = EnvContext {
            os: Some(HostOs::Windows),
            appdata: Some(PathBuf::new()),
            localappdata: Some(PathBuf::new()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&empty), None);
        assert_eq!(data_dir_for(&empty), None);
        assert_eq!(save_dir_for(&empty), None);

        // Missing HOME on Unix/macOS yields no native dirs.
        for os in [HostOs::Linux, HostOs::MacOs] {
            let env = EnvContext {
                os: Some(os),
                ..EnvContext::default()
            };
            assert_eq!(config_dir_for(&env), None);
            assert_eq!(data_dir_for(&env), None);
            assert_eq!(save_dir_for(&env), None);
            assert_eq!(native_config_path_for(&env), None);
            assert_eq!(legacy_config_path_for(&env), None);
            assert_eq!(config_path_for(None, &env), None);
            assert_eq!(save_slot_path(0, &env), PathBuf::from("doomsav0.dsg"));
        }
        let empty_home = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(PathBuf::new()),
            ..EnvContext::default()
        };
        assert_eq!(config_dir_for(&empty_home), None);
        assert_eq!(data_dir_for(&empty_home), None);
    }

    #[test]
    fn relative_and_empty_supplied_dirs_are_ignored_or_deduplicated() {
        let tmp = TempDir::new("env-dirs");
        let home = tmp.path().join("home");
        let linux = EnvContext {
            os: Some(HostOs::Linux),
            home: Some(home.clone()),
            xdg_config_home: Some(PathBuf::from("relative/config")),
            xdg_data_home: Some(PathBuf::from("relative/data")),
            ..EnvContext::default()
        };
        // Relative XDG values are invalid per spec and fall back to $HOME.
        assert_eq!(
            config_dir_for(&linux),
            Some(home.join(".config").join("doom"))
        );
        assert_eq!(
            data_dir_for(&linux),
            Some(home.join(".local").join("share").join("doom"))
        );

        // Empty supplied directories are dropped from the WAD search list.
        let empty = EnvContext {
            os: Some(HostOs::Linux),
            doomwaddir: Some(PathBuf::new()),
            cwd: Some(PathBuf::new()),
            exe_dir: Some(PathBuf::new()),
            ..EnvContext::default()
        };
        assert!(wad_search_dirs_for(&empty).is_empty());

        // Relative WAD directories are still valid and duplicates collapse.
        let rel = PathBuf::from("relative/wads");
        let env = EnvContext {
            os: Some(HostOs::Linux),
            doomwaddir: Some(rel.clone()),
            cwd: Some(PathBuf::from(".")),
            exe_dir: Some(rel.clone()),
            ..EnvContext::default()
        };
        assert_eq!(
            wad_search_dirs_for(&env),
            vec![rel.clone(), PathBuf::from(".")]
        );
        assert_eq!(
            wad_search_dirs_with(Some(Path::new("")), &env),
            wad_search_dirs_for(&env)
        );
        let explicit = PathBuf::from("explicit/relative");
        assert_eq!(
            wad_search_dirs_with(Some(&explicit), &env),
            vec![explicit, rel.clone(), PathBuf::from(".")]
        );
        // An explicit directory is always prepended once; later standard
        // duplicates are dropped.
        assert_eq!(
            wad_search_dirs_with(Some(&rel), &env),
            wad_search_dirs_for(&env)
        );
        assert_eq!(
            wad_search_dirs_with(Some(Path::new(".")), &env),
            vec![PathBuf::from("."), rel]
        );
    }

    #[test]
    fn c_number_parser_saturates_overflow_boundaries() {
        assert_eq!(parse_c_int("2147483647"), Some(i32::MAX));
        assert_eq!(parse_c_int("2147483648"), Some(i32::MAX));
        assert_eq!(parse_c_int("-2147483648"), Some(i32::MIN));
        assert_eq!(parse_c_int("-2147483649"), Some(i32::MIN));
        assert_eq!(
            parse_c_int("999999999999999999999999999999999999999999"),
            Some(i32::MAX)
        );
        assert_eq!(
            parse_c_int("-999999999999999999999999999999999999999"),
            Some(i32::MIN)
        );
        assert_eq!(parse_c_int("0x7fffffff"), Some(i32::MAX));
        assert_eq!(parse_c_int("0x80000000"), Some(i32::MAX));
        assert_eq!(parse_c_int("-0x80000000"), Some(i32::MIN));
        assert_eq!(parse_c_int("-0x80000001"), Some(i32::MIN));
        assert_eq!(parse_c_int("017777777777"), Some(i32::MAX));
        assert_eq!(parse_c_int("020000000000"), Some(i32::MAX));
        assert_eq!(parse_c_int("-020000000000"), Some(i32::MIN));
        assert_eq!(parse_c_int("  +42xyz"), Some(42));
        // Leading zero selects octal, matching %i.
        assert_eq!(parse_c_int("  +00042xyz"), Some(0o42));
        assert_eq!(parse_c_int("   "), None);
        assert_eq!(parse_c_int("+"), None);
        assert_eq!(parse_c_int("-"), None);
        assert_eq!(parse_c_int("0x"), None);
        assert_eq!(parse_c_int("-abc"), None);
    }

    #[test]
    fn config_save_is_atomic_and_leaves_no_temp_files() {
        let tmp = TempDir::new("atomic-config");
        let dir = tmp.path().join("cfg");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doomrc");

        let first = Config {
            screenblocks: 10,
            ..Config::default()
        };
        first.save(&path).expect("initial save");
        assert_eq!(Config::load(&path).unwrap(), first);
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("doomrc")]);

        // Overwriting an existing config replaces it cleanly.
        let second = Config {
            screenblocks: 8,
            fullscreen: true,
            ..Config::default()
        };
        second.save(&path).expect("overwrite save");
        assert_eq!(Config::load(&path).unwrap(), second);
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("doomrc")]);

        // A failed rename (destination is a directory) cleans up the temp
        // file rather than leaving partial output behind.
        let work = tmp.path().join("work");
        let target_dir = work.join("targetdir");
        fs::create_dir_all(&target_dir).unwrap();
        assert!(Config::default().save(&target_dir).is_err());
        let names: Vec<_> = fs::read_dir(&work)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("targetdir")]);
        assert!(Config::default().save(Path::new("")).is_err());
    }

    #[test]
    fn resolve_save_write_path_prefers_existing_legacy_save() {
        let tmp = TempDir::new("save-write");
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
        // No legacy file: both load and write use the native slot path.
        assert_eq!(resolve_save_write_path(3, &env), native);
        assert_eq!(resolve_load_save_path(3, &env), native);

        // An existing legacy cwd save wins for writes just like loads.
        let legacy = cwd.join("doomsav3.dsg");
        touch(&legacy);
        assert_eq!(resolve_save_write_path(3, &env), legacy);
        assert_eq!(resolve_load_save_path(3, &env), legacy);
        assert_eq!(
            resolve_save_write_path(4, &env),
            xdg_data.join("doom").join("doomsav4.dsg")
        );

        // A directory named like a save is not a legacy save file.
        let cwd2 = tmp.path().join("cwd2");
        fs::create_dir_all(cwd2.join("doomsav5.dsg")).unwrap();
        let env2 = EnvContext {
            cwd: Some(cwd2),
            ..env.clone()
        };
        assert_eq!(
            resolve_save_write_path(5, &env2),
            xdg_data.join("doom").join("doomsav5.dsg")
        );
        assert_eq!(
            resolve_load_save_path(5, &env2),
            xdg_data.join("doom").join("doomsav5.dsg")
        );

        // No cwd/home: bare relative filename.
        let bare = EnvContext::default();
        assert_eq!(
            resolve_save_write_path(1, &bare),
            PathBuf::from("doomsav1.dsg")
        );
        assert_eq!(
            resolve_load_save_path(1, &bare),
            PathBuf::from("doomsav1.dsg")
        );
    }

    #[test]
    fn save_slot_names_and_mode_parsers_handle_invalid_values() {
        assert_eq!(save_slot_filename(0), "doomsav0.dsg");
        assert_eq!(save_slot_filename(1), "doomsav1.dsg");
        assert_eq!(save_slot_filename(6), "doomsav6.dsg");
        assert_eq!(save_slot_filename(42), "doomsav42.dsg");

        assert_eq!(FitMode::parse(" Stretch "), Some(FitMode::Stretch));
        assert_eq!(FitMode::parse("aspect"), Some(FitMode::Fit));
        assert_eq!(FitMode::parse("2"), Some(FitMode::Integer));
        for invalid in ["", "fitty", "stretchy", "3", "integer2", "auto"] {
            assert_eq!(FitMode::parse(invalid), None, "fit={invalid:?}");
        }

        assert_eq!(
            AspectMode::parse(" Widescreen "),
            Some(AspectMode::Widescreen)
        );
        assert_eq!(AspectMode::parse("16:10"), Some(AspectMode::Widescreen));
        assert_eq!(AspectMode::parse("classic"), Some(AspectMode::Pillarbox43));
        for invalid in ["", "widescreenish", "4:4", "2", "letterbox", "pillar"] {
            assert_eq!(AspectMode::parse(invalid), None, "aspect={invalid:?}");
        }

        assert_eq!(RendererBackend::parse(" GPU "), Some(RendererBackend::Gpu));
        assert_eq!(
            RendererBackend::parse("software"),
            Some(RendererBackend::Software)
        );
        assert_eq!(RendererBackend::parse("metal"), None);
        assert_eq!(FilterMode::parse("sharp-bilinear"), Some(FilterMode::Sharp));
        assert_eq!(FilterMode::parse("CRT"), Some(FilterMode::Crt));
        assert_eq!(FilterMode::parse("scanlines"), Some(FilterMode::Scanlines));
        assert_eq!(FilterMode::parse("gameboy"), Some(FilterMode::Green));
        assert_eq!(FilterMode::parse("amber"), Some(FilterMode::Amber));
        assert_eq!(FilterMode::parse("bogus"), None);
        for (i, mode) in [
            FilterMode::Nearest,
            FilterMode::Sharp,
            FilterMode::Crt,
            FilterMode::Scanlines,
            FilterMode::Green,
            FilterMode::Amber,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(mode.index(), i as i32);
            assert_eq!(FilterMode::from_index(i as i32), mode);
        }
        let defaults = Config::default();
        assert_eq!(defaults.renderer, RendererBackend::Software);
        assert_eq!(defaults.filter, FilterMode::Nearest);
        assert!(!defaults.mouselook);
        assert!(!defaults.mouselook_invert);
        assert_eq!(defaults.mouselook_sensitivity, 5);
        let parsed = Config::parse(
            "renderer gpu\nfilter crt\nmouselook on\nmouselook_invert 1\nmouselook_sensitivity 9\n",
        );
        assert_eq!(parsed.renderer, RendererBackend::Gpu);
        assert_eq!(parsed.filter, FilterMode::Crt);
        assert!(parsed.mouselook);
        assert!(parsed.mouselook_invert);
        assert_eq!(parsed.mouselook_sensitivity, 9);
        let reparsed = Config::parse(&parsed.to_text());
        assert_eq!(reparsed, parsed);
        let clamped = Config::parse("mouselook_sensitivity 99\n");
        assert_eq!(clamped.mouselook_sensitivity, 9);
        // Every M8 backend/filter and mouselook toggle round-trips through
        // config text and parses back to the same typed value.
        for renderer in [RendererBackend::Software, RendererBackend::Gpu] {
            for filter in [
                FilterMode::Nearest,
                FilterMode::Sharp,
                FilterMode::Crt,
                FilterMode::Scanlines,
                FilterMode::Green,
                FilterMode::Amber,
            ] {
                for (mouselook, invert) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let cfg = Config {
                        renderer,
                        filter,
                        mouselook,
                        mouselook_invert: invert,
                        mouselook_sensitivity: 7,
                        ..Config::default()
                    };
                    assert_eq!(Config::parse(&cfg.to_text()), cfg);
                }
            }
        }

        // Invalid known keys are preserved as unknown extras without changing
        // the defaults.
        let parsed = Config::parse("fit bogus\naspect bogus\nscreen_width nope\n");
        assert_eq!(parsed.fit, Config::default().fit);
        assert_eq!(parsed.aspect, Config::default().aspect);
        assert_eq!(parsed.screen_width, Config::default().screen_width);
        assert_eq!(parsed.extra("fit"), Some("bogus"));
        assert_eq!(parsed.extra("aspect"), Some("bogus"));
        assert_eq!(parsed.extra("screen_width"), Some("nope"));
    }
}
