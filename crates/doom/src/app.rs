// SPDX-License-Identifier: GPL-2.0-only

//! Playable single-player session, input/tic integration, UI compositing, and
//! native window handler for M3.
//!
//! `DoomSession` is deliberately independent of `winit`/`softbuffer`: tests
//! can drive it with synthetic events and render frames into its indexed
//! `Framebuffer`. `DoomApp` wraps it with the platform pacer/event loop.

use std::path::PathBuf;
use std::time::Instant;

use doom_core::wad::WadDirectory;
use doom_engine::demo::{DEMOMARKER, demo_lump_or_file, parse_demo_header};
use doom_engine::game::{GameMode, GameState, PlayerState, Skill, TicCmd};
use doom_engine::gfx::{Framebuffer, parse_playpal};
use doom_engine::render::{
    AspectPolicy, RenderTarget, Renderer, SectorHeights, ViewPose, ViewSettings,
    interpolate_sector_heights, interpolate_view_pose,
};
use doom_engine::resources::Resources;
use doom_engine::ui::{GameScreen, UiAction, UiKey, UiState};
use doom_platform::input::{
    KEY_DOWNARROW, KEY_LEFTARROW, KEY_PAUSE, KEY_RALT, KEY_RCTRL, KEY_RIGHTARROW, KEY_RSHIFT,
    KEY_SPACE, KEY_UPARROW, PlatformEvent,
};
use doom_platform::{
    AppControl, AppHandler, Config, FitMode, FramePacer, Presenter, SystemClock, WindowOptions,
};

use crate::cli::{
    RuntimeSettings, apply_settings_to_config, detect_game_mode, parse_args, resolve_settings,
};

// Doom movement/turn constants (`g_game.c`).
const FORWARD_MOVE: [i32; 2] = [0x19, 0x32];
const SIDE_MOVE: [i32; 2] = [0x18, 0x28];
const ANGLE_TURN: [i32; 3] = [640, 1280, 320];
const SLOW_TURNTICS: i32 = 6;
const MAX_PLMOVE: i32 = 0x32;

/// Button bits (`d_event.h`/`p_pspr.h`).
const BT_ATTACK: u8 = 1;
const BT_USE: u8 = 2;
const BT_CHANGE: u8 = 4;
const BT_WEAPONSHIFT: u8 = 3;

const LOGICAL_WIDTH: usize = 320;
const LOGICAL_HEIGHT: usize = 200;

/// Settings for constructing a playable `DoomSession`.
#[derive(Debug, Clone)]
pub struct SessionSettings {
    pub target: RenderTarget,
    pub skill: Skill,
    pub screenblocks: i32,
    pub detail: i32,
    pub show_messages: bool,
    pub mouse_sensitivity: i32,
    pub sfx_volume: i32,
    pub music_volume: i32,
    pub nomonsters: bool,
    pub fast: bool,
    pub respawn: bool,
    pub start_map: Option<String>,
    pub play_demo: Option<String>,
    pub wipe: bool,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            target: RenderTarget::classic(),
            skill: Skill::Medium,
            screenblocks: 9,
            detail: 0,
            show_messages: true,
            mouse_sensitivity: 5,
            sfx_volume: 8,
            music_volume: 8,
            nomonsters: false,
            fast: false,
            respawn: false,
            start_map: None,
            play_demo: None,
            wipe: true,
        }
    }
}

impl SessionSettings {
    pub fn from_runtime(settings: &RuntimeSettings) -> Self {
        Self {
            target: RenderTarget::new(settings.width, settings.height, settings.aspect),
            skill: settings.skill,
            screenblocks: settings.screenblocks,
            detail: settings.detail,
            show_messages: settings.show_messages,
            mouse_sensitivity: settings.mouse_sensitivity,
            sfx_volume: settings.sfx_volume,
            music_volume: settings.music_volume,
            nomonsters: settings.nomonsters,
            fast: settings.fast,
            respawn: settings.respawn,
            start_map: settings.start_map.clone(),
            play_demo: settings.play_demo.clone(),
            wipe: true,
        }
    }
}

#[derive(Debug)]
struct DemoPlayback {
    data: Vec<u8>,
    offset: usize,
    single: bool,
}

impl DemoPlayback {
    fn next_cmd(&mut self) -> Option<TicCmd> {
        if self.offset >= self.data.len() || self.data[self.offset] == DEMOMARKER {
            return None;
        }
        if self.offset + 4 > self.data.len() {
            return None;
        }
        let cmd = TicCmd {
            forward_move: self.data[self.offset] as i8,
            side_move: self.data[self.offset + 1] as i8,
            angle_turn: i16::from_be_bytes([self.data[self.offset + 2], 0]),
            consistancy: 0,
            chat_char: 0,
            buttons: self.data[self.offset + 3],
        };
        self.offset += 4;
        Some(cmd)
    }
}

/// One playable Doom session (world simulation, UI, software renderer, and
/// indexed output frame). Platform-independent and unit-testable.
pub struct DoomSession {
    pub wads: WadDirectory,
    pub state: GameState,
    pub ui: UiState,
    pub renderer: Renderer,
    pub target: RenderTarget,
    pub palettes: Vec<[u8; 768]>,
    /// Final composited indexed frame at the internal render target size.
    pub frame: Framebuffer,
    pub base_game_mode: GameMode,
    pub base_skill: Skill,
    demo: Option<DemoPlayback>,
    pub quit_requested: bool,
    pub title_demo_failed: bool,
    pub runtime_flags: SessionFlags,

    keys_down: [bool; 256],
    mouse_buttons: [bool; 8],
    mouse_accum_x: i32,
    mouse_accum_y: i32,
    pending_keys: Vec<(u8, bool)>,
    turnheld: i32,

    ui_fb: Framebuffer,
    ui_base: Framebuffer,
    last_view: (i32, i32),
    next_title_demo: u8,
    interpolation_enabled: bool,
    interpolation_alpha: u32,
    prev_pose: Option<ViewPose>,
    curr_pose: Option<ViewPose>,
    prev_sector_heights: Vec<SectorHeights>,
    curr_sector_heights: Vec<SectorHeights>,
}

#[derive(Debug, Clone, Copy)]
pub struct SessionFlags {
    pub nomonsters: bool,
    pub fast: bool,
    pub respawn: bool,
}

impl DoomSession {
    /// Create a session from loaded WADs and resolved startup settings.
    pub fn new(
        wads: WadDirectory,
        base_game_mode: GameMode,
        settings: SessionSettings,
    ) -> Result<Self, String> {
        let resources =
            Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
        let palettes = parse_playpal(&resources.playpal);
        let mut state = GameState::new(resources, base_game_mode, settings.skill);
        let target = RenderTarget {
            width: settings.target.width.max(64),
            height: settings.target.height.max(48),
            aspect: settings.target.aspect,
        };
        let view = ViewSettings {
            screenblocks: settings.screenblocks.clamp(3, 11),
            detail: settings.detail.clamp(0, 2),
        };
        let renderer = Renderer::new_with_target(&state.resources, view, target);
        let mut ui = UiState::new();
        ui.screenblocks = view.screenblocks;
        ui.detail_level = view.detail;
        ui.show_messages = settings.show_messages;
        ui.mouse_sensitivity = settings.mouse_sensitivity;
        ui.sfx_volume = settings.sfx_volume;
        ui.music_volume = settings.music_volume;
        ui.wipe_enabled = settings.wipe;
        ui.set_game_mode(base_game_mode);
        ui.skill = settings.skill;
        let flags = SessionFlags {
            nomonsters: settings.nomonsters,
            fast: settings.fast,
            respawn: settings.respawn,
        };
        state.nomonsters = flags.nomonsters;
        state.fast_parm = flags.fast;
        state.respawn_parm = flags.respawn;
        state.respawn_monsters = flags.respawn || settings.skill == Skill::Nightmare;

        let frame = Framebuffer::new(target.width, target.height);
        let mut session = Self {
            wads,
            state,
            ui,
            renderer,
            target,
            palettes,
            frame,
            base_game_mode,
            base_skill: settings.skill,
            demo: None,
            quit_requested: false,
            title_demo_failed: false,
            runtime_flags: flags,
            keys_down: [false; 256],
            mouse_buttons: [false; 8],
            mouse_accum_x: 0,
            mouse_accum_y: 0,
            pending_keys: Vec::new(),
            turnheld: 0,
            ui_fb: Framebuffer::new(LOGICAL_WIDTH, LOGICAL_HEIGHT),
            ui_base: Framebuffer::new(LOGICAL_WIDTH, LOGICAL_HEIGHT),
            last_view: (view.screenblocks, view.detail),
            next_title_demo: 1,
            interpolation_enabled: false,
            interpolation_alpha: 0,
            prev_pose: None,
            curr_pose: None,
            prev_sector_heights: Vec::new(),
            curr_sector_heights: Vec::new(),
        };
        session.ui.sync_from_state(&session.state);
        session.reset_interpolation_poses();
        let _ = session
            .state
            .sound
            .set_sfx_volume(settings.sfx_volume.clamp(0, 15));
        let _ = session
            .state
            .sound
            .set_music_volume(settings.music_volume.clamp(0, 15));

        if let Some(demo_name) = settings.play_demo {
            session.start_demo(&demo_name, true)?;
        } else if let Some(map) = settings.start_map {
            let (episode, map_num) = map_label_parts(&map);
            session.start_new_game(settings.skill, episode, map_num, false)?;
        }
        Ok(session)
    }

    /// Build a session using the currently resolved `.doomrc`/CLI settings.
    pub fn from_runtime(
        wads: WadDirectory,
        base_game_mode: GameMode,
        settings: &RuntimeSettings,
    ) -> Result<Self, String> {
        let session_settings = SessionSettings::from_runtime(settings);
        Self::new(wads, base_game_mode, session_settings)
    }

    /// Feed a platform input/lifecycle event.
    pub fn on_platform_event(&mut self, event: PlatformEvent) {
        match event {
            PlatformEvent::KeyDown(code) => {
                self.pending_keys.push((code, true));
            }
            PlatformEvent::KeyUp(code) => {
                self.pending_keys.push((code, false));
            }
            PlatformEvent::MouseMove { dx, dy } => {
                let (mx, my) = doom_platform::scale_mouse_delta(
                    i32::from(dx),
                    i32::from(dy),
                    self.ui.mouse_sensitivity,
                );
                self.mouse_accum_x = self.mouse_accum_x.saturating_add(mx);
                self.mouse_accum_y = self.mouse_accum_y.saturating_add(my);
            }
            PlatformEvent::MouseButton { button, down } => {
                if let Some(slot) = self.mouse_buttons.get_mut(usize::from(button)) {
                    *slot = down;
                }
            }
            PlatformEvent::FocusLost | PlatformEvent::QuitRequested => {
                self.on_input_focus_lost();
            }
        }
    }

    /// Drop held input and pending edges (focus loss/minimize/suspend).
    pub fn on_input_focus_lost(&mut self) {
        self.keys_down.fill(false);
        self.mouse_buttons.fill(false);
        self.mouse_accum_x = 0;
        self.mouse_accum_y = 0;
        self.pending_keys.clear();
        self.turnheld = 0;
    }

    /// True while the game is actively playing and wants relative mouse capture.
    pub fn wants_mouse_capture(&self) -> bool {
        self.ui.screen == GameScreen::Level
            && self.demo.is_none()
            && !self.ui.menu_is_open()
            && !self.state.paused
    }

    /// Mirror UI/config sound settings into the engine sound system.
    pub fn sync_sound_volumes(&mut self) {
        let sfx = self.ui.sfx_volume.clamp(0, 15);
        if self.state.sound.sfx_volume != sfx {
            let _ = self.state.sound.set_sfx_volume(sfx);
        }
        let music = self.ui.music_volume.clamp(0, 15);
        if self.state.sound.music_volume != music {
            let _ = self.state.sound.set_music_volume(music);
        }
    }

    /// Enable/disable presentation-only camera interpolation.
    pub fn set_interpolation(&mut self, enabled: bool) {
        self.interpolation_enabled = enabled;
    }

    /// Fraction of the current 35 Hz tic (micro-units, 0..=1_000_000) used by
    /// optional camera interpolation.
    pub fn set_interpolation_alpha(&mut self, alpha: u32) {
        self.interpolation_alpha = alpha.min(1_000_000);
    }

    fn capture_view_pose(&self) -> Option<ViewPose> {
        let player = &self.state.players[self.state.console_player.min(3)];
        let mo_id = player.mo?;
        let mo = &self.state.mobjs[mo_id.index()];
        Some(ViewPose {
            x: mo.x,
            y: mo.y,
            z: player.view_z,
            angle: mo.angle,
        })
    }

    fn capture_sector_heights(&self) -> Vec<SectorHeights> {
        self.state
            .level
            .as_ref()
            .map(|level| {
                level
                    .sectors
                    .iter()
                    .map(|sector| SectorHeights {
                        floor: sector.floor_height,
                        ceiling: sector.ceiling_height,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn reset_interpolation_poses(&mut self) {
        let pose = self.capture_view_pose();
        self.prev_pose = pose;
        self.curr_pose = pose;
        let heights = self.capture_sector_heights();
        self.prev_sector_heights = heights.clone();
        self.curr_sector_heights = heights;
    }

    /// Advance the simulation/UI by `ticks` fixed 35 Hz tics.
    pub fn tick_tics(&mut self, ticks: u32) {
        for _ in 0..ticks {
            if self.quit_requested {
                break;
            }
            self.tick_once();
        }
    }

    fn tick_once(&mut self) {
        self.sync_sound_volumes();
        self.process_pending_keys();
        self.apply_pending_actions();
        if self.ui.screen == GameScreen::Level && self.state.level.is_some() {
            if self.demo.is_some() {
                self.tick_demo();
            } else if !self.ui.menu_is_open() && !self.state.paused {
                if self.state.players[0].player_state == PlayerState::Reborn {
                    self.reload_after_death();
                    self.ui.tick(&mut self.state);
                    self.apply_pending_actions();
                } else {
                    let before_pose = self.capture_view_pose();
                    let before_sector_heights = self.capture_sector_heights();
                    let cmd = self.build_ticcmd();
                    self.state.players[0].cmd = cmd;
                    self.state.tick();
                    let reloaded = self.after_level_tick();
                    if !reloaded {
                        self.prev_pose = before_pose;
                        self.curr_pose = self.capture_view_pose();
                        self.prev_sector_heights = before_sector_heights;
                        self.curr_sector_heights = self.capture_sector_heights();
                    }
                    self.ui.tick(&mut self.state);
                    self.apply_pending_actions();
                }
            } else {
                // Menus/pause freeze the world in single-player, but UI timers
                // and menu animations still advance at tic rate.
                self.mouse_accum_x = 0;
                self.mouse_accum_y = 0;
                self.turnheld = 0;
                self.ui.tick(&mut self.state);
                self.apply_pending_actions();
            }
        } else {
            // Title, intermission, and finale screens advance on tic rate.
            self.mouse_accum_x = 0;
            self.mouse_accum_y = 0;
            self.ui.tick(&mut self.state);
            self.apply_pending_actions();
        }
        self.sync_sound_volumes();
        for sfx in self.ui.take_sounds() {
            self.state.start_sound(None, sfx);
        }
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
    }

    fn tick_demo(&mut self) {
        if self.state.level_completed {
            self.finish_demo();
            return;
        }
        let cmd = self.demo.as_mut().and_then(DemoPlayback::next_cmd);
        let Some(cmd) = cmd else {
            self.finish_demo();
            return;
        };
        self.state.players[0].cmd = cmd;
        self.state.tick();
        self.after_level_tick();
        self.ui.tick(&mut self.state);
        self.apply_pending_actions();
        if self.state.level_completed && self.demo.is_some() {
            self.finish_demo();
        }
    }

    fn after_level_tick(&mut self) -> bool {
        if self.state.level_completed {
            return false;
        }
        if self.state.players[0].player_state == PlayerState::Reborn {
            self.reload_after_death();
            return true;
        }
        false
    }

    fn reload_after_death(&mut self) {
        let Some(map_name) = self.state.level.as_ref().map(|level| level.name.clone()) else {
            return;
        };
        let _ = self.state.load_level(&self.wads, &map_name);
        self.ui.set_gamestate(GameScreen::Level);
        self.clear_gameplay_input();
        self.reset_interpolation_poses();
    }

    fn clear_gameplay_input(&mut self) {
        self.keys_down.fill(false);
        self.mouse_buttons.fill(false);
        self.mouse_accum_x = 0;
        self.mouse_accum_y = 0;
        self.turnheld = 0;
    }

    fn ui_would_consume_key(&self, code: u8) -> bool {
        if self.ui.menu_is_open() {
            return true;
        }
        match self.ui.screen {
            GameScreen::Title | GameScreen::DemoScreen => true,
            GameScreen::Intermission | GameScreen::Finale => true,
            GameScreen::Level => {
                let key = UiKey::from_doom_key(code);
                match key {
                    UiKey::Escape
                    | UiKey::F1
                    | UiKey::F4
                    | UiKey::F5
                    | UiKey::F8
                    | UiKey::F10
                    | UiKey::Tab
                    | UiKey::Minus
                    | UiKey::Equals => true,
                    UiKey::Left | UiKey::Right | UiKey::Up | UiKey::Down
                        if self.ui.automap_active =>
                    {
                        true
                    }
                    UiKey::Char(c) if self.ui.automap_active && matches!(c, b'g' | b'f') => true,
                    _ => false,
                }
            }
        }
    }

    fn process_pending_keys(&mut self) {
        let pending = std::mem::take(&mut self.pending_keys);
        for (code, down) in pending {
            if !down {
                self.keys_down[usize::from(code)] = false;
                continue;
            }
            if code == KEY_PAUSE {
                if self.ui.screen == GameScreen::Level
                    && self.demo.is_none()
                    && self.state.level.is_some()
                {
                    self.state.paused = !self.state.paused;
                }
                continue;
            }
            let consumed = self.ui_would_consume_key(code);
            let key = UiKey::from_doom_key(code);
            let action = self.ui.handle_key(key);
            if !consumed
                && self.ui.screen == GameScreen::Level
                && self.demo.is_none()
                && self.state.level.is_some()
            {
                self.keys_down[usize::from(code)] = true;
            }
            self.apply_ui_action(action);
        }
    }

    fn apply_pending_actions(&mut self) {
        loop {
            let action = self.ui.take_action();
            if action == UiAction::None {
                break;
            }
            self.apply_ui_action(action);
        }
    }

    fn apply_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::Quit => {
                self.quit_requested = true;
            }
            UiAction::SetScreenBlocks(blocks) => {
                self.ui.screenblocks = blocks.clamp(3, 11);
                self.sync_view_size();
            }
            UiAction::ToggleDetail => {
                self.sync_view_size();
            }
            UiAction::StartGame {
                skill,
                episode,
                map,
            } => {
                let next_level = self.ui.screen == GameScreen::Intermission;
                let result = self.start_new_game(skill, episode, map, next_level);
                if let Err(err) = result {
                    eprintln!("DOOM: could not start game: {err}");
                    self.ui.set_gamestate(GameScreen::Title);
                }
            }
            UiAction::StartDemo(which) => {
                if self.title_demo_failed && which.is_none() {
                    return;
                }
                let mut started = false;
                let attempts = if which.is_some() { 1 } else { 3 };
                for _ in 0..attempts {
                    let n = match which {
                        Some(n) => Some(n),
                        None => {
                            let n = self.next_title_demo;
                            self.next_title_demo = if n >= 3 { 1 } else { n + 1 };
                            Some(n)
                        }
                    };
                    let Some(n) = n.filter(|n| (1..=9).contains(n)) else {
                        continue;
                    };
                    let name = format!("DEMO{n}");
                    if self.wads.check_num_for_name(&name).is_some()
                        && self.start_demo(&name, false).is_ok()
                    {
                        started = true;
                        break;
                    }
                }
                if !started {
                    if which.is_none() {
                        self.title_demo_failed = true;
                    }
                    self.ui.screen = GameScreen::Title;
                    self.ui.auto_flow = true;
                }
            }
        }
    }

    fn sync_view_size(&mut self) {
        let view = (
            self.ui.screenblocks.clamp(3, 11),
            self.ui.detail_level.clamp(0, 2),
        );
        if view != self.last_view {
            self.renderer.set_view_size(view.0, view.1);
            self.last_view = view;
        }
    }

    fn map_name_for(&self, episode: i32, map: i32) -> String {
        if self.base_game_mode.is_commercial() {
            format!("MAP{:02}", map.clamp(1, 32))
        } else {
            format!("E{}M{}", episode.clamp(1, 4), map.clamp(1, 9))
        }
    }

    fn start_new_game(
        &mut self,
        skill: Skill,
        episode: i32,
        map: i32,
        next_level: bool,
    ) -> Result<(), String> {
        let map_name = self.map_name_for(episode, map);
        self.start_new_game_map(skill, &map_name, episode, map, next_level)
    }

    fn start_new_game_map(
        &mut self,
        skill: Skill,
        map_name: &str,
        episode: i32,
        map: i32,
        next_level: bool,
    ) -> Result<(), String> {
        if self.wads.check_num_for_name(map_name).is_none() {
            return Err(format!("map {map_name} not found in WAD"));
        }
        self.demo = None;
        self.state.game_mode = self.base_game_mode;
        self.state.skill = skill;
        self.state.deathmatch = 0;
        self.state.netgame = false;
        self.state.nomonsters = self.runtime_flags.nomonsters;
        self.state.fast_parm = self.runtime_flags.fast;
        self.state.respawn_parm = self.runtime_flags.respawn;
        self.state.respawn_monsters = self.runtime_flags.respawn || skill == Skill::Nightmare;
        self.state.level_completed = false;
        self.state.secret_exit = false;
        if next_level {
            self.state.finish_level_player(0);
            self.state
                .load_next_level(&self.wads, map_name)
                .map_err(|e| format!("failed to load {map_name}: {e}"))?;
        } else {
            self.state
                .load_level(&self.wads, map_name)
                .map_err(|e| format!("failed to load {map_name}: {e}"))?;
        }
        self.state.paused = false;
        self.clear_gameplay_input();
        self.ui.set_game_mode(self.base_game_mode);
        self.ui.skill = skill;
        self.ui.set_episode_map(episode, map);
        self.ui.set_gamestate(GameScreen::Level);
        self.ui.auto_flow = true;
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
        self.sync_view_size();
        self.reset_interpolation_poses();
        Ok(())
    }

    /// Start playback of a WAD lump demo (e.g. `DEMO1`) or `.lmp` file.
    pub fn start_demo(&mut self, demo_name: &str, single: bool) -> Result<(), String> {
        let demo = demo_lump_or_file(&self.wads, demo_name)?;
        let (skill, episode, map, deathmatch, respawn, fast, nomonsters, offset) =
            parse_demo_header(&demo)?;
        let e_label = format!("E{episode}M{map}");
        let (mode, map_name) = if self.wads.check_num_for_name(&e_label).is_some() {
            let mode = if self.base_game_mode.is_commercial() {
                GameMode::Registered
            } else {
                self.base_game_mode
            };
            (mode, e_label)
        } else {
            (GameMode::Commercial, format!("MAP{:02}", map))
        };
        if self.wads.check_num_for_name(&map_name).is_none() {
            return Err(format!("demo map {map_name} not found"));
        }
        self.state.game_mode = mode;
        self.state.skill = skill;
        self.state.deathmatch = i32::from(deathmatch);
        self.state.netgame = false;
        self.state.respawn_parm = respawn;
        self.state.fast_parm = fast;
        self.state.nomonsters = nomonsters;
        self.state.respawn_monsters = respawn || skill == Skill::Nightmare;
        self.state.level_completed = false;
        self.state.secret_exit = false;
        self.state
            .load_level(&self.wads, &map_name)
            .map_err(|e| format!("failed to load demo {map_name}: {e}"))?;
        self.state.paused = false;
        self.clear_gameplay_input();
        self.ui.set_game_mode(mode);
        self.ui.skill = skill;
        self.ui.set_episode_map(episode as i32, map as i32);
        self.ui.set_gamestate(GameScreen::Level);
        self.ui.auto_flow = false;
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
        self.demo = Some(DemoPlayback {
            data: demo,
            offset,
            single,
        });
        self.quit_requested = false;
        self.sync_view_size();
        self.reset_interpolation_poses();
        Ok(())
    }

    fn finish_demo(&mut self) {
        let Some(demo) = self.demo.take() else {
            return;
        };
        if demo.single {
            self.quit_requested = true;
            return;
        }
        self.restore_title_after_demo();
    }

    fn restore_title_after_demo(&mut self) {
        self.state.game_mode = self.base_game_mode;
        self.state.skill = self.base_skill;
        self.state.deathmatch = 0;
        self.state.netgame = false;
        self.state.nomonsters = self.runtime_flags.nomonsters;
        self.state.fast_parm = self.runtime_flags.fast;
        self.state.respawn_parm = self.runtime_flags.respawn;
        self.state.respawn_monsters =
            self.runtime_flags.respawn || self.base_skill == Skill::Nightmare;
        self.state.paused = false;
        self.clear_gameplay_input();
        self.ui.set_game_mode(self.base_game_mode);
        self.ui.skill = self.base_skill;
        self.ui.set_episode_map(1, 1);
        self.ui.set_gamestate(GameScreen::Title);
        self.ui.auto_flow = true;
    }

    fn build_ticcmd(&mut self) -> TicCmd {
        let key = |code: u8| self.keys_down[usize::from(code)];
        let strafe = key(KEY_RALT) || self.mouse_buttons[1];
        let speed = key(KEY_RSHIFT);
        let moving_turn = key(KEY_RIGHTARROW) || key(KEY_LEFTARROW);
        if moving_turn {
            self.turnheld = self.turnheld.saturating_add(1);
        } else {
            self.turnheld = 0;
        }
        let tspeed = if self.turnheld < SLOW_TURNTICS {
            2
        } else if speed {
            1
        } else {
            0
        };
        let move_speed = usize::from(speed);

        let mut forward = 0i32;
        let mut side = 0i32;
        let mut angle_turn = 0i32;
        let mut buttons = 0u8;

        if strafe {
            if key(KEY_RIGHTARROW) {
                side += SIDE_MOVE[move_speed];
            }
            if key(KEY_LEFTARROW) {
                side -= SIDE_MOVE[move_speed];
            }
        } else {
            if key(KEY_RIGHTARROW) {
                angle_turn -= ANGLE_TURN[tspeed];
            }
            if key(KEY_LEFTARROW) {
                angle_turn += ANGLE_TURN[tspeed];
            }
        }
        if key(KEY_UPARROW) || key(b'w') {
            forward += FORWARD_MOVE[move_speed];
        }
        if key(KEY_DOWNARROW) || key(b's') {
            forward -= FORWARD_MOVE[move_speed];
        }
        if key(b',') || key(b'a') {
            side -= SIDE_MOVE[move_speed];
        }
        if key(b'.') || key(b'd') {
            side += SIDE_MOVE[move_speed];
        }
        if key(KEY_RCTRL) || self.mouse_buttons[0] {
            buttons |= BT_ATTACK;
        }
        if key(KEY_SPACE) {
            buttons |= BT_USE;
        }
        for i in 0..7usize {
            if key(b'1' + i as u8) {
                buttons |= BT_CHANGE;
                buttons |= (i as u8) << BT_WEAPONSHIFT;
                break;
            }
        }
        if self.mouse_buttons[2] {
            forward += FORWARD_MOVE[move_speed];
        }

        // Relative mouse deltas accumulated since the last tic.
        forward += self.mouse_accum_y;
        if strafe {
            side += self.mouse_accum_x.saturating_mul(2);
        } else {
            angle_turn -= self.mouse_accum_x.saturating_mul(8);
        }
        self.mouse_accum_x = 0;
        self.mouse_accum_y = 0;

        forward = forward.clamp(-MAX_PLMOVE, MAX_PLMOVE);
        side = side.clamp(-MAX_PLMOVE, MAX_PLMOVE);
        TicCmd {
            forward_move: forward as i8,
            side_move: side as i8,
            angle_turn: angle_turn as i16,
            consistancy: 0,
            chat_char: 0,
            buttons,
        }
    }

    /// Render the current screen into `self.frame`, compositing UI at the
    /// chosen internal resolution/aspect.
    pub fn render_frame(&mut self) {
        self.sync_view_size();
        self.renderer.screen.clear(0);
        let render_world = self.ui.screen == GameScreen::Level
            && self.state.level.is_some()
            && !self.ui.automap_active;
        if render_world {
            let interpolated_pose = if self.interpolation_enabled
                && self.demo.is_none()
                && !self.ui.menu_is_open()
                && !self.state.paused
                && self.interpolation_alpha > 0
            {
                match (self.prev_pose, self.curr_pose) {
                    (Some(prev), Some(curr)) => {
                        Some(interpolate_view_pose(prev, curr, self.interpolation_alpha))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let interpolated_sector_heights = interpolated_pose.map(|_| {
                interpolate_sector_heights(
                    &self.prev_sector_heights,
                    &self.curr_sector_heights,
                    self.interpolation_alpha,
                )
            });
            self.renderer.render_player_view_with_pose_and_heights(
                &self.state,
                self.state.console_player,
                interpolated_pose,
                interpolated_sector_heights.as_deref(),
            );
            if self.renderer.screenblocks != 11 {
                self.fill_view_border();
            }
        }
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());

        if self.target.width == LOGICAL_WIDTH && self.target.height == LOGICAL_HEIGHT {
            // Exact classic path: draw UI straight onto the 320x200 buffer.
            self.ui.draw(
                &mut self.renderer.screen,
                &self.state,
                &self.state.resources,
            );
            self.frame
                .pixels
                .copy_from_slice(&self.renderer.screen.pixels);
            return;
        }

        // High-resolution/widescreen path: render logical UI at 320x200, then
        // composite it over the true high-resolution world.
        downscale_world_to_logical(&self.renderer.screen, &self.renderer, &mut self.ui_fb);
        self.ui_base.pixels.copy_from_slice(&self.ui_fb.pixels);
        self.ui
            .draw(&mut self.ui_fb, &self.state, &self.state.resources);
        let full_ui = self.ui.screen != GameScreen::Level || self.ui.automap_active;
        let wiping = self.ui.wipe_active();
        if full_ui || wiping {
            self.frame.clear(0);
            if wiping {
                // Melt transitions cover the complete target so no old world
                // strip stays visible outside the 4:3 UI area.
                scale_logical_full(&self.ui_fb, &mut self.frame);
            } else {
                scale_logical_to_rect(&self.ui_fb, &mut self.frame, &self.renderer);
            }
        } else {
            self.frame
                .pixels
                .copy_from_slice(&self.renderer.screen.pixels);
            overlay_changed_logical(&self.ui_base, &self.ui_fb, &mut self.frame, &self.renderer);
        }
    }

    /// Fill the area around a reduced-size viewport with the classic Doom
    /// tiled border flat (`R_FillBackScreen` approximation) so screenblocks
    /// below 11 do not show bare black margins on high-res/widescreen targets.
    fn fill_view_border(&mut self) {
        let flat_name = if self.state.game_mode == GameMode::Commercial {
            "GRNROCK"
        } else {
            "FLOOR7_2"
        };
        let Some(flat) = self
            .state
            .resources
            .wad
            .read_lump_by_name(flat_name)
            .ok()
            .and_then(|data| data.get(0..4096))
            .map(|slice| slice.to_vec())
        else {
            return;
        };
        let screen = &mut self.renderer.screen;
        let sw = screen.width;
        let sh = screen.height;
        let cx = self.renderer.content_x.max(0) as usize;
        let cy = self.renderer.content_y.max(0) as usize;
        let cw = (self.renderer.content_width.max(1) as usize).min(sw.saturating_sub(cx));
        let ch = (self.renderer.content_height.max(1) as usize).min(sh.saturating_sub(cy));
        if cw == 0 || ch == 0 {
            return;
        }
        let world_x0 = cx;
        let world_x1 = if self.renderer.aspect_policy == AspectPolicy::Widescreen
            && self.renderer.extra_width > 0
        {
            (cx + self.renderer.content_width.max(0) as usize
                + self.renderer.extra_width.max(0) as usize)
                .min(sw)
        } else {
            (cx + cw).min(sw)
        };
        let sbar_top = (cy + ch * 168 / 200).min(sh);
        let vx0 = (self.renderer.viewwindowx.max(0) as usize).min(sw);
        let vy0 = (self.renderer.viewwindowy.max(0) as usize).min(sh);
        let vx1 = vx0
            .saturating_add(self.renderer.scaledviewwidth.max(0) as usize)
            .min(sw);
        let vy1 = vy0
            .saturating_add(self.renderer.viewheight.max(0) as usize)
            .min(sh);
        for ty in cy..sbar_top {
            let ly = ((ty - cy) * 200 / ch) & 63;
            let flat_row = ly * 64;
            let row = ty * sw;
            for tx in world_x0..world_x1 {
                if tx >= vx0 && tx < vx1 && ty >= vy0 && ty < vy1 {
                    continue;
                }
                let lx = ((tx.saturating_sub(cx)) * 320 / cw) & 63;
                screen.pixels[row + tx] = flat[flat_row + lx];
            }
        }
    }

    /// Palette for presentation including damage/bonus/radiation shifts.
    pub fn frame_palette(&self) -> [u8; 768] {
        let mut palette_index = 0usize;
        if self.ui.screen == GameScreen::Level {
            let player = &self.state.players[self.state.console_player.min(3)];
            let mut cnt = player.damage_count;
            if player.powers[1] != 0 {
                let bzc = 12 - (player.powers[1] >> 6);
                if bzc > cnt {
                    cnt = bzc;
                }
            }
            if cnt != 0 {
                let mut idx = ((cnt + 7) >> 3).clamp(1, 7) as usize;
                // ST_doPaletteStuff adds STARTREDPALS (1), capped at 7.
                idx = idx.min(7) + 1;
                palette_index = idx;
            } else if player.bonus_count != 0 {
                let mut idx = ((player.bonus_count + 7) >> 3).clamp(1, 3) as usize;
                // STARTBONUSPALS (9), capped at NUMBONUSPALS-1 (3).
                idx = idx.min(3) + 9;
                palette_index = idx;
            } else if player.powers[3] > 4 * 32 || (player.powers[3] & 8) != 0 {
                palette_index = 13;
            }
        }
        self.palettes
            .get(palette_index)
            .copied()
            .unwrap_or([0u8; 768])
    }
}

fn map_label_parts(label: &str) -> (i32, i32) {
    let upper = label.to_ascii_uppercase();
    if let Some((episode, map)) = doom_engine::ui::parse_map_label(&upper) {
        (episode, map)
    } else if let Some(rest) = upper.strip_prefix("MAP") {
        let map = rest.parse::<i32>().unwrap_or(1);
        (1, map)
    } else {
        (1, 1)
    }
}

fn layout_rect(renderer: &Renderer) -> (usize, usize, usize, usize) {
    // In widescreen mode the renderer's `content_*` describes the 4:3 view
    // scale and `extra_width` extends the world horizontally. Logical UI
    // remains 4:3 and is centered over the full target (including the extra
    // width); pillarbox mode already centers `content_x`.
    let extra_offset = if renderer.aspect_policy == AspectPolicy::Widescreen {
        renderer.extra_width.max(0) / 2
    } else {
        0
    };
    let cx = (renderer.content_x + extra_offset).max(0) as usize;
    let cy = renderer.content_y.max(0) as usize;
    let cw = renderer.content_width.max(1) as usize;
    let ch = renderer.content_height.max(1) as usize;
    (cx, cy, cw, ch)
}

fn downscale_world_to_logical(world: &Framebuffer, renderer: &Renderer, out: &mut Framebuffer) {
    let (cx, cy, cw, ch) = layout_rect(renderer);
    let max_x = world.width.saturating_sub(1);
    let max_y = world.height.saturating_sub(1);
    for ly in 0..LOGICAL_HEIGHT {
        let sy = cy + (ly * ch) / LOGICAL_HEIGHT;
        let sy = sy.min(max_y);
        let src_row = sy * world.width;
        let dst_row = ly * LOGICAL_WIDTH;
        for lx in 0..LOGICAL_WIDTH {
            let sx = cx + (lx * cw) / LOGICAL_WIDTH;
            let sx = sx.min(max_x);
            out.pixels[dst_row + lx] = world.pixels[src_row + sx];
        }
    }
}

/// Scale the full 320x200 logical UI frame into the renderer's 4:3 content
/// rectangle, leaving letterbox/pillarbox bars black.
fn scale_logical_to_rect(src: &Framebuffer, dst: &mut Framebuffer, renderer: &Renderer) {
    let (cx, cy, cw, ch) = layout_rect(renderer);
    if cx >= dst.width || cy >= dst.height {
        return;
    }
    let cw = cw.min(dst.width - cx);
    let ch = ch.min(dst.height - cy);
    let mut row = vec![0u8; cw];
    for ly in 0..LOGICAL_HEIGHT {
        let y0 = cy + (ly * ch) / LOGICAL_HEIGHT;
        let y1 = cy + ((ly + 1) * ch) / LOGICAL_HEIGHT;
        if y1 <= y0 {
            continue;
        }
        row.fill(0);
        for lx in 0..LOGICAL_WIDTH {
            let x0 = (lx * cw) / LOGICAL_WIDTH;
            let x1 = ((lx + 1) * cw) / LOGICAL_WIDTH;
            if x1 > x0 {
                row[x0..x1].fill(src.pixels[ly * LOGICAL_WIDTH + lx]);
            }
        }
        for ty in y0..y1 {
            let dst_row = ty * dst.width + cx;
            dst.pixels[dst_row..dst_row + cw].copy_from_slice(&row);
        }
    }
}

/// Stretch a full 320x200 logical frame over the entire target (used only
/// for transient melt-wipe frames so they cover every presented pixel).
fn scale_logical_full(src: &Framebuffer, dst: &mut Framebuffer) {
    let w = dst.width;
    let h = dst.height;
    if w == 0 || h == 0 {
        return;
    }
    for ty in 0..h {
        let sy = (ty * LOGICAL_HEIGHT) / h;
        let src_row = sy * LOGICAL_WIDTH;
        let dst_row = ty * w;
        for tx in 0..w {
            let sx = (tx * LOGICAL_WIDTH) / w;
            dst.pixels[dst_row + tx] = src.pixels[src_row + sx];
        }
    }
}

/// Composite only logical pixels that the UI changed relative to the
/// downscaled world underneath, keeping high-resolution world pixels intact.
fn overlay_changed_logical(
    base: &Framebuffer,
    ui: &Framebuffer,
    dst: &mut Framebuffer,
    renderer: &Renderer,
) {
    let (cx, cy, cw, ch) = layout_rect(renderer);
    if cx >= dst.width || cy >= dst.height {
        return;
    }
    let cw = cw.min(dst.width - cx);
    let ch = ch.min(dst.height - cy);
    for ly in 0..LOGICAL_HEIGHT {
        let y0 = cy + (ly * ch) / LOGICAL_HEIGHT;
        let y1 = cy + ((ly + 1) * ch) / LOGICAL_HEIGHT;
        if y1 <= y0 {
            continue;
        }
        let src_row = ly * LOGICAL_WIDTH;
        for lx in 0..LOGICAL_WIDTH {
            let color = ui.pixels[src_row + lx];
            if color == base.pixels[src_row + lx] {
                continue;
            }
            let x0 = cx + (lx * cw) / LOGICAL_WIDTH;
            let x1 = cx + ((lx + 1) * cw) / LOGICAL_WIDTH;
            if x1 <= x0 {
                continue;
            }
            for ty in y0..y1 {
                let row = ty * dst.width;
                dst.pixels[row + x0..row + x1].fill(color);
            }
        }
    }
}

/// Native window application wrapper around [`DoomSession`].
pub struct DoomApp {
    pub session: DoomSession,
    pacer: FramePacer,
    clock: SystemClock,
    fit: FitMode,
    config: Config,
    config_path: Option<PathBuf>,
    interpolate: bool,
    frame_dirty: bool,
    captured: bool,
    last_fullscreen: bool,
    saved: bool,
    audio: Option<crate::audio::AudioHandle>,
}

impl DoomApp {
    pub fn new(
        session: DoomSession,
        config: Config,
        config_path: Option<PathBuf>,
        fit: FitMode,
        max_fps: u32,
        interpolate: bool,
        fullscreen: bool,
    ) -> Self {
        let pacer = FramePacer::with_limits(4, max_fps);
        let mut session = session;
        session.set_interpolation(interpolate);
        Self {
            session,
            pacer,
            clock: SystemClock::new(),
            fit,
            config,
            config_path,
            interpolate,
            frame_dirty: true,
            captured: false,
            last_fullscreen: fullscreen,
            saved: false,
            audio: None,
        }
    }

    pub fn set_audio(&mut self, audio: Option<crate::audio::AudioHandle>) {
        self.audio = audio;
    }

    pub fn save_config(&mut self, fullscreen: bool) {
        if self.saved {
            return;
        }
        let Some(path) = self.config_path.clone() else {
            self.saved = true;
            return;
        };
        let mut cfg = self.config.clone();
        cfg.screenblocks = self.session.ui.screenblocks.clamp(3, 11);
        cfg.detaillevel = self.session.ui.detail_level.clamp(0, 2);
        cfg.screen_width = self.session.target.width as u32;
        cfg.screen_height = self.session.target.height as u32;
        cfg.fullscreen = fullscreen;
        cfg.fit = self.fit;
        cfg.aspect = match self.session.renderer.aspect_policy {
            AspectPolicy::Widescreen => doom_platform::AspectMode::Widescreen,
            AspectPolicy::Pillarbox43 => doom_platform::AspectMode::Pillarbox43,
        };
        // Reflect menu-adjustable options back into `.doomrc`.
        let mut runtime = RuntimeSettings {
            width: cfg.screen_width as usize,
            height: cfg.screen_height as usize,
            aspect: self.session.renderer.aspect_policy,
            fullscreen,
            fit: self.fit,
            max_fps: self.pacer.max_fps(),
            screenblocks: cfg.screenblocks,
            detail: cfg.detaillevel,
            show_messages: self.session.ui.show_messages,
            mouse_sensitivity: self.session.ui.mouse_sensitivity,
            sfx_volume: self.session.ui.sfx_volume,
            music_volume: self.session.ui.music_volume,
            interpolate: self.interpolate,
            skill: self.session.ui.skill,
            start_map: None,
            play_demo: None,
            timedemo: None,
            nomonsters: self.session.runtime_flags.nomonsters,
            fast: self.session.runtime_flags.fast,
            respawn: self.session.runtime_flags.respawn,
            audio: self.audio.is_some(),
        };
        runtime.max_fps = self.pacer.max_fps();
        apply_settings_to_config(&runtime, &mut cfg);
        if let Err(err) = cfg.save(&path) {
            eprintln!("DOOM: failed to save config {}: {err}", path.display());
        }
        self.config = cfg;
        self.saved = true;
    }

    fn step_and_render(&mut self) {
        let step = self.pacer.step_clock(&self.clock);
        if step.tics > 0 {
            self.session.tick_tics(step.tics);
            self.frame_dirty = true;
        }
        self.session.sync_sound_volumes();
        let commands = self.session.state.sound.take_commands();
        if let Some(audio) = &mut self.audio {
            audio.send_commands(commands);
            if let Some(err) = audio.take_error() {
                eprintln!("DOOM: audio stream error: {err}");
            }
        }
        self.session
            .set_interpolation_alpha(step.interpolation_alpha);
        if self.frame_dirty || self.interpolate {
            self.session.render_frame();
            self.frame_dirty = false;
        }
    }

    fn present_frame(&mut self, presenter: &mut Presenter) {
        let palette = self.session.frame_palette();
        if let Err(err) = presenter.present_indexed(
            &self.session.frame.pixels,
            self.session.frame.width,
            self.session.frame.height,
            &palette,
            self.fit,
        ) {
            eprintln!("DOOM: presentation error: {err}");
            self.session.quit_requested = true;
        }
    }
}

impl AppHandler for DoomApp {
    fn on_event(&mut self, event: PlatformEvent, control: &mut AppControl) {
        match event {
            PlatformEvent::QuitRequested => {
                self.save_config(control.is_fullscreen());
                control.exit();
            }
            PlatformEvent::FocusLost => {
                self.session.on_input_focus_lost();
                self.pacer.on_focus_lost();
            }
            PlatformEvent::KeyDown(code) if code == doom_platform::input::KEY_F11 => {
                control.toggle_fullscreen();
                self.last_fullscreen = control.is_fullscreen();
            }
            other => self.session.on_platform_event(other),
        }
    }

    fn on_frame(&mut self, presenter: &mut Presenter) {
        self.step_and_render();
        self.present_frame(presenter);
    }

    fn on_frame_with_control(&mut self, presenter: &mut Presenter, control: &mut AppControl) {
        self.step_and_render();
        self.present_frame(presenter);

        let want_capture = self.session.wants_mouse_capture();
        if want_capture != self.captured {
            control.set_mouse_capture(want_capture);
            self.captured = want_capture;
        }
        self.last_fullscreen = control.is_fullscreen();
        if self.session.quit_requested {
            self.save_config(self.last_fullscreen);
            control.exit();
        }
    }
}

/// Compute the native window startup size from the internal render target.
/// 320x200 defaults to a comfortable 640x400 window; larger targets open at
/// their own size unless they exceed a typical desktop, in which case both
/// dimensions are scaled down proportionally.
pub fn initial_window_size(width: usize, height: usize) -> (u32, u32) {
    // Classic 320x200 and the doubled 640x400 legacy buffer are 4:3 on screen
    // (non-square pixels); open an 800x600 4:3 window so FitMode::Fit fills it.
    if (width == LOGICAL_WIDTH && height == LOGICAL_HEIGHT) || (width == 640 && height == 400) {
        return (800, 600);
    }
    const MAX_W: usize = 1600;
    const MAX_H: usize = 1000;
    let mut w = width.max(1);
    let mut h = height.max(1);
    if w > MAX_W || h > MAX_H {
        let scale = w.div_ceil(MAX_W).max(h.div_ceil(MAX_H));
        w = (w / scale).max(1);
        h = (h / scale).max(1);
    }
    (w as u32, h as u32)
}

/// Entry point for launching the playable interactive game from arguments.
pub fn run_interactive(args: &[String]) -> Result<(), String> {
    let expanded = crate::cli::expand_response_files(args)?;
    let cli = parse_args(&expanded)?;
    if cli.help {
        crate::print_usage();
        return Ok(());
    }

    // Load `.doomrc` (if present) before resolving settings.
    let config_path = doom_platform::resolve_config_path(cli.config.as_deref());
    let config = match &config_path {
        Some(path) => match Config::load_or_default(path) {
            Ok(cfg) => cfg,
            Err(err) => {
                eprintln!(
                    "DOOM: failed to read config {}: {err}; using defaults",
                    path.display()
                );
                Config::default()
            }
        },
        None => Config::default(),
    };

    let wad_path = crate::resolve_iwad_path(cli.wad.as_deref())?;
    let mut wads = WadDirectory::new();
    wads.add_file(&wad_path)
        .map_err(|e| format!("failed to load {}: {e}", wad_path.display()))?;
    let game_mode = detect_game_mode(Some(&wad_path), &wads);
    for pwad in &cli.pwads {
        wads.add_file(pwad)
            .map_err(|e| format!("failed to load PWAD {}: {e}", pwad.display()))?;
    }

    let settings = resolve_settings(&cli, &config, game_mode)?;
    if let Some(demo_name) = &settings.timedemo {
        drop(wads);
        return run_timedemo(&wad_path, &cli.pwads, demo_name);
    }
    let mut session = DoomSession::from_runtime(wads, game_mode, &settings)?;
    if let Some(channels) = config
        .extra("snd_channels")
        .and_then(|value| value.parse::<usize>().ok())
    {
        session.state.sound.set_num_channels(channels.clamp(1, 8));
    }
    let (win_w, win_h) = initial_window_size(settings.width, settings.height);
    let mut app = DoomApp::new(
        session,
        config,
        config_path,
        settings.fit,
        settings.max_fps,
        settings.interpolate,
        settings.fullscreen,
    );
    if settings.audio {
        match crate::audio::AudioHandle::open() {
            Ok(audio) => app.set_audio(Some(audio)),
            Err(err) => eprintln!("DOOM: audio unavailable ({err}); continuing without sound"),
        }
    }
    let options = WindowOptions {
        width: win_w,
        height: win_h,
        title: "DOOM — Rust port".to_string(),
        fullscreen: settings.fullscreen,
        max_fps: settings.max_fps,
    };
    doom_platform::run_window_with_options(options, &mut app).map_err(|e| e.to_string())
}

/// Synchronous `-timedemo` benchmark (no window, bypasses vsync).
pub fn run_timedemo(
    iwad_path: &std::path::Path,
    pwads: &[PathBuf],
    demo_name: &str,
) -> Result<(), String> {
    let mut wads = WadDirectory::new();
    wads.add_file(iwad_path)
        .map_err(|e| format!("failed to load {}: {e}", iwad_path.display()))?;
    for pwad in pwads {
        wads.add_file(pwad)
            .map_err(|e| format!("failed to load PWAD {}: {e}", pwad.display()))?;
    }
    let demo = demo_lump_or_file(&wads, demo_name)?;
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let start = Instant::now();
    let result =
        doom_engine::demo::play_demo(&wads, resources, &demo, None).map_err(|e| e.to_string())?;
    let elapsed = start.elapsed();
    let realtics = (elapsed.as_secs_f64() * 35.0).round().max(1.0) as u64;
    println!(
        "timed {} gametics in {} realtics ({} tics, {:.2}s, hash {:#018x})",
        result.tics,
        realtics,
        result.tics,
        elapsed.as_secs_f64(),
        result.final_hash
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::path::Path;

    fn wad_dir() -> PathBuf {
        if let Ok(dir) = env::var("DOOM_TEST_WADS") {
            return PathBuf::from(dir);
        }
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("testdata")
            .join("wads")
    }

    fn load_test_wad() -> Option<(WadDirectory, GameMode)> {
        let entries = std::fs::read_dir(wad_dir()).ok()?;
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
            })
            .collect();
        paths.sort();
        let path = paths.into_iter().next()?;
        let mut wads = WadDirectory::new();
        wads.add_file(&path).ok()?;
        let mode = detect_game_mode(Some(&path), &wads);
        Some((wads, mode))
    }

    fn first_map(wads: &WadDirectory) -> Option<String> {
        for label in ["E1M1", "E1M2", "E2M1", "E3M1", "E4M1", "MAP01", "MAP02"] {
            if wads.check_num_for_name(label).is_some() {
                return Some(label.to_string());
            }
        }
        None
    }

    fn map_session(
        wads: &WadDirectory,
        mode: GameMode,
        map: &str,
        target: RenderTarget,
        screenblocks: i32,
    ) -> DoomSession {
        let wads_copy = wads.clone();
        let settings = SessionSettings {
            target,
            screenblocks,
            start_map: Some(map.to_string()),
            ..SessionSettings::default()
        };
        DoomSession::new(wads_copy, mode, settings).expect("session")
    }

    #[test]
    fn high_resolution_and_aspect_never_change_simulation() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let variations = [
            RenderTarget::classic(),
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
        ];
        let mut hashes = Vec::new();
        for target in variations {
            let mut session = map_session(&wads, mode, &map, target, 11);
            session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
            session.on_platform_event(PlatformEvent::KeyDown(KEY_RIGHTARROW));
            session.tick_tics(35);
            session.render_frame();
            assert_eq!(session.frame.width, target.width);
            assert_eq!(session.frame.height, target.height);
            assert_eq!(session.state.leveltime, 35);
            hashes.push((
                session.state.trace_hash(),
                session.state.rng.prnd_index(),
                session.state.players[0].mo.is_some(),
            ));
        }
        assert!(hashes.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn high_res_compositing_centers_ui_and_keeps_world_pixels() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut session = map_session(
            &wads,
            mode,
            &map,
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            11,
        );
        session.tick_tics(2);
        session.render_frame();
        assert_eq!(session.frame.pixels.len(), 1280 * 720);
        let nonzero = session.frame.pixels.iter().filter(|&&p| p != 0).count();
        assert!(
            nonzero > (1280 * 720) / 8,
            "widescreen world frame unexpectedly blank ({nonzero})"
        );
        // Widescreen world fills the extra horizontal region.
        let extra_x = 1200usize;
        let extra_nonzero = (0..720)
            .filter(|&y| session.frame.pixels[y * 1280 + extra_x] != 0)
            .count();
        assert!(
            extra_nonzero > 50,
            "widescreen extra region not rendered ({extra_nonzero})"
        );

        // Title screen: logical UI is centered in a 960x720 4:3 rect with
        // black pillarbox bars on a 1280x720 target.
        let mut title = DoomSession::new(
            wads.clone(),
            mode,
            SessionSettings {
                target: RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
                screenblocks: 11,
                ..SessionSettings::default()
            },
        )
        .expect("title session");
        title.tick_tics(1);
        title.render_frame();
        let left_bar_nonzero = (0..720)
            .filter(|&y| title.frame.pixels[y * 1280] != 0)
            .count();
        assert_eq!(left_bar_nonzero, 0, "title pillarbox left bar not black");
        let center_nonzero = (0..720)
            .filter(|&y| title.frame.pixels[y * 1280 + 640] != 0)
            .count();
        assert!(center_nonzero > 100, "title art not visible");
    }

    #[test]
    fn status_bar_is_anchored_bottom_at_high_resolution() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut session = map_session(
            &wads,
            mode,
            &map,
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            9,
        );
        session.tick_tics(2);
        session.render_frame();
        // Logical status bar occupies y=168..199 -> scaled 504..599 at 800x600.
        let bar_nonzero = (504..600)
            .flat_map(|y| (0..800).map(move |x| y * 800 + x))
            .filter(|&i| session.frame.pixels[i] != 0)
            .count();
        assert!(
            bar_nonzero > 2000,
            "status bar not visible at bottom ({bar_nonzero} pixels)"
        );
        let top_nonzero = (0..96)
            .flat_map(|y| (0..800).map(move |x| y * 800 + x))
            .filter(|&i| session.frame.pixels[i] != 0)
            .count();
        assert!(top_nonzero > 500, "world view missing at 800x600");
        // Screenblocks 9 border around the viewport uses the tiled flat, not
        // bare black margins (top-left corner is outside the 720x432 view).
        let border_nonzero = (0..36)
            .flat_map(|y| (0..40).map(move |x| y * 800 + x))
            .filter(|&i| session.frame.pixels[i] != 0)
            .count();
        assert!(
            border_nonzero > 1000,
            "viewport border pattern missing ({border_nonzero})"
        );
    }

    #[test]
    fn demo_playback_advances_deterministically_across_targets() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("DEMO1").is_none() {
            return;
        }
        for target in [
            RenderTarget::classic(),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
        ] {
            let settings = SessionSettings {
                target,
                screenblocks: 11,
                play_demo: Some("DEMO1".to_string()),
                ..SessionSettings::default()
            };
            let mut session = DoomSession::new(wads.clone(), mode, settings).expect("demo");
            session.tick_tics(30);
            session.render_frame();
            assert_eq!(session.state.leveltime, 30);
            assert!(session.demo.is_some());
            let nonzero = session.frame.pixels.iter().filter(|&&p| p != 0).count();
            assert!(nonzero > session.frame.pixels.len() / 10);
        }
    }

    #[test]
    fn menu_escape_request_quit_works_without_renderer() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                target: RenderTarget::classic(),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ESCAPE));
        session.tick_tics(1);
        assert!(session.ui.menu_is_open());
        // Close menu and use F10's direct quit prompt -> y.
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ESCAPE));
        session.tick_tics(1);
        assert!(!session.ui.menu_is_open());
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_F10));
        session.tick_tics(1);
        session.on_platform_event(PlatformEvent::KeyDown(b'y'));
        session.tick_tics(1);
        assert!(session.quit_requested);
    }

    #[test]
    fn pacing_at_60_and_120_hz_yields_35_tics_per_second() {
        for hz in [60u64, 120] {
            let mut pacer = FramePacer::new();
            let mut total = 0u64;
            let ns_per_frame = 1_000_000_000u64 / hz;
            let remainder = 1_000_000_000u64 % hz;
            let mut acc = 0u64;
            for _ in 0..hz * 10 {
                let mut delta = ns_per_frame;
                acc += remainder;
                if acc >= hz {
                    acc -= hz;
                    delta += 1;
                }
                total += u64::from(pacer.step(delta).tics);
            }
            assert_eq!(total, 350, "wrong tic count at {hz} Hz");
        }
    }

    #[test]
    fn input_is_delivered_on_tic_boundaries_and_mouse_accumulates() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut session = map_session(&wads, mode, &map, RenderTarget::classic(), 11);
        assert_eq!(session.state.leveltime, 0);
        let start_angle =
            session.state.mobjs[session.state.players[0].mo.expect("player mobj").index()].angle;
        session.on_platform_event(PlatformEvent::KeyDown(b'w'));
        session.on_platform_event(PlatformEvent::MouseMove { dx: 1, dy: 0 });
        // No tic yet: world state and command are untouched.
        assert_eq!(session.state.leveltime, 0);
        assert_eq!(
            session.state.mobjs[session.state.players[0].mo.unwrap().index()].angle,
            start_angle
        );
        session.tick_tics(1);
        assert_eq!(session.state.leveltime, 1);
        // sensitivity 5 => raw dx 1 -> mousex 4 -> angle_turn -32.
        assert_eq!(session.state.players[0].cmd.angle_turn, -32);
        assert_ne!(
            session.state.mobjs[session.state.players[0].mo.unwrap().index()].angle,
            start_angle
        );
    }

    #[test]
    fn menu_starts_game_and_screenblocks_keys_resize_renderer() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                target: RenderTarget::new(800, 600, AspectPolicy::Widescreen),
                screenblocks: 9,
                ..SessionSettings::default()
            },
        )
        .expect("session");
        // Escape -> Main, Enter -> Episode, Enter -> Skill (Medium), Enter -> game.
        let send = |session: &mut DoomSession, code: u8| {
            session.on_platform_event(PlatformEvent::KeyDown(code));
            session.tick_tics(1);
        };
        send(&mut session, doom_platform::input::KEY_ESCAPE);
        assert!(session.ui.menu_is_open());
        send(&mut session, doom_platform::input::KEY_ENTER);
        send(&mut session, doom_platform::input::KEY_ENTER);
        send(&mut session, doom_platform::input::KEY_ENTER);
        assert_eq!(session.ui.screen, GameScreen::Level);
        assert_eq!(
            session.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M1")
        );
        assert!(!session.ui.menu_is_open());
        assert_eq!(session.state.skill, Skill::Medium);
        session.render_frame();
        assert_eq!(session.frame.width, 800);
        let before = session.ui.screenblocks;
        send(&mut session, b'=');
        assert_eq!(session.ui.screenblocks, before + 1);
        session.render_frame();
        let bottom_nonzero = (468..600)
            .flat_map(|y| (0..800).map(move |x| y * 800 + x))
            .filter(|&i| session.frame.pixels[i] != 0)
            .count();
        assert!(bottom_nonzero > 1000);
    }

    #[test]
    fn automap_intermission_and_level_transition_work() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let mut session = map_session(
            &wads,
            mode,
            "E1M1",
            RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
            11,
        );
        session.tick_tics(2);
        session.render_frame();
        let world_hash = session.frame.region_hash(0, 0, 1280, 720);
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_TAB));
        session.tick_tics(1);
        assert!(session.ui.automap_active);
        session.render_frame();
        let map_hash = session.frame.region_hash(0, 0, 1280, 720);
        assert_ne!(world_hash, map_hash);
        // Pillarbox bars stay black in automap mode.
        assert_eq!(
            (0..720)
                .filter(|&y| session.frame.pixels[y * 1280] != 0)
                .count(),
            0
        );
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_TAB));
        session.tick_tics(1);
        assert!(!session.ui.automap_active);

        // Complete the level; UI advances to intermission, then to E1M2.
        session.state.level_completed = true;
        session.tick_tics(1);
        assert_eq!(session.ui.screen, GameScreen::Intermission);
        session.render_frame();
        // Melt wipes cover the full target; wait for it to finish before
        // checking the 4:3 pillarbox framing of the intermission screen.
        for _ in 0..300 {
            if !session.ui.wipe_active() {
                break;
            }
            session.tick_tics(1);
            session.render_frame();
        }
        assert!(!session.ui.wipe_active());
        assert_eq!(
            (0..720)
                .filter(|&y| session.frame.pixels[y * 1280] != 0)
                .count(),
            0
        );
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ENTER));
        session.tick_tics(1);
        if wads.check_num_for_name("E1M2").is_some() {
            assert_eq!(session.ui.screen, GameScreen::Level);
            assert_eq!(
                session.state.level.as_ref().map(|l| l.name.as_str()),
                Some("E1M2")
            );
        }
    }

    #[test]
    fn next_level_preserves_inventory_and_resets_level_counters() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() || wads.check_num_for_name("E1M2").is_none() {
            return;
        }
        let mut session = map_session(&wads, mode, "E1M1", RenderTarget::classic(), 11);
        session.state.players[0].health = 37;
        session.state.players[0].armor_points = 42;
        session.state.players[0].ammo[0] = 123;
        session.state.players[0].cards[0] = true;
        session.state.players[0].powers[3] = 500;
        session.state.players[0].kill_count = 4;
        session.state.players[0].item_count = 2;
        session.state.players[0].secret_count = 1;
        if let Some(mo_id) = session.state.players[0].mo {
            session.state.mobjs[mo_id.index()].health = 37;
        }
        session.state.level_completed = true;
        session.tick_tics(1);
        assert_eq!(session.ui.screen, GameScreen::Intermission);
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ENTER));
        session.tick_tics(1);
        assert_eq!(
            session.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M2")
        );
        let player = &session.state.players[0];
        assert_eq!(player.health, 37);
        assert_eq!(player.armor_points, 42);
        assert_eq!(player.ammo[0], 123);
        assert!(!player.cards[0]);
        assert_eq!(player.powers[3], 0);
        assert_eq!(player.kill_count, 0);
        assert_eq!(player.item_count, 0);
        assert_eq!(player.secret_count, 0);
        // The fresh player mobj carries the preserved health.
        let mo = &session.state.mobjs[player.mo.expect("player mobj").index()];
        assert_eq!(mo.health, 37);
    }

    #[test]
    fn wipe_renders_across_high_res_target_then_finishes() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                target: RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
                screenblocks: 9,
                start_map: Some("E1M1".to_string()),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.tick_tics(4);
        session.render_frame();
        // Transition begins on first render after the title screen.
        session.ui.set_gamestate(GameScreen::Title);
        session.tick_tics(1);
        session.render_frame();
        session.ui.screen = GameScreen::Level;
        session.tick_tics(1);
        session.render_frame();
        if session.ui.wipe_active() {
            let wipe_hash = session.frame.region_hash(0, 0, 1280, 720);
            assert_ne!(wipe_hash, 0);
        }
        for _ in 0..300 {
            if !session.ui.wipe_active() {
                break;
            }
            session.tick_tics(1);
            session.render_frame();
        }
        assert!(!session.ui.wipe_active());
    }

    #[test]
    fn optional_camera_interpolation_changes_only_presentation() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut plain = map_session(&wads, mode, &map, RenderTarget::classic(), 11);
        let mut interp = map_session(&wads, mode, &map, RenderTarget::classic(), 11);
        interp.set_interpolation(true);
        for session in [&mut plain, &mut interp] {
            session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
            session.tick_tics(4);
            session.render_frame();
        }
        // Between tics the pose interpolates between previous/current view.
        interp.set_interpolation_alpha(0);
        interp.render_frame();
        let frame_start = interp.frame.region_hash(0, 0, 320, 200);
        interp.set_interpolation_alpha(600_000);
        interp.render_frame();
        let frame_mid = interp.frame.region_hash(0, 0, 320, 200);
        assert_ne!(frame_start, frame_mid);
        interp.set_interpolation_alpha(1_000_000);
        interp.render_frame();
        assert_eq!(plain.state.trace_hash(), interp.state.trace_hash());
        assert_eq!(plain.state.rng.prnd_index(), interp.state.rng.prnd_index());
    }

    #[test]
    fn optional_sector_height_interpolation_changes_only_presentation() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut interp = map_session(&wads, mode, &map, RenderTarget::classic(), 11);
        interp.set_interpolation(true);
        let trace_before = interp.state.trace_hash();
        let rnd_before = interp.state.rng.rnd_index();

        interp.set_interpolation_alpha(1_000_000);
        interp.render_frame();
        let end_hash = interp.frame.region_hash(0, 0, 320, 200);

        // Model a previous tic whose ceilings were 16 units lower.
        let mut prev = interp.curr_sector_heights.clone();
        for (i, heights) in prev.iter_mut().enumerate() {
            let current = &interp.curr_sector_heights[i];
            if current.ceiling > current.floor + 16 * doom_core::fixed::FRACUNIT {
                heights.ceiling = heights
                    .ceiling
                    .wrapping_sub(16 * doom_core::fixed::FRACUNIT);
            }
        }
        interp.prev_sector_heights = prev;
        interp.set_interpolation_alpha(500_000);
        interp.render_frame();
        let mid_hash = interp.frame.region_hash(0, 0, 320, 200);
        assert_ne!(
            mid_hash, end_hash,
            "sector-height interpolation did not affect presentation"
        );
        assert_eq!(interp.state.trace_hash(), trace_before);
        assert_eq!(interp.state.rng.rnd_index(), rnd_before);
    }

    #[test]
    fn config_saves_ui_and_high_res_settings() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                target: RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        let path = std::env::temp_dir().join(format!(
            "doom-app-config-{}-{}.cfg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut app = DoomApp::new(
            session,
            Config::default(),
            Some(path.clone()),
            FitMode::Integer,
            75,
            true,
            false,
        );
        app.session.ui.screenblocks = 11;
        app.session.ui.detail_level = 1;
        app.session.ui.mouse_sensitivity = 8;
        app.save_config(true);
        let saved = Config::load(&path).expect("saved config");
        let _ = std::fs::remove_file(&path);
        assert_eq!(saved.screenblocks, 11);
        assert_eq!(saved.detaillevel, 1);
        assert_eq!((saved.screen_width, saved.screen_height), (1280, 720));
        assert_eq!(saved.aspect, doom_platform::AspectMode::Pillarbox43);
        assert_eq!(saved.fit, FitMode::Integer);
        assert_eq!(saved.max_fps, 75);
        assert!(saved.fullscreen);
        assert!(saved.interpolate);
        assert_eq!(saved.mouse_sensitivity, 8);
    }

    #[test]
    fn palette_shift_selects_playpal_rows() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                target: RenderTarget::classic(),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        if session.palettes.len() < 14 {
            return;
        }
        assert_eq!(session.frame_palette(), session.palettes[0]);
        session.ui.screen = GameScreen::Level;
        session.state.players[0].damage_count = 8;
        assert_eq!(session.frame_palette(), session.palettes[2]);
        session.state.players[0].damage_count = 0;
        session.state.players[0].bonus_count = 8;
        assert_eq!(session.frame_palette(), session.palettes[10]);
        session.state.players[0].bonus_count = 0;
        session.state.players[0].powers[3] = 500;
        assert_eq!(session.frame_palette(), session.palettes[13]);
    }

    #[test]
    fn window_size_scaling_and_map_parts() {
        assert_eq!(initial_window_size(320, 200), (800, 600));
        assert_eq!(initial_window_size(640, 400), (800, 600));
        assert_eq!(initial_window_size(800, 600), (800, 600));
        assert_eq!(initial_window_size(1920, 1080), (960, 540));
        assert_eq!(map_label_parts("E2M5"), (2, 5));
        assert_eq!(map_label_parts("MAP07"), (1, 7));
    }
}
