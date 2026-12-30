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

use crate::presenter::FitMode;

/// Name of the configuration file inside the native per-user config directory.
pub const CONFIG_FILE_NAME: &str = "doomrc";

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

/// `.doomrc`-compatible key/value configuration.
///
/// Known M3 keys have typed fields. Unknown keys are preserved verbatim in
/// `extras` so rewriting a config file does not drop legacy key bindings or
/// settings that later milestones will consume.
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
    /// Unknown/legacy keys in original file order, value text trimmed.
    pub extras: Vec<(String, String)>,
}

impl Default for Config {
    fn default() -> Self {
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
            interpolate: false,
            extras: Vec::new(),
        }
    }
}

fn parse_int(text: &str) -> Option<i32> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return i32::from_str_radix(hex, 16).ok();
    }
    text.parse::<i32>().ok()
}

fn parse_u32(text: &str) -> Option<u32> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok();
    }
    text.parse::<u32>().ok()
}

fn parse_bool(text: &str) -> Option<bool> {
    let text = text.trim();
    match text.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => parse_int(text).map(|value| value != 0),
    }
}

fn format_bool(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

impl Config {
    /// Parse `.doomrc` text. Accepts LF and CRLF, tabs or spaces, blank lines,
    /// `#`/`;` comments, quoted values, and decimal/hex integers.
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
        push("screenblocks", &self.screenblocks.to_string());
        push("detaillevel", &self.detaillevel.to_string());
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
            extras: Vec::new(),
        };
        config.set_extra("key_fire", "0x9d");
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
        assert_eq!(parsed.extra("key_fire"), Some("0x9d"));
        // CRLF input round-trips through text output.
        let reparsed = Config::parse(&parsed.to_text());
        assert_eq!(reparsed, parsed);

        let missing = Config::load_or_default(&tmp.path().join("missing.cfg")).unwrap();
        assert_eq!(missing, Config::default());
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
