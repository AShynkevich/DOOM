// SPDX-License-Identifier: GPL-2.0-only

//! Demo playback/recording and deterministic state trace hashing (`g_game.c`).

use std::path::Path;

use doom_core::wad::WadDirectory;

use crate::game::{GameError, GameMode, GameState, MAXPLAYERS, Skill, TicCmd};
use crate::resources::Resources;

/// Original Doom 1.9 IWAD demo header version.
pub const DEMO_VERSION_109: u8 = 109;
/// Linux Doom 1.10 / C `VERSION` demo header version.
pub const DEMO_VERSION_110: u8 = 110;
/// Version byte written by the Rust recorder and `encode_demo` (C `VERSION`).
pub const DEMO_VERSION: u8 = DEMO_VERSION_110;
pub const DEMOMARKER: u8 = 0x80;
pub const DEMO_HEADER_SIZE: usize = 13;
/// C `G_RecordDemo` default `maxsize = 0x20000` bytes.
pub const DEFAULT_MAXDEMO_BYTES: usize = 0x20000;
/// C `G_WriteDemoTiccmd` keeps `demoend - 16` bytes of headroom.
pub const DEMO_RECORD_RESERVE: usize = 16;

pub struct DemoResult {
    pub state: GameState,
    pub tics: u32,
    pub final_hash: u64,
    pub hashes: Vec<u64>,
}

/// Full 13-byte `G_DoPlayDemo`/`G_BeginRecording` demo header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoHeader {
    pub version: u8,
    pub skill: Skill,
    pub episode: u32,
    pub map: u32,
    /// Raw `deathmatch` byte (`0` = cooperative/single, `1` = deathmatch,
    /// `2` = altdeath).
    pub deathmatch: u8,
    pub respawn: bool,
    pub fast: bool,
    pub nomonsters: bool,
    pub consoleplayer: usize,
    pub playeringame: [bool; MAXPLAYERS],
}

impl DemoHeader {
    /// Parse a version 109 or 110 demo header. Skill values above
    /// `sk_nightmare` are clamped to Nightmare like `G_InitNew`.
    pub fn parse(demo: &[u8]) -> Result<Self, String> {
        if demo.len() < DEMO_HEADER_SIZE {
            return Err("demo shorter than 13-byte header".into());
        }
        let version = demo[0];
        if version != DEMO_VERSION_109 && version != DEMO_VERSION_110 {
            return Err(format!(
                "Demo is from a different game version ({version} != 109 or 110)"
            ));
        }
        let skill = skill_from_demo_byte(demo[1]);
        let episode = u32::from(demo[2]);
        let map = u32::from(demo[3]);
        let deathmatch = demo[4];
        let respawn = demo[5] != 0;
        let fast = demo[6] != 0;
        let nomonsters = demo[7] != 0;
        let consoleplayer = usize::from(demo[8]);
        if consoleplayer >= MAXPLAYERS {
            return Err(format!("bad demo consoleplayer {consoleplayer}"));
        }
        let mut playeringame = [false; MAXPLAYERS];
        for (i, value) in playeringame.iter_mut().enumerate() {
            *value = demo[9 + i] != 0;
        }
        Ok(Self {
            version,
            skill,
            episode,
            map,
            deathmatch,
            respawn,
            fast,
            nomonsters,
            consoleplayer,
            playeringame,
        })
    }

    /// Serialize the exact 13-byte `G_BeginRecording` layout.
    pub fn to_bytes(&self) -> [u8; DEMO_HEADER_SIZE] {
        [
            self.version,
            self.skill as u8,
            self.episode as u8,
            self.map as u8,
            self.deathmatch,
            u8::from(self.respawn),
            u8::from(self.fast),
            u8::from(self.nomonsters),
            self.consoleplayer as u8,
            u8::from(self.playeringame[0]),
            u8::from(self.playeringame[1]),
            u8::from(self.playeringame[2]),
            u8::from(self.playeringame[3]),
        ]
    }
}

fn skill_from_demo_byte(byte: u8) -> Skill {
    match byte {
        0 => Skill::Baby,
        1 => Skill::Easy,
        2 => Skill::Medium,
        3 => Skill::Hard,
        _ => Skill::Nightmare,
    }
}

/// Parse a version 109/110 demo header into the full [`DemoHeader`] struct.
pub fn parse_demo_header_full(demo: &[u8]) -> Result<DemoHeader, String> {
    DemoHeader::parse(demo)
}

/// Parse the demo header, returning fields and tic payload offset.
///
/// Kept for compatibility with existing callers; the boolean `deathmatch`
/// field maps raw header byte `0` to `false` and `1`/`2` to `true`.
#[allow(clippy::type_complexity)]
pub fn parse_demo_header(
    demo: &[u8],
) -> Result<(Skill, u32, u32, bool, bool, bool, bool, usize), String> {
    let header = DemoHeader::parse(demo)?;
    Ok((
        header.skill,
        header.episode,
        header.map,
        header.deathmatch != 0,
        header.respawn,
        header.fast,
        header.nomonsters,
        DEMO_HEADER_SIZE,
    ))
}

/// Extract episode/map bytes from runtime level names (`E1M5`, `MAP07`).
pub fn parse_level_episode_map(name: &str) -> Option<(u8, u8)> {
    let upper = name.trim().to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("MAP") {
        let map: u32 = rest.parse().ok()?;
        return (1..=255).contains(&map).then_some((1, map as u8));
    }
    let rest = upper.strip_prefix('E')?;
    let (episode, map) = rest.split_once('M')?;
    let episode: u32 = episode.parse().ok()?;
    let map: u32 = map.parse().ok()?;
    if (1..=255).contains(&episode) && (1..=255).contains(&map) {
        Some((episode as u8, map as u8))
    } else {
        None
    }
}

/// Detect the base game mode the way C `d_main.c:IdentifyVersion` does.
///
/// When the loaded source filename is one of the known IWAD names, that
/// filename selects the mode (so a `doom.wad` containing E4 maps stays
/// registered, matching C, while `doomu.wad` is retail). If the source has
/// no recognizable name (in-memory WADs/tests), fall back to map labels:
/// `MAP01` => commercial, `E4M1` => retail, E2/E3 => registered, E1-only =>
/// shareware.
pub fn detect_demo_game_mode(wad: &WadDirectory) -> GameMode {
    for (label, header) in wad.sources() {
        if header.is_none() {
            continue;
        }
        let Some(name) = Path::new(label)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        match name.as_str() {
            "doom2f.wad" | "doom2.wad" | "plutonia.wad" | "tnt.wad" => {
                return GameMode::Commercial;
            }
            "doomu.wad" => return GameMode::Retail,
            "doom.wad" => return GameMode::Registered,
            "doom1.wad" => return GameMode::Shareware,
            _ => {}
        }
    }
    if wad.check_num_for_name("MAP01").is_some() {
        GameMode::Commercial
    } else if wad.check_num_for_name("E4M1").is_some() {
        GameMode::Retail
    } else if wad.check_num_for_name("E2M1").is_some() || wad.check_num_for_name("E3M1").is_some() {
        GameMode::Registered
    } else if wad.check_num_for_name("E1M1").is_some() {
        GameMode::Shareware
    } else {
        GameMode::Indetermined
    }
}

/// `G_InitNew` episode/map clamping for the selected game mode.
fn clamp_demo_level(mode: GameMode, episode: u32, map: u32) -> (u32, u32) {
    let mut episode = episode;
    let mut map = map;
    if episode < 1 {
        episode = 1;
    }
    match mode {
        GameMode::Retail => {
            if episode > 4 {
                episode = 4;
            }
        }
        GameMode::Shareware => {
            if episode > 1 {
                episode = 1;
            }
        }
        _ => {
            if episode > 3 {
                episode = 3;
            }
        }
    }
    if map < 1 {
        map = 1;
    }
    if map > 9 && mode != GameMode::Commercial {
        map = 9;
    }
    (episode, map)
}

fn demo_map_name(mode: GameMode, episode: u32, map: u32) -> String {
    if mode == GameMode::Commercial {
        format!("MAP{map:02}")
    } else {
        format!("E{episode}M{map}")
    }
}

/// Playback behavior flags.
///
/// By default `play_demo`/`play_demo_with_mode` preserve the historical Rust
/// behavior of stopping a demo early when `GameState::level_completed` is
/// set (the map/intermission layer is not modeled in `GameState::tick`).
/// [`DemoPlayOptions::c_compat`] disables that early stop so playback ends
/// only at `DEMOMARKER`/EOF like C `G_CheckDemoStatus`/`G_ReadDemoTiccmd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoPlayOptions {
    /// Stop after a tic that sets `level_completed` (historical Rust default).
    pub stop_on_level_completed: bool,
    /// Optional safety cap; `None` bounds death by the demo byte length only.
    pub max_tics: Option<u32>,
}

impl Default for DemoPlayOptions {
    fn default() -> Self {
        Self {
            stop_on_level_completed: true,
            max_tics: None,
        }
    }
}

impl DemoPlayOptions {
    /// C-like playback: end only on `DEMOMARKER` or a clean EOF.
    pub fn c_compat() -> Self {
        Self {
            stop_on_level_completed: false,
            max_tics: None,
        }
    }
}

/// Encode one `ticcmd_t` into the 4 bytes stored in a demo stream:
/// `forwardmove`, `sidemove`, quantized `angleturn` high byte, `buttons`.
pub fn encode_demo_ticcmd(cmd: &TicCmd) -> [u8; 4] {
    // C performs `(cmd->angleturn + 128) >> 8` in 32-bit int before storing
    // the low byte; use i32 so i16 overflow (e.g. 32767 + 128) cannot panic.
    let angle_byte = (((i32::from(cmd.angle_turn) + 128) >> 8) & 0xff) as u8;
    [
        cmd.forward_move as u8,
        cmd.side_move as u8,
        angle_byte,
        cmd.buttons,
    ]
}

/// Decode a 4-byte demo `ticcmd_t` (`G_ReadDemoTiccmd`).
pub fn decode_demo_ticcmd(bytes: [u8; 4]) -> TicCmd {
    TicCmd {
        forward_move: bytes[0] as i8,
        side_move: bytes[1] as i8,
        angle_turn: ((u16::from(bytes[2]) << 8) as i16),
        consistancy: 0,
        chat_char: 0,
        buttons: bytes[3],
    }
}

/// Return the command exactly as playback will observe it, preserving the
/// non-stream fields (`consistancy`, `chat_char`) like C `G_WriteDemoTiccmd`'s
/// read-back.
pub fn quantize_demo_ticcmd(cmd: &TicCmd) -> TicCmd {
    let mut quantized = decode_demo_ticcmd(encode_demo_ticcmd(cmd));
    quantized.consistancy = cmd.consistancy;
    quantized.chat_char = cmd.chat_char;
    quantized
}

/// Play a version 109/110 demo synchronously, auto-detecting the game mode.
pub fn play_demo(
    wad: &WadDirectory,
    resources: Resources,
    demo: &[u8],
    skill_override: Option<Skill>,
) -> Result<DemoResult, GameError> {
    play_demo_with_options(
        wad,
        resources,
        demo,
        None,
        skill_override,
        DemoPlayOptions::default(),
    )
}

/// Play a version 109/110 demo with an explicit detected [`GameMode`].
pub fn play_demo_with_mode(
    wad: &WadDirectory,
    resources: Resources,
    demo: &[u8],
    game_mode: GameMode,
    skill_override: Option<Skill>,
) -> Result<DemoResult, GameError> {
    play_demo_with_options(
        wad,
        resources,
        demo,
        Some(game_mode),
        skill_override,
        DemoPlayOptions::default(),
    )
}

/// Play a version 109/110 demo with explicit mode and playback options.
pub fn play_demo_with_options(
    wad: &WadDirectory,
    resources: Resources,
    demo: &[u8],
    game_mode: Option<GameMode>,
    skill_override: Option<Skill>,
    options: DemoPlayOptions,
) -> Result<DemoResult, GameError> {
    let header = DemoHeader::parse(demo).map_err(GameError::Invalid)?;
    if header.playeringame[1] {
        return Err(GameError::Invalid(
            "netdemo/multiplayer demos (playeringame[1]) are not supported until M6".into(),
        ));
    }
    let active: Vec<usize> = header
        .playeringame
        .iter()
        .enumerate()
        .filter_map(|(i, &in_game)| in_game.then_some(i))
        .collect();
    if active.is_empty() {
        return Err(GameError::Invalid(
            "demo header has no players in game".into(),
        ));
    }
    if active.len() > 1 {
        return Err(GameError::Invalid(
            "multiplayer demos are not supported until M6".into(),
        ));
    }
    if !header.playeringame[header.consoleplayer] {
        return Err(GameError::Invalid(format!(
            "demo consoleplayer {} is not active in playeringame",
            header.consoleplayer
        )));
    }
    let active_player = active[0];

    let mode = match game_mode {
        Some(GameMode::Indetermined) | None => detect_demo_game_mode(wad),
        Some(mode) => mode,
    };
    let mode = if mode == GameMode::Indetermined {
        if wad
            .check_num_for_name(&format!("E{}M{}", header.episode, header.map))
            .is_some()
        {
            GameMode::Registered
        } else {
            GameMode::Commercial
        }
    } else {
        mode
    };
    let (episode, map) = clamp_demo_level(mode, header.episode, header.map);
    let map_name = demo_map_name(mode, episode, map);
    let skill = skill_override.unwrap_or(header.skill);

    let mut state = GameState::new(resources, mode, skill);
    state.deathmatch = i32::from(header.deathmatch);
    state.respawn_parm = header.respawn;
    state.fast_parm = header.fast;
    state.nomonsters = header.nomonsters;
    state.respawn_monsters = header.respawn || skill == Skill::Nightmare;
    state.console_player = header.consoleplayer;
    state.player_in_game = header.playeringame;
    state.netgame = false;
    state.load_level(wad, &map_name)?;

    let mut offset = DEMO_HEADER_SIZE;
    let mut tics = 0u32;
    let mut hashes = Vec::new();
    while offset < demo.len() {
        if demo[offset] == DEMOMARKER {
            break;
        }
        if offset + 4 > demo.len() {
            return Err(GameError::Invalid(
                "truncated demo ticcmd (1-3 trailing bytes before marker)".into(),
            ));
        }
        let cmd = decode_demo_ticcmd([
            demo[offset],
            demo[offset + 1],
            demo[offset + 2],
            demo[offset + 3],
        ]);
        offset += 4;
        state.players[active_player].cmd = cmd;
        state.tick();
        hashes.push(state.trace_hash());
        tics += 1;
        if options.stop_on_level_completed && state.level_completed {
            break;
        }
        if let Some(max_tics) = options.max_tics
            && tics >= max_tics
        {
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

/// Extract a named demo lump or `.lmp` file emulating C `-playdemo` name
/// resolution:
/// - an explicit `.lmp` name or any path (contains a separator) reads that
///   file directly;
/// - otherwise `<name>.lmp` in the current directory wins if it exists;
/// - otherwise fall back to a WAD lump named `<name>`.
pub fn demo_lump_or_file(wad: &WadDirectory, name: &str) -> Result<Vec<u8>, String> {
    if name.is_empty() {
        return Err("empty demo name".into());
    }
    let explicit_path = Path::new(name).is_absolute()
        || name.contains('/')
        || name.contains('\\')
        || Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lmp"));
    if explicit_path {
        return std::fs::read(name).map_err(|e| format!("failed to read {name}: {e}"));
    }
    let with_ext = format!("{name}.lmp");
    if Path::new(&with_ext).is_file() {
        return std::fs::read(&with_ext).map_err(|e| format!("failed to read {with_ext}: {e}"));
    }
    wad.read_lump_by_name(name)
        .map(|b| b.to_vec())
        .map_err(|e| format!("demo lump {name}: {e}"))
}

/// Encode a minimal valid version 110 recording of ticcmds for a level.
pub fn encode_demo(skill: Skill, episode: u8, map: u8, tics: &[TicCmd]) -> Vec<u8> {
    let header = DemoHeader {
        version: DEMO_VERSION,
        skill,
        episode: u32::from(episode),
        map: u32::from(map),
        deathmatch: 0,
        respawn: false,
        fast: false,
        nomonsters: false,
        consoleplayer: 0,
        playeringame: [true, false, false, false],
    };
    let mut out = Vec::with_capacity(DEMO_HEADER_SIZE + tics.len() * 4 + 1);
    out.extend_from_slice(&header.to_bytes());
    for cmd in tics {
        out.extend_from_slice(&encode_demo_ticcmd(cmd));
    }
    out.push(DEMOMARKER);
    out
}

/// Result status of [`DemoRecorder::record_cmd`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordStatus {
    /// Command was written and read back (quantized) into the demo.
    Recorded,
    /// Recording stopped (explicit stop flag or C `demoend - 16` boundary).
    Stopped,
}

impl RecordStatus {
    pub fn is_recorded(self) -> bool {
        matches!(self, RecordStatus::Recorded)
    }

    pub fn should_continue(self) -> bool {
        self.is_recorded()
    }
}

/// In-memory demo recorder implementing C `G_RecordDemo`/`G_BeginRecording`/
/// `G_WriteDemoTiccmd`. Always writes a version 110 header from the current
/// `GameState` when constructed via [`DemoRecorder::new`]/[`with_max_size`].
pub struct DemoRecorder {
    buffer: Vec<u8>,
    max_bytes: usize,
    stop_requested: bool,
    stopped: bool,
}

impl DemoRecorder {
    /// Begin recording the current level with the default C `maxsize`
    /// (0x20000 bytes). Writes version 110.
    pub fn new(state: &GameState) -> Result<Self, GameError> {
        Self::with_max_size(state, DEFAULT_MAXDEMO_BYTES)
    }

    /// Begin recording with an explicit total buffer limit in bytes
    /// (corresponds to C `-maxdemo N` * 1024, including the 13-byte header
    /// and terminating marker).
    pub fn with_max_size(state: &GameState, max_demo_bytes: usize) -> Result<Self, GameError> {
        let level = state
            .level
            .as_ref()
            .ok_or_else(|| GameError::Invalid("no level loaded to record a demo".into()))?;
        let (episode, map) = parse_level_episode_map(&level.name).ok_or_else(|| {
            GameError::Invalid(format!(
                "cannot derive episode/map from level name {}",
                level.name
            ))
        })?;
        if state.console_player >= MAXPLAYERS {
            return Err(GameError::Invalid(format!(
                "invalid console_player {} for demo recording",
                state.console_player
            )));
        }
        let deathmatch = u8::try_from(state.deathmatch).map_err(|_| {
            GameError::Invalid(format!(
                "invalid deathmatch value {} for demo recording",
                state.deathmatch
            ))
        })?;
        if deathmatch > 2 {
            return Err(GameError::Invalid(format!(
                "invalid deathmatch byte {deathmatch} (expected 0, 1, or 2)"
            )));
        }
        let header = DemoHeader {
            version: DEMO_VERSION_110,
            skill: state.skill,
            episode: u32::from(episode),
            map: u32::from(map),
            deathmatch,
            respawn: state.respawn_parm,
            fast: state.fast_parm,
            nomonsters: state.nomonsters,
            consoleplayer: state.console_player,
            playeringame: state.player_in_game,
        };
        Self::from_header(header, max_demo_bytes)
    }

    /// Begin recording with an explicit header and byte limit. Normal game
    /// recording uses version 110; 109 is accepted for compatibility tests.
    pub fn from_header(header: DemoHeader, max_demo_bytes: usize) -> Result<Self, GameError> {
        if header.version != DEMO_VERSION_109 && header.version != DEMO_VERSION_110 {
            return Err(GameError::Invalid(format!(
                "unsupported demo version {} for recording",
                header.version
            )));
        }
        if header.consoleplayer >= MAXPLAYERS {
            return Err(GameError::Invalid(format!(
                "invalid demo consoleplayer {}",
                header.consoleplayer
            )));
        }
        if header.episode > u32::from(u8::MAX) || header.map > u32::from(u8::MAX) {
            return Err(GameError::Invalid(
                "demo header episode/map does not fit in one byte".into(),
            ));
        }
        if max_demo_bytes < DEMO_HEADER_SIZE + 1 {
            return Err(GameError::Invalid(format!(
                "max demo size {max_demo_bytes} is too small for header + marker"
            )));
        }
        let mut buffer = Vec::with_capacity(DEMO_HEADER_SIZE + 64);
        buffer.extend_from_slice(&header.to_bytes());
        Ok(Self {
            buffer,
            max_bytes: max_demo_bytes,
            stop_requested: false,
            stopped: false,
        })
    }

    /// Request an orderly stop before the next command (C `gamekeydown['q']`).
    pub fn request_stop(&mut self) {
        self.stop_requested = true;
    }

    /// Alias for [`DemoRecorder::request_stop`].
    pub fn stop(&mut self) {
        self.request_stop();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped || self.stop_requested
    }

    pub fn bytes_written(&self) -> usize {
        self.buffer.len()
    }

    /// Equivalent to C `G_WriteDemoTiccmd`: encode 4 bytes, enforce the
    /// `demoend - 16` reserve, read back the quantized command, and return
    /// `(executed_cmd, status)`. The passed `cmd` is also updated in place.
    pub fn record_cmd(&mut self, cmd: &mut TicCmd) -> (TicCmd, RecordStatus) {
        let quantized = quantize_demo_ticcmd(cmd);
        if self.stopped || self.stop_requested {
            self.stopped = true;
            *cmd = quantized;
            return (quantized, RecordStatus::Stopped);
        }
        // C writes 4 bytes, rewinds demo_p to the command start, and compares
        // `demo_p > demoend - 16`. Checking the current offset before writing
        // yields the same byte stream and stop boundary without overwriting
        // the just-written command with the marker.
        if self.buffer.len() > self.max_bytes.saturating_sub(DEMO_RECORD_RESERVE) {
            self.stopped = true;
            *cmd = quantized;
            return (quantized, RecordStatus::Stopped);
        }
        let bytes = encode_demo_ticcmd(cmd);
        self.buffer.extend_from_slice(&bytes);
        let mut readback = decode_demo_ticcmd(bytes);
        readback.consistancy = cmd.consistancy;
        readback.chat_char = cmd.chat_char;
        *cmd = readback;
        (readback, RecordStatus::Recorded)
    }

    /// Append `DEMOMARKER` and return the recorded demo bytes.
    pub fn finish(mut self) -> Vec<u8> {
        if self.buffer.last().copied() != Some(DEMOMARKER) {
            self.buffer.push(DEMOMARKER);
        }
        self.buffer
    }
}
