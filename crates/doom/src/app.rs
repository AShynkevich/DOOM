// SPDX-License-Identifier: GPL-2.0-only

//! Playable single-player session, input/tic integration, UI compositing, and
//! native window handler for M3.
//!
//! `DoomSession` is deliberately independent of `winit`/`softbuffer`: tests
//! can drive it with synthetic events and render frames into its indexed
//! `Framebuffer`. `DoomApp` wraps it with the platform pacer/event loop.

use std::path::PathBuf;
use std::time::Instant;

use doom_core::fixed::Fixed;
use doom_core::wad::WadDirectory;
use doom_engine::demo::{
    DEMOMARKER, DemoHeader, DemoRecorder, RecordStatus, demo_lump_or_file, parse_level_episode_map,
};
use doom_engine::game::{GameMode, GameState, MAXPLAYERS, PlayerState, Skill, TicCmd};
use doom_engine::gfx::{Framebuffer, gamma_palette, parse_playpal};
use doom_engine::net::{NetEvent, NetPacket, SetupInfo};
use doom_engine::render::{
    AspectPolicy, RenderTarget, Renderer, SectorHeights, ViewPose, ViewSettings,
    interpolate_sector_heights, interpolate_view_pose,
};
use doom_engine::resources::Resources;
use doom_engine::save::load_save_meta;
use doom_engine::ui::{
    GameScreen, KEY_BINDING_COUNT, KeyBindingAction, MenuState, NUM_SAVE_SLOTS, QUICK_SAVE_SLOT,
    UiAction, UiKey, UiState, draw_automap_view_with_pose,
};
use doom_platform::input::{KEY_PAUSE, KEY_RALT, KEY_RSHIFT, PlatformEvent};
#[cfg(test)]
use doom_platform::input::{KEY_RIGHTARROW, KEY_UPARROW};
use doom_platform::paths::{FilterMode, RendererBackend};
use doom_platform::{
    AppControl, AppHandler, Config, FitMode, FramePacer, InputBindings, Presenter, SystemClock,
    WindowOptions,
};

use crate::cli::{
    NetOptions, RuntimeSettings, apply_settings_to_config, detect_game_mode, parse_args,
    resolve_settings,
};
use crate::net_runtime::NetRuntime;

// Doom movement/turn constants (`g_game.c`).
const ANGLE_TURN: [i32; 3] = [640, 1280, 320];
const SLOW_TURNTICS: i32 = 6;

/// Button bits (`d_event.h`/`p_pspr.h`).
const BT_ATTACK: u8 = 1;
const BT_USE: u8 = 2;
const BT_CHANGE: u8 = 4;
const BT_WEAPONSHIFT: u8 = 3;
const BT_SPECIAL: u8 = 128;
const BTS_SPECIALMASK: u8 = 3;
const BTS_PAUSE: u8 = 1;
const BTS_SAVEGAME: u8 = 2;
const BTS_SAVEMASK: u8 = 4 + 8 + 16;
const BTS_SAVESHIFT: u8 = 2;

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
    pub bindings: InputBindings,
    pub turbo_scale: i32,
    pub usegamma: i32,
    pub snd_channels: i32,
    pub renderer: RendererBackend,
    pub filter: FilterMode,
    pub mouselook: bool,
    pub mouselook_invert: bool,
    pub mouselook_sensitivity: i32,
    pub record: Option<String>,
    pub max_demo_bytes: usize,
    pub fit: FitMode,
    pub save_env: Option<doom_platform::EnvContext>,
    pub net: Option<NetOptions>,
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
            bindings: InputBindings::default(),
            turbo_scale: 100,
            usegamma: 0,
            snd_channels: 3,
            renderer: RendererBackend::Software,
            filter: FilterMode::Nearest,
            mouselook: false,
            mouselook_invert: false,
            mouselook_sensitivity: 5,
            record: None,
            max_demo_bytes: crate::cli::DEFAULT_MAX_DEMO_BYTES,
            fit: FitMode::Fit,
            save_env: None,
            net: None,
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
            bindings: settings.key_bindings.clone(),
            turbo_scale: settings.turbo_scale,
            usegamma: settings.usegamma,
            snd_channels: settings.snd_channels,
            renderer: settings.renderer,
            filter: settings.filter,
            mouselook: settings.mouselook,
            mouselook_invert: settings.mouselook_invert,
            mouselook_sensitivity: settings.mouselook_sensitivity,
            record: settings.record.clone(),
            max_demo_bytes: settings.max_demo_bytes,
            fit: settings.fit,
            save_env: None,
            net: settings.net.clone(),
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
    bindings: InputBindings,
    forward_move: [i32; 2],
    side_move: [i32; 2],
    max_plmove: i32,
    dclick_time: i32,
    dclick_state: i32,
    dclicks: i32,
    dclick_time2: i32,
    dclick_state2: i32,
    dclicks2: i32,
    pub usegamma: i32,
    /// M8 opt-in mouselook state; pitch is a signed BAM angle (positive up).
    pub mouselook: bool,
    pub mouselook_invert: bool,
    pub mouselook_sensitivity: i32,
    pub mouselook_pitch: i32,
    mouse_look_accum: i32,
    pub pending_error: Option<String>,
    net: Option<NetRuntime>,
    net_send_pause: bool,
    net_send_save: Option<u32>,
    savedescription: Option<String>,
    pending_save: Option<(u32, String)>,
    recorder: Option<DemoRecorder>,
    record_name: Option<String>,
    max_demo_bytes: usize,
    save_env: Option<doom_platform::EnvContext>,

    ui_fb: Framebuffer,
    ui_base: Framebuffer,
    automap_fb: Framebuffer,
    last_view: (i32, i32),
    next_title_demo: u8,
    interpolation_enabled: bool,
    interpolation_alpha: u32,
    prev_pose: Option<ViewPose>,
    curr_pose: Option<ViewPose>,
    prev_sector_heights: Vec<SectorHeights>,
    curr_sector_heights: Vec<SectorHeights>,
    prev_automap_pan: (Fixed, Fixed),
    curr_automap_pan: (Fixed, Fixed),
}

fn fit_index(mode: FitMode) -> i32 {
    match mode {
        FitMode::Fit => 0,
        FitMode::Integer => 1,
        FitMode::Stretch => 2,
    }
}

fn fit_from_index(index: i32) -> FitMode {
    match index {
        1 => FitMode::Integer,
        2 => FitMode::Stretch,
        _ => FitMode::Fit,
    }
}

fn key_bindings_to_ui(bindings: &InputBindings) -> [u8; KEY_BINDING_COUNT] {
    let mut keys = [0u8; KEY_BINDING_COUNT];
    keys[KeyBindingAction::MoveForward.index()] = bindings.key_up;
    keys[KeyBindingAction::MoveBackward.index()] = bindings.key_down;
    keys[KeyBindingAction::TurnLeft.index()] = bindings.key_left;
    keys[KeyBindingAction::TurnRight.index()] = bindings.key_right;
    keys[KeyBindingAction::StrafeLeft.index()] = bindings.key_strafeleft;
    keys[KeyBindingAction::StrafeRight.index()] = bindings.key_straferight;
    keys[KeyBindingAction::Fire.index()] = bindings.key_fire;
    keys[KeyBindingAction::Use.index()] = bindings.key_use;
    keys[KeyBindingAction::StrafeModifier.index()] = bindings.key_strafe;
    keys[KeyBindingAction::Run.index()] = bindings.key_speed;
    keys
}

fn apply_ui_key_bindings(bindings: &mut InputBindings, keys: [u8; KEY_BINDING_COUNT]) {
    bindings.key_up = keys[KeyBindingAction::MoveForward.index()];
    bindings.key_down = keys[KeyBindingAction::MoveBackward.index()];
    bindings.key_left = keys[KeyBindingAction::TurnLeft.index()];
    bindings.key_right = keys[KeyBindingAction::TurnRight.index()];
    bindings.key_strafeleft = keys[KeyBindingAction::StrafeLeft.index()];
    bindings.key_straferight = keys[KeyBindingAction::StrafeRight.index()];
    bindings.key_fire = keys[KeyBindingAction::Fire.index()];
    bindings.key_use = keys[KeyBindingAction::Use.index()];
    bindings.key_strafe = keys[KeyBindingAction::StrafeModifier.index()];
    bindings.key_speed = keys[KeyBindingAction::Run.index()];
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
        let mut settings = settings;
        let mut net_runtime: Option<NetRuntime> = None;
        if let Some(options) = settings.net.clone() {
            let leader_info = build_net_setup_info(base_game_mode, &settings, &options);
            let (runtime, info) = crate::net_runtime::establish(&options, leader_info)?;
            let mut negotiated = options.clone();
            negotiated.deathmatch = i32::from(info.deathmatch);
            negotiated.ticdup = i32::from(info.ticdup);
            negotiated.extratic = info.extratic;
            negotiated.timer_minutes = (info.timer_minutes > 0).then_some(info.timer_minutes);
            settings.net = Some(negotiated);
            settings.skill = info.skill;
            settings.nomonsters = info.nomonsters;
            settings.fast = info.fast;
            settings.respawn = info.respawn;
            let map_name = if base_game_mode.is_commercial() {
                format!("MAP{:02}", info.map.clamp(1, 32))
            } else {
                format!("E{}M{}", info.episode.clamp(1, 4), info.map.clamp(1, 9))
            };
            settings.start_map = Some(map_name);
            net_runtime = Some(runtime);
        }
        let resources =
            Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
        let palettes = parse_playpal(&resources.playpal);
        let mut state = GameState::new(resources, base_game_mode, settings.skill);
        state
            .sound
            .set_num_channels(settings.snd_channels.clamp(1, 8) as usize);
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
        ui.set_external_wipe(target.width != LOGICAL_WIDTH || target.height != LOGICAL_HEIGHT);
        ui.screenblocks = view.screenblocks;
        ui.detail_level = view.detail;
        ui.show_messages = settings.show_messages;
        ui.mouse_sensitivity = settings.mouse_sensitivity;
        ui.sfx_volume = settings.sfx_volume;
        ui.music_volume = settings.music_volume;
        ui.snd_channels = settings.snd_channels.clamp(1, 8);
        ui.video_width = target.width;
        ui.video_height = target.height;
        ui.video_pillarbox = target.aspect == AspectPolicy::Pillarbox43;
        ui.video_fit = fit_index(settings.fit);
        ui.video_renderer_gpu = settings.renderer == RendererBackend::Gpu;
        ui.video_filter = settings.filter.index();
        ui.mouselook = settings.mouselook;
        ui.mouselook_invert = settings.mouselook_invert;
        ui.mouselook_sensitivity = settings.mouselook_sensitivity.clamp(0, 9);
        ui.set_key_bindings(key_bindings_to_ui(&settings.bindings));
        ui.wipe_enabled = settings.wipe;
        ui.set_game_mode(base_game_mode);
        ui.skill = settings.skill;
        ui.set_gamma(settings.usegamma.clamp(0, 4));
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
        let initial_pan = (ui.automap_view.pan_x, ui.automap_view.pan_y);
        let turbo = settings.turbo_scale.clamp(10, 400);
        let forward_move = [0x19 * turbo / 100, 0x32 * turbo / 100];
        let side_move = [0x18 * turbo / 100, 0x28 * turbo / 100];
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
            bindings: settings.bindings.clone(),
            forward_move,
            side_move,
            max_plmove: forward_move[1],
            dclick_time: 0,
            dclick_state: 0,
            dclicks: 0,
            dclick_time2: 0,
            dclick_state2: 0,
            dclicks2: 0,
            usegamma: settings.usegamma.clamp(0, 4),
            mouselook: settings.mouselook,
            mouselook_invert: settings.mouselook_invert,
            mouselook_sensitivity: settings.mouselook_sensitivity.clamp(0, 9),
            mouselook_pitch: 0,
            mouse_look_accum: 0,
            pending_error: None,
            net: net_runtime,
            net_send_pause: false,
            net_send_save: None,
            savedescription: None,
            pending_save: None,
            recorder: None,
            record_name: None,
            max_demo_bytes: settings.max_demo_bytes,
            save_env: settings.save_env.clone(),
            ui_fb: Framebuffer::new(LOGICAL_WIDTH, LOGICAL_HEIGHT),
            ui_base: Framebuffer::new(LOGICAL_WIDTH, LOGICAL_HEIGHT),
            automap_fb: Framebuffer::new(1, 1),
            last_view: (view.screenblocks, view.detail),
            next_title_demo: 1,
            interpolation_enabled: false,
            interpolation_alpha: 0,
            prev_pose: None,
            curr_pose: None,
            prev_sector_heights: Vec::new(),
            curr_sector_heights: Vec::new(),
            prev_automap_pan: initial_pan,
            curr_automap_pan: initial_pan,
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
        if let Some(name) = settings.record {
            session.start_recording(name)?;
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
                if self.mouselook_input_allowed() {
                    let look = doom_platform::scale_look_delta(
                        i32::from(dy),
                        self.mouselook_sensitivity,
                        self.mouselook_invert,
                    );
                    self.mouse_look_accum = self.mouse_look_accum.saturating_add(look);
                } else {
                    self.mouse_accum_y = self.mouse_accum_y.saturating_add(my);
                }
            }
            PlatformEvent::MouseButton { button, down } => {
                if let Some(slot) = self.mouse_buttons.get_mut(usize::from(button)) {
                    *slot = down;
                }
            }
            PlatformEvent::FocusLost | PlatformEvent::QuitRequested => {
                self.on_input_focus_lost();
            }
            PlatformEvent::ToggleFullscreen | PlatformEvent::ToggleMouseCapture => {}
        }
    }

    /// Drop held input and pending edges (focus loss/minimize/suspend).
    pub fn on_input_focus_lost(&mut self) {
        self.keys_down.fill(false);
        self.ui.clear_held_input();
        self.ui.chat_clear_modifiers();
        self.mouse_buttons.fill(false);
        self.mouse_accum_x = 0;
        self.mouse_accum_y = 0;
        self.mouse_look_accum = 0;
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

    /// True when M8 mouselook is configured and not automatically disabled
    /// by demo playback/recording or netplay (which need vanilla parity).
    pub fn mouselook_active(&self) -> bool {
        self.mouselook && self.demo.is_none() && self.recorder.is_none() && self.net.is_none()
    }

    /// Current keyboard/mouse binding table.
    pub fn bindings(&self) -> &InputBindings {
        &self.bindings
    }

    fn mouselook_input_allowed(&self) -> bool {
        self.mouselook_active()
            && self.ui.screen == GameScreen::Level
            && !self.ui.menu_is_open()
            && !self.state.paused
    }

    fn reset_mouselook(&mut self) {
        self.mouselook_pitch = 0;
        self.mouse_look_accum = 0;
        self.state.mouselook_active = false;
        self.state.mouselook_slope = 0;
        self.renderer.set_view_pitch(0);
    }

    fn sync_mouselook_state(&mut self) {
        if self.mouselook_active() {
            self.state.mouselook_active = true;
            self.state.mouselook_slope = doom_engine::maputl::pitch_to_slope(self.mouselook_pitch);
        } else {
            self.state.mouselook_active = false;
            self.state.mouselook_slope = 0;
        }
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
        let channels = self.ui.snd_channels.clamp(1, 8) as usize;
        if self.state.sound.num_channels != channels {
            self.state.sound.set_num_channels(channels);
        }
    }

    /// Replace the internal render target (Video settings menu). Keeps the
    /// simulation untouched and updates the framebuffer/renderer/wipe state.
    pub fn set_target(&mut self, target: RenderTarget) {
        let (width, height) = crate::cli::clamp_dimensions(target.width, target.height);
        let target = RenderTarget {
            width,
            height,
            aspect: target.aspect,
        };
        self.target = target;
        self.renderer.set_target(target);
        self.frame = Framebuffer::new(target.width, target.height);
        self.ui.video_width = target.width;
        self.ui.video_height = target.height;
        self.ui.video_pillarbox = target.aspect == AspectPolicy::Pillarbox43;
        self.ui
            .set_external_wipe(target.width != LOGICAL_WIDTH || target.height != LOGICAL_HEIGHT);
        self.ui.cancel_wipe();
        self.automap_fb = Framebuffer::new(1, 1);
        self.last_view = (
            self.ui.screenblocks.clamp(3, 11),
            self.ui.detail_level.clamp(0, 2),
        );
        self.reset_interpolation_poses();
    }

    fn save_slot_env(&self) -> doom_platform::EnvContext {
        self.save_env
            .clone()
            .unwrap_or_else(doom_platform::EnvContext::from_process)
    }

    /// C `G_DoSaveGame`: write the previously requested save and clear the
    /// pending description (runs at the next tic boundary in netgames, and at
    /// the end of the triggering tic in single-player).
    fn execute_pending_save(&mut self) {
        let Some((slot, description)) = self.pending_save.take() else {
            return;
        };
        self.savedescription = None;
        if let Err(err) = self.save_game_to_slot(slot as usize, &description) {
            eprintln!("DOOM: {err}");
            return;
        }
        let cp = self.state.console_player.min(MAXPLAYERS - 1);
        if self.state.player_in_game[cp] {
            self.state.players[cp].message = Some("game saved.".to_string());
        }
    }

    pub fn refresh_save_slots(&mut self) {
        let env = self.save_slot_env();
        let mut slots: [Option<String>; NUM_SAVE_SLOTS] = std::array::from_fn(|_| None);
        for (slot, entry) in slots.iter_mut().enumerate() {
            let path = doom_platform::resolve_load_save_path(slot as u32, &env);
            if let Ok(data) = std::fs::read(&path)
                && let Ok(meta) = load_save_meta(&data)
            {
                *entry = Some(meta.description);
            }
        }
        let quick_path = doom_platform::resolve_load_save_path(QUICK_SAVE_SLOT as u32, &env);
        let quick = std::fs::read(&quick_path)
            .ok()
            .and_then(|data| load_save_meta(&data).ok())
            .map(|meta| meta.description);
        self.ui.set_save_slots(slots);
        self.ui.set_quick_save_description(quick);
    }

    pub fn save_game_to_slot(&mut self, slot: usize, description: &str) -> Result<(), String> {
        if slot > QUICK_SAVE_SLOT {
            return Err(format!("invalid save slot {slot}"));
        }
        let data = self
            .state
            .save_to_bytes_with_description(description)
            .map_err(|e| format!("save failed: {e}"))?;
        let env = self.save_slot_env();
        // Match load resolution: if a legacy cwd save exists, update that
        // file instead of silently writing to a different native path.
        let path = doom_platform::resolve_save_write_path(slot as u32, &env);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!("failed to create save directory {}: {e}", parent.display())
            })?;
        }
        doom_platform::write_file_atomic(&path, &data)
            .map_err(|e| format!("failed to write save {}: {e}", path.display()))?;
        self.refresh_save_slots();
        Ok(())
    }

    pub fn load_game_from_slot(&mut self, slot: usize) -> Result<(), String> {
        if slot > QUICK_SAVE_SLOT {
            return Err(format!("invalid save slot {slot}"));
        }
        let env = self.save_slot_env();
        let path = doom_platform::resolve_load_save_path(slot as u32, &env);
        let data =
            std::fs::read(&path).map_err(|_| format!("Couldn't read file {}", path.display()))?;
        self.load_from_save_bytes(&data)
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

    fn view_player(&self) -> usize {
        let display = self.ui.display_player.min(3);
        if self.state.player_in_game[display] {
            display
        } else {
            self.state.console_player.min(3)
        }
    }

    fn capture_view_pose(&self) -> Option<ViewPose> {
        let player = &self.state.players[self.view_player()];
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
        let pan = (self.ui.automap_view.pan_x, self.ui.automap_view.pan_y);
        self.prev_automap_pan = pan;
        self.curr_automap_pan = pan;
    }

    pub fn start_recording(&mut self, name: String) -> Result<(), String> {
        let recorder = DemoRecorder::with_max_size(&self.state, self.max_demo_bytes)
            .map_err(|e| format!("could not start demo recording: {e}"))?;
        self.record_name = Some(name);
        self.recorder = Some(recorder);
        self.reset_mouselook();
        Ok(())
    }

    fn finish_recording(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        let Some(name) = self.record_name.take() else {
            return;
        };
        let filename = format!("{name}.lmp");
        let data = recorder.finish();
        self.pending_error = Some(match std::fs::write(&filename, &data) {
            Ok(()) => format!("Demo {filename} recorded"),
            Err(err) => format!("failed to write demo {filename}: {err}"),
        });
        self.quit_requested = true;
    }

    /// Advance the simulation/UI by `ticks` fixed 35 Hz tics.
    ///
    /// In a network game `ticks` adds to the lockstep budget and the network
    /// pump is driven even when `ticks == 0` so input packets and retransmits
    /// can flow between simulation tics.
    pub fn tick_tics(&mut self, ticks: u32) {
        if self.net.is_some() {
            if let Some(net) = self.net.as_mut() {
                net.budget = net.budget.saturating_add(ticks);
            }
            self.net_pump();
            return;
        }
        for _ in 0..ticks {
            if self.quit_requested {
                break;
            }
            let pan_before = (self.ui.automap_view.pan_x, self.ui.automap_view.pan_y);
            self.tick_once();
            let pan_after = (self.ui.automap_view.pan_x, self.ui.automap_view.pan_y);
            self.prev_automap_pan = pan_before;
            self.curr_automap_pan = pan_after;
        }
    }

    pub fn is_netgame(&self) -> bool {
        self.net.is_some()
    }

    pub fn disconnect_network(&mut self) {
        if let Some(net) = self.net.as_mut() {
            net.disconnect();
        }
    }

    fn fail_net(&mut self, err: String) {
        if self.pending_error.is_none() {
            self.pending_error = Some(err);
        }
        self.quit_requested = true;
        self.disconnect_network();
    }

    fn net_send_packets(&mut self, packets: Vec<(usize, NetPacket)>) {
        let result = if let Some(net) = self.net.as_mut() {
            net.send_packets(&packets)
        } else {
            Ok(())
        };
        if let Err(err) = result {
            self.fail_net(err);
        }
    }

    fn net_poll_packets(&mut self) {
        let (events, err) = {
            let Some(net) = self.net.as_mut() else {
                return;
            };
            match net.transport.recv_all() {
                Ok(raw) => {
                    let mut events = Vec::new();
                    let mut err = None;
                    for (node, bytes) in raw {
                        let Ok(packet) = NetPacket::decode(&bytes) else {
                            continue;
                        };
                        match net.game.receive_packet(node, &packet) {
                            Ok(ev) => events.extend(ev),
                            Err(e) => {
                                err = Some(e);
                                break;
                            }
                        }
                    }
                    (events, err)
                }
                Err(e) => (Vec::new(), Some(e)),
            }
        };
        if let Some(err) = err {
            self.fail_net(err);
            return;
        }
        for event in events {
            match event {
                NetEvent::PlayerExit { player, .. } => {
                    if player < MAXPLAYERS && self.state.player_in_game[player] {
                        self.state.player_in_game[player] = false;
                        if let Some(net) = self.net.as_mut() {
                            net.players_in_game[player] = false;
                        }
                        let cp = self.state.console_player.min(MAXPLAYERS - 1);
                        self.state.players[cp].message =
                            Some(format!("Player {} left the game", player + 1));
                    }
                }
            }
        }
    }

    fn net_generate_local_command_if_needed(&mut self) {
        if self.quit_requested || self.net.is_none() {
            return;
        }
        let (need, ticdup) = {
            let net = self.net.as_ref().unwrap();
            (
                net.game.maketic <= self.state.gametic / net.game.ticdup,
                net.game.ticdup,
            )
        };
        if !need {
            return;
        }
        let mut cmd = self.build_ticcmd_scaled(ticdup);
        if self.net_send_pause {
            self.net_send_pause = false;
            cmd.buttons = BT_SPECIAL | BTS_PAUSE;
        }
        if let Some(slot) = self.net_send_save.take() {
            // G_BuildTiccmd: sendsave overrides pause and carries the 3-bit
            // save slot in the special-button payload.
            cmd.buttons = BT_SPECIAL | BTS_SAVEGAME | (((slot as u8) & 7) << BTS_SAVESHIFT);
        }
        let result = if let Some(net) = self.net.as_mut() {
            net.game.stamp_local_consistency(&mut cmd);
            net.game.add_local_cmd(cmd)
        } else {
            Ok(Vec::new())
        };
        match result {
            Ok(packets) => self.net_send_packets(packets),
            Err(err) => self.fail_net(err),
        }
    }

    fn net_flush_retransmits_if_needed(&mut self) {
        if self.quit_requested || self.net.is_none() {
            return;
        }
        let should = {
            let net = self.net.as_mut().unwrap();
            net.game.take_resend_pending() || net.game.any_remoteresend()
        };
        if !should {
            return;
        }
        let result = self.net.as_mut().unwrap().game.build_packets();
        match result {
            Ok(packets) => self.net_send_packets(packets),
            Err(err) => self.fail_net(err),
        }
    }

    fn net_execute_tick(&mut self) {
        let gametic = self.state.gametic;
        if self.net.is_none() {
            return;
        }
        self.execute_pending_save();
        if self.state.level.is_some()
            && let Err(err) = self.state.reborn_net_players()
        {
            self.fail_net(err.to_string());
            return;
        }
        let active = self.state.player_in_game;
        let mut commands = [TicCmd::default(); MAXPLAYERS];
        let mut err = None;
        for i in 0..MAXPLAYERS {
            if !active[i] {
                continue;
            }
            let cmd = self.net.as_ref().unwrap().game.cmd_for_player(i, gametic);
            let next_value = if let Some(mo_id) = self.state.players[i].mo {
                self.state
                    .mobjs
                    .get(mo_id.index())
                    .map_or(0, |mo| mo.x as i16)
            } else {
                self.state.rng.rnd_index() as i16
            };
            if let Some(net) = self.net.as_mut()
                && let Err(e) = net.game.consistency_step(i, gametic, &cmd, next_value)
            {
                err = Some(e);
                break;
            }
            commands[i] = cmd;
            self.state.players[i].cmd = cmd;
        }
        if let Some(err) = err {
            self.fail_net(err);
            return;
        }
        // G_Ticker special-button scan: active players in index order. A
        // second pause button in the same tic toggles again like C (`paused
        // ^= 1` per player); the last save button supplies the slot.
        for i in 0..MAXPLAYERS {
            if !active[i] {
                continue;
            }
            let buttons = commands[i].buttons;
            if buttons & BT_SPECIAL == 0 {
                continue;
            }
            match buttons & BTS_SPECIALMASK {
                BTS_PAUSE => {
                    self.state.paused = !self.state.paused;
                    if self.state.paused {
                        self.state.sound.pause_music();
                    } else {
                        self.state.sound.resume_music();
                    }
                }
                BTS_SAVEGAME => {
                    if self
                        .savedescription
                        .as_deref()
                        .is_none_or(|desc| desc.is_empty())
                    {
                        self.savedescription = Some("NET GAME".to_string());
                    }
                    let slot = u32::from((buttons & BTS_SAVEMASK) >> BTS_SAVESHIFT);
                    let description = self
                        .savedescription
                        .clone()
                        .unwrap_or_else(|| "NET GAME".to_string());
                    self.pending_save = Some((slot, description));
                }
                _ => {}
            }
        }
        let pan_before = (self.ui.automap_view.pan_x, self.ui.automap_view.pan_y);
        if self.ui.screen == GameScreen::Level && self.state.level.is_some() {
            if self.state.paused {
                self.tick_global_shell(true);
                self.ui.tick(&mut self.state);
                self.apply_pending_actions();
            } else {
                let before_pose = self.capture_view_pose();
                let before_sector_heights = self.capture_sector_heights();
                self.state.tick();
                self.prev_pose = before_pose;
                self.curr_pose = self.capture_view_pose();
                self.prev_sector_heights = before_sector_heights;
                self.curr_sector_heights = self.capture_sector_heights();
                self.ui.tick(&mut self.state);
                self.apply_pending_actions();
            }
        } else {
            self.tick_global_shell(false);
            self.ui.tick(&mut self.state);
            self.apply_pending_actions();
        }
        let pan_after = (self.ui.automap_view.pan_x, self.ui.automap_view.pan_y);
        self.prev_automap_pan = pan_before;
        self.curr_automap_pan = pan_after;
        self.sync_sound_volumes();
        for sfx in self.ui.take_sounds() {
            self.state.start_sound(None, sfx);
        }
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
    }

    fn net_pump(&mut self) {
        if self.quit_requested || self.net.is_none() {
            return;
        }
        self.sync_sound_volumes();
        self.process_pending_keys();
        self.apply_pending_actions();
        loop {
            if self.quit_requested || self.net.is_none() {
                break;
            }
            self.net_poll_packets();
            if self.quit_requested {
                break;
            }
            self.net_generate_local_command_if_needed();
            self.net_flush_retransmits_if_needed();
            if self.quit_requested {
                break;
            }
            let budget = self.net.as_ref().map_or(0, |net| net.budget);
            if budget == 0 {
                break;
            }
            let available = self
                .net
                .as_ref()
                .map_or(0, |net| net.game.available_tics(self.state.gametic));
            if available <= 0 {
                break;
            }
            self.net_execute_tick();
            if self.quit_requested {
                break;
            }
            if let Some(net) = self.net.as_mut() {
                net.budget = net.budget.saturating_sub(1);
            }
        }
        if !self.quit_requested && self.net.is_some() {
            // Keep one network command queued ahead so the next 35 Hz tic can
            // run without waiting a full display frame for the peer packet.
            self.net_generate_local_command_if_needed();
            self.net_flush_retransmits_if_needed();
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
                    let mut cmd = self.build_ticcmd();
                    if self.recorder.is_some() {
                        if self.keys_down[usize::from(b'q')]
                            && let Some(rec) = self.recorder.as_mut()
                        {
                            rec.request_stop();
                        }
                        let status = self
                            .recorder
                            .as_mut()
                            .map(|rec| rec.record_cmd(&mut cmd).1)
                            .unwrap_or(RecordStatus::Recorded);
                        if status == RecordStatus::Stopped {
                            self.finish_recording();
                            return;
                        }
                    }
                    self.update_turbo_message(&cmd);
                    self.sync_mouselook_state();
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
                // Menus/pause freeze P_Ticker in single-player, but the
                // global tic/status-bar shell still runs.
                self.tick_global_shell(true);
                self.mouse_accum_x = 0;
                self.mouse_accum_y = 0;
                self.mouse_look_accum = 0;
                self.turnheld = 0;
                self.ui.tick(&mut self.state);
                self.apply_pending_actions();
            }
        } else {
            // Title, intermission, and finale screens advance on tic rate.
            self.tick_global_shell(false);
            self.mouse_accum_x = 0;
            self.mouse_accum_y = 0;
            self.mouse_look_accum = 0;
            self.ui.tick(&mut self.state);
            self.apply_pending_actions();
        }
        self.sync_sound_volumes();
        for sfx in self.ui.take_sounds() {
            self.state.start_sound(None, sfx);
        }
        if self.net.is_none() {
            self.execute_pending_save();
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
        let before_pose = self.capture_view_pose();
        let before_sector_heights = self.capture_sector_heights();
        self.state.mouselook_active = false;
        self.state.mouselook_slope = 0;
        self.state.players[0].cmd = cmd;
        self.state.tick();
        let reloaded = self.after_level_tick();
        if !reloaded && !self.state.level_completed {
            self.prev_pose = before_pose;
            self.curr_pose = self.capture_view_pose();
            self.prev_sector_heights = before_sector_heights;
            self.curr_sector_heights = self.capture_sector_heights();
        }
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
        if let Err(err) = self.state.reload_level(&self.wads, &map_name) {
            self.pending_error = Some(format!("failed to reload {map_name}: {err}"));
            self.quit_requested = true;
            return;
        }
        self.state.paused = false;
        self.ui.set_gamestate(GameScreen::Level);
        self.clear_gameplay_input();
        self.reset_interpolation_poses();
    }

    fn clear_gameplay_input(&mut self) {
        self.keys_down.fill(false);
        self.ui.clear_held_input();
        self.ui.chat_clear_modifiers();
        self.mouse_buttons.fill(false);
        self.mouse_accum_x = 0;
        self.mouse_accum_y = 0;
        self.turnheld = 0;
        self.reset_mouselook();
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
                if matches!(
                    key,
                    UiKey::Escape
                        | UiKey::Enter
                        | UiKey::F1
                        | UiKey::F2
                        | UiKey::F3
                        | UiKey::F4
                        | UiKey::F5
                        | UiKey::F6
                        | UiKey::F7
                        | UiKey::F8
                        | UiKey::F9
                        | UiKey::F10
                        | UiKey::F11
                        | UiKey::F12
                        | UiKey::Tab
                        | UiKey::Minus
                        | UiKey::Equals
                ) {
                    return true;
                }
                if self.ui.automap_active {
                    return match key {
                        UiKey::Left | UiKey::Right | UiKey::Up | UiKey::Down => {
                            !self.ui.automap_view.follow_player
                        }
                        UiKey::Char(c) => {
                            matches!(c.to_ascii_lowercase(), b'g' | b'f' | b'0' | b'm' | b'c')
                        }
                        _ => false,
                    };
                }
                false
            }
        }
    }

    fn process_pending_keys(&mut self) {
        let pending = std::mem::take(&mut self.pending_keys);
        for (code, down) in pending {
            if !down {
                self.keys_down[usize::from(code)] = false;
                self.ui.chat_key_up(code);
                self.ui.handle_key_release(UiKey::from_doom_key(code));
                continue;
            }
            if code == KEY_PAUSE {
                if self.ui.screen == GameScreen::Level
                    && self.demo.is_none()
                    && self.state.level.is_some()
                {
                    if self.net.is_some() {
                        // Netgames send BTS_PAUSE through the command stream so
                        // every peer toggles pause on the same tic.
                        self.net_send_pause = true;
                    } else {
                        self.state.paused = !self.state.paused;
                        if self.state.paused {
                            self.state.sound.pause_music();
                        } else {
                            self.state.sound.resume_music();
                        }
                    }
                }
                continue;
            }
            let key = UiKey::from_doom_key(code);
            if self.ui.screen == GameScreen::Level && !self.ui.menu_is_open() {
                let shift = self.keys_down[usize::from(KEY_RSHIFT)];
                let alt = self.keys_down[usize::from(KEY_RALT)];
                let was_chat_open = self.ui.chat_open();
                if self.ui.chat_key_down(&mut self.state, code, shift, alt) {
                    // Chat consumed the key: do not set gameplay bindings or
                    // let `-`/`=`/T/g/i/b/r act on the game/menu.
                    continue;
                }
                if was_chat_open && !self.ui.chat_open() && code == doom_platform::input::KEY_ESCAPE
                {
                    continue;
                }
                // Escape closing chat is handled above; other non-eaten keys
                // continue to menus/gameplay (function keys, etc.).
            }
            let mut consumed = self.ui_would_consume_key(code);
            if self.net.is_some()
                && self.state.level.is_some()
                && matches!(
                    self.ui.screen,
                    GameScreen::Intermission | GameScreen::Finale
                )
                && (code == self.bindings.key_fire || code == self.bindings.key_use)
            {
                // Netgame intermission/finale skip comes from broadcast
                // command buttons, not a local-only UI flag.
                consumed = false;
            }
            if matches!(self.ui.menu, MenuState::Load | MenuState::Save)
                || matches!(key, UiKey::F2 | UiKey::F3 | UiKey::F6 | UiKey::F9)
            {
                self.refresh_save_slots();
            }
            let before_menu = self.ui.menu;
            let action = self.ui.handle_key(key);
            if self.ui.menu != before_menu
                && matches!(self.ui.menu, MenuState::Load | MenuState::Save)
            {
                self.refresh_save_slots();
            }
            let net_ui_button = self.net.is_some()
                && self.state.level.is_some()
                && matches!(
                    self.ui.screen,
                    GameScreen::Intermission | GameScreen::Finale
                );
            if !consumed
                && (self.ui.screen == GameScreen::Level || net_ui_button)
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
                // C G_DoNewGame clears CLI -fast/-respawn/-nomonsters flags
                // when starting from the menu.
                self.runtime_flags = SessionFlags {
                    nomonsters: false,
                    fast: false,
                    respawn: false,
                };
                if let Err(err) = self.start_new_game(skill, episode, map, false) {
                    self.pending_error = Some(err);
                    self.quit_requested = true;
                }
            }
            UiAction::StartDemo(which) => {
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
                    if self.wads.check_num_for_name(&name).is_some() {
                        match self.start_demo(&name, false) {
                            Ok(()) => {
                                started = true;
                                break;
                            }
                            Err(err) => {
                                eprintln!("DOOM: demo {name} failed to start: {err}");
                            }
                        }
                    }
                }
                if !started {
                    if which.is_none() {
                        self.title_demo_failed = true;
                    }
                    self.restore_title_after_demo();
                    let next = self.ui.on_demo_finished(&mut self.state);
                    if next != UiAction::None {
                        self.apply_ui_action(next);
                    }
                }
            }
            UiAction::SaveGame { slot, description } => {
                if slot > QUICK_SAVE_SLOT {
                    eprintln!("DOOM: invalid save slot {slot}");
                } else if self.net.is_some() {
                    // C G_SaveGame: queue sendsave; the next local ticcmd
                    // broadcasts BTS_SAVEGAME so every peer saves locally.
                    self.net_send_save = Some(slot as u32);
                    self.savedescription = Some(description);
                } else {
                    self.pending_save = Some((slot as u32, description));
                }
            }
            UiAction::LoadGame { slot } => {
                if let Err(err) = self.load_game_from_slot(slot) {
                    self.pending_error = Some(err);
                    self.quit_requested = true;
                }
            }
            UiAction::EndGame | UiAction::StartTitle => {
                self.restore_title_after_demo();
                self.ui.set_usergame(false);
            }
            UiAction::WorldDone {
                skill,
                episode,
                map,
            } => {
                if let Err(err) = self.start_new_game(skill, episode, map, true) {
                    self.pending_error = Some(err);
                    self.quit_requested = true;
                }
            }
            UiAction::SetGamma(gamma) => {
                self.usegamma = gamma.clamp(0, 4);
            }
            UiAction::SetResolution { width, height } => {
                let aspect = self.target.aspect;
                self.set_target(RenderTarget::new(width, height, aspect));
            }
            UiAction::SetAspect(aspect) => {
                self.set_target(RenderTarget::new(
                    self.target.width,
                    self.target.height,
                    aspect,
                ));
            }
            UiAction::SetFit(index) => {
                self.ui.video_fit = index.clamp(0, 2);
            }
            UiAction::SetFullscreen(enabled) => {
                self.ui.video_fullscreen = enabled;
            }
            UiAction::SetMaxFps(fps) => {
                self.ui.video_max_fps = fps.min(1000);
            }
            UiAction::SetInterpolation(enabled) => {
                self.ui.video_interpolate = enabled;
                self.set_interpolation(enabled);
            }
            UiAction::SetSoundChannels(channels) => {
                self.ui.snd_channels = channels.clamp(1, 8);
                self.state
                    .sound
                    .set_num_channels(self.ui.snd_channels as usize);
            }
            UiAction::SetMouseCapture(enabled) => {
                self.ui.video_mouse_capture = enabled;
            }
            UiAction::SetRenderer(gpu) => {
                self.ui.video_renderer_gpu = gpu;
            }
            UiAction::SetFilter(index) => {
                self.ui.video_filter = index.clamp(0, 5);
            }
            UiAction::SetMouselook(enabled) => {
                self.ui.mouselook = enabled;
                self.mouselook = enabled;
                if !enabled {
                    self.reset_mouselook();
                }
            }
            UiAction::SetMouselookInvert(invert) => {
                self.ui.mouselook_invert = invert;
                self.mouselook_invert = invert;
            }
            UiAction::SetMouselookSensitivity(sensitivity) => {
                let sensitivity = sensitivity.clamp(0, 9);
                self.ui.mouselook_sensitivity = sensitivity;
                self.mouselook_sensitivity = sensitivity;
            }
            UiAction::SetKeyBindings(keys) => {
                self.ui.set_key_bindings(keys);
                apply_ui_key_bindings(&mut self.bindings, keys);
            }
            UiAction::SetDisplayPlayer(_) | UiAction::AutomapCheat(_) => {}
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
        let net_mode = self.net.is_some();
        if net_mode {
            let info = self.net.as_ref().unwrap().info;
            let console = self.net.as_ref().unwrap().game.consoleplayer;
            let players = self.net.as_ref().unwrap().players_in_game;
            self.state.game_mode = self.base_game_mode;
            self.state.skill = info.skill;
            self.state.console_player = console;
            self.state.player_in_game = players;
            self.state.deathmatch = i32::from(info.deathmatch);
            self.state.netgame = true;
            self.state.nomonsters = info.nomonsters;
            self.state.fast_parm = info.fast;
            self.state.respawn_parm = info.respawn;
            self.state.respawn_monsters = info.respawn || info.skill == Skill::Nightmare;
            self.state.level_timer_ticks = if info.timer_minutes > 0 {
                Some(i32::from(info.timer_minutes) * 60 * 35)
            } else {
                None
            };
        } else {
            self.state.game_mode = self.base_game_mode;
            self.state.skill = skill;
            self.state.console_player = 0;
            self.state.player_in_game = [false; MAXPLAYERS];
            self.state.player_in_game[0] = true;
            self.state.deathmatch = 0;
            self.state.netgame = false;
            self.state.nomonsters = self.runtime_flags.nomonsters;
            self.state.fast_parm = self.runtime_flags.fast;
            self.state.respawn_parm = self.runtime_flags.respawn;
            self.state.respawn_monsters = self.runtime_flags.respawn || skill == Skill::Nightmare;
            self.state.level_timer_ticks = None;
        }
        self.state.level_completed = false;
        self.state.secret_exit = false;
        if next_level {
            if net_mode {
                for i in 0..MAXPLAYERS {
                    if self.state.player_in_game[i] {
                        self.state.finish_level_player(i);
                    }
                }
            } else {
                self.state.finish_level_player(0);
            }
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
        self.ui.set_usergame(true);
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
        self.sync_view_size();
        self.reset_interpolation_poses();
        Ok(())
    }

    /// Load an in-memory RDOOMSV1/V2 save into this session.
    pub fn load_from_save_bytes(&mut self, data: &[u8]) -> Result<(), String> {
        let resources = Resources::load(&self.wads)
            .map_err(|e| format!("failed to load resources for save: {e}"))?;
        let console_player = self.state.console_player.min(MAXPLAYERS - 1);
        let gametic = self.state.gametic;
        let state = GameState::load_save_with_mode(
            &self.wads,
            resources,
            data,
            self.base_game_mode,
            console_player,
            gametic,
        )
        .map_err(|e| format!("{e}"))?;
        self.state = state;
        self.demo = None;
        self.recorder = None;
        self.record_name = None;
        self.quit_requested = false;
        self.pending_error = None;
        self.pending_save = None;
        self.net_send_save = None;
        self.savedescription = None;
        self.clear_gameplay_input();
        self.state.paused = false;
        self.ui.set_game_mode(self.state.game_mode);
        self.ui.skill = self.state.skill;
        let (episode, map) = self
            .state
            .level
            .as_ref()
            .and_then(|l| parse_level_episode_map(&l.name))
            .map(|(e, m)| (e as i32, m as i32))
            .unwrap_or((1, 1));
        self.ui.set_episode_map(episode, map);
        self.ui.display_player = self.state.console_player.min(3);
        self.ui.set_gamestate(GameScreen::Level);
        self.ui.auto_flow = true;
        self.ui.set_usergame(true);
        self.ui.sync_from_state(&self.state);
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
        self.sync_sound_volumes();
        self.sync_view_size();
        self.reset_interpolation_poses();
        Ok(())
    }

    /// Start playback of a WAD lump demo (e.g. `DEMO1`) or `.lmp` file.
    pub fn start_demo(&mut self, demo_name: &str, single: bool) -> Result<(), String> {
        let demo = demo_lump_or_file(&self.wads, demo_name)?;
        let header = DemoHeader::parse(&demo)?;
        let active = header
            .playeringame
            .iter()
            .filter(|&&in_game| in_game)
            .count();
        if active > 1 || header.playeringame.iter().skip(1).any(|&g| g) {
            return Err("netdemo/multiplayer demos are not supported until M6".into());
        }
        let mode = self.base_game_mode;
        let mut episode = header.episode;
        let mut map = header.map;
        if episode < 1 {
            episode = 1;
        }
        if map < 1 {
            map = 1;
        }
        match mode {
            GameMode::Retail => episode = episode.min(4),
            GameMode::Shareware => episode = episode.min(1),
            _ if !mode.is_commercial() => episode = episode.min(3),
            _ => {}
        }
        if !mode.is_commercial() && map > 9 {
            map = 9;
        }
        let map_name = if mode.is_commercial() {
            format!("MAP{map:02}")
        } else {
            format!("E{episode}M{map}")
        };
        if self.wads.check_num_for_name(&map_name).is_none() {
            return Err(format!("demo map {map_name} not found"));
        }
        self.state.game_mode = mode;
        self.state.skill = header.skill;
        self.state.console_player = header.consoleplayer;
        self.state.player_in_game = header.playeringame;
        self.state.deathmatch = i32::from(header.deathmatch);
        self.state.netgame = false;
        self.state.respawn_parm = header.respawn;
        self.state.fast_parm = header.fast;
        self.state.nomonsters = header.nomonsters;
        self.state.respawn_monsters = header.respawn || header.skill == Skill::Nightmare;
        self.state.level_completed = false;
        self.state.secret_exit = false;
        self.state
            .load_level(&self.wads, &map_name)
            .map_err(|e| format!("failed to load demo {map_name}: {e}"))?;
        self.state.paused = false;
        self.clear_gameplay_input();
        self.ui.set_game_mode(mode);
        self.ui.skill = header.skill;
        self.ui.set_episode_map(episode as i32, map as i32);
        self.ui.set_gamestate(GameScreen::Level);
        self.ui.auto_flow = false;
        self.ui.set_usergame(false);
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());
        self.demo = Some(DemoPlayback {
            data: demo,
            offset: doom_engine::demo::DEMO_HEADER_SIZE,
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
        let action = self.ui.on_demo_finished(&mut self.state);
        self.apply_ui_action(action);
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
        self.ui.set_usergame(false);
    }

    fn build_ticcmd(&mut self) -> TicCmd {
        self.build_ticcmd_scaled(1)
    }

    fn build_ticcmd_scaled(&mut self, ticdup: i32) -> TicCmd {
        let ticdup = ticdup.max(1);
        let key = |code: u8| self.keys_down[usize::from(code)];
        let mouse = |button: i32| -> bool {
            (0..self.mouse_buttons.len() as i32).contains(&button)
                && self.mouse_buttons[button as usize]
        };
        let b = self.bindings.clone();
        let strafe = key(b.key_strafe) || (b.use_mouse && mouse(b.mouseb_strafe));
        let speed = key(b.key_speed);
        let moving_turn = key(b.key_right) || key(b.key_left);
        if moving_turn {
            self.turnheld = self.turnheld.saturating_add(ticdup);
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
            if key(b.key_right) {
                side += self.side_move[move_speed];
            }
            if key(b.key_left) {
                side -= self.side_move[move_speed];
            }
        } else {
            if key(b.key_right) {
                angle_turn -= ANGLE_TURN[tspeed];
            }
            if key(b.key_left) {
                angle_turn += ANGLE_TURN[tspeed];
            }
        }
        if key(b.key_up) {
            forward += self.forward_move[move_speed];
        }
        if key(b.key_down) {
            forward -= self.forward_move[move_speed];
        }
        if key(b.key_straferight) {
            side += self.side_move[move_speed];
        }
        if key(b.key_strafeleft) {
            side -= self.side_move[move_speed];
        }
        if key(b.key_fire) || (b.use_mouse && mouse(b.mouseb_fire)) {
            buttons |= BT_ATTACK;
        }
        if key(b.key_use) {
            buttons |= BT_USE;
            self.dclicks = 0;
        }
        for i in 0..8usize {
            if key(b'1' + i as u8) {
                buttons |= BT_CHANGE;
                buttons |= (i as u8) << BT_WEAPONSHIFT;
                break;
            }
        }
        if b.use_mouse && mouse(b.mouseb_forward) {
            forward += self.forward_move[move_speed];
        }
        // Forward mouse double-click -> use (G_BuildTiccmd).
        let mforward = b.use_mouse && mouse(b.mouseb_forward);
        if mforward != (self.dclick_state != 0) && self.dclick_time > 1 {
            self.dclick_state = i32::from(mforward);
            if mforward {
                self.dclicks += 1;
            }
            if self.dclicks == 2 {
                buttons |= BT_USE;
                self.dclicks = 0;
            } else {
                self.dclick_time = 0;
            }
        } else {
            self.dclick_time += ticdup;
            if self.dclick_time > 20 {
                self.dclicks = 0;
                self.dclick_state = 0;
            }
        }
        // Strafe mouse double-click -> use.
        let bstrafe = b.use_mouse && mouse(b.mouseb_strafe);
        if bstrafe != (self.dclick_state2 != 0) && self.dclick_time2 > 1 {
            self.dclick_state2 = i32::from(bstrafe);
            if bstrafe {
                self.dclicks2 += 1;
            }
            if self.dclicks2 == 2 {
                buttons |= BT_USE;
                self.dclicks2 = 0;
            } else {
                self.dclick_time2 = 0;
            }
        } else {
            self.dclick_time2 += ticdup;
            if self.dclick_time2 > 20 {
                self.dclicks2 = 0;
                self.dclick_state2 = 0;
            }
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
        if self.mouselook_active() {
            let delta = std::mem::take(&mut self.mouse_look_accum);
            self.mouselook_pitch = self.mouselook_pitch.saturating_add(delta).clamp(
                -doom_engine::maputl::MAX_LOOK_PITCH,
                doom_engine::maputl::MAX_LOOK_PITCH,
            );
        } else {
            self.mouse_look_accum = 0;
            self.mouselook_pitch = 0;
        }

        forward = forward.clamp(-self.max_plmove, self.max_plmove);
        side = side.clamp(-self.max_plmove, self.max_plmove);
        let chat_char = self.ui.chat_dequeue_char();
        TicCmd {
            forward_move: forward as i8,
            side_move: side as i8,
            angle_turn: angle_turn as i16,
            consistancy: 0,
            chat_char,
            buttons,
        }
    }

    fn tick_global_shell(&mut self, level_st_tick: bool) {
        if level_st_tick && self.state.leveltime > 0 {
            let _ = self.state.rng.m_random();
        }
        self.state.gametic = self.state.gametic.wrapping_add(1);
        self.state.sound.gametic = self.state.gametic;
    }

    fn update_turbo_message(&mut self, cmd: &TicCmd) {
        if cmd.forward_move > 0x32 && (self.state.gametic & 31) == 0 {
            let pi = ((self.state.gametic >> 5) & 3) as usize;
            if pi < 4 && self.state.player_in_game[pi] {
                const NAMES: [&str; 4] = ["Green: ", "Indigo: ", "Brown: ", "Red: "];
                let cp = self.state.console_player.min(3);
                self.state.players[cp].message = Some(format!("{} is turbo!", NAMES[pi]));
            }
        }
    }

    /// Render the current screen into `self.frame`, compositing UI at the
    /// chosen internal resolution/aspect.
    pub fn render_frame(&mut self) {
        self.sync_view_size();
        self.renderer.screen.clear(0);
        let high_res = self.target.width != LOGICAL_WIDTH || self.target.height != LOGICAL_HEIGHT;
        let start_external_wipe = high_res && self.ui.will_start_wipe();
        let prev_frame_pixels = if start_external_wipe {
            Some(self.frame.pixels.clone())
        } else {
            None
        };

        let interpolating = self.interpolation_enabled
            && !self.ui.menu_is_open()
            && !self.state.paused
            && self.interpolation_alpha > 0;
        let interpolated_pose = if interpolating {
            match (self.prev_pose, self.curr_pose) {
                (Some(prev), Some(curr)) => {
                    Some(interpolate_view_pose(prev, curr, self.interpolation_alpha))
                }
                _ => None,
            }
        } else {
            None
        };

        let render_world = self.ui.screen == GameScreen::Level
            && self.state.level.is_some()
            && !self.ui.automap_active;
        if render_world {
            let interpolated_sector_heights = interpolated_pose.map(|_| {
                interpolate_sector_heights(
                    &self.prev_sector_heights,
                    &self.curr_sector_heights,
                    self.interpolation_alpha,
                )
            });
            let view_player = self.view_player();
            let pitch = if self.mouselook_active()
                && view_player == self.state.console_player.min(MAXPLAYERS - 1)
            {
                self.mouselook_pitch
            } else {
                0
            };
            self.renderer.set_view_pitch(pitch);
            self.renderer.render_player_view_with_pose_and_heights(
                &self.state,
                view_player,
                interpolated_pose,
                interpolated_sector_heights.as_deref(),
            );
            if self.renderer.screenblocks != 11 {
                self.fill_view_border();
            }
        }
        let render_automap = self.ui.screen == GameScreen::Level
            && self.state.level.is_some()
            && self.ui.automap_active;
        if render_automap {
            self.render_automap_layer(interpolated_pose, interpolating);
        }
        self.ui
            .set_automap_mapped(self.renderer.mapped_lines.clone());

        if !high_res {
            // Exact classic path: draw UI straight onto the 320x200 buffer.
            if self.ui.will_start_wipe() {
                self.ui.prepare_wipe_rng(&mut self.state.rng);
            }
            let _ = self.ui.draw_app(
                &mut self.renderer.screen,
                &self.state,
                &self.state.resources,
                !render_automap,
            );
            self.frame
                .pixels
                .copy_from_slice(&self.renderer.screen.pixels);
            return;
        }

        // High-resolution/widescreen path: render logical UI at 320x200, then
        // composite it over the true high-resolution world/automap.
        downscale_world_to_logical(&self.renderer.screen, &self.renderer, &mut self.ui_fb);
        self.ui_base.pixels.copy_from_slice(&self.ui_fb.pixels);
        let wipe_started = self.ui.draw_app(
            &mut self.ui_fb,
            &self.state,
            &self.state.resources,
            !render_automap,
        );
        let full_ui = self.ui.screen != GameScreen::Level;
        if full_ui {
            self.frame.clear(0);
            scale_logical_to_rect(&self.ui_fb, &mut self.frame, &self.renderer);
        } else {
            self.frame
                .pixels
                .copy_from_slice(&self.renderer.screen.pixels);
            overlay_changed_logical(&self.ui_base, &self.ui_fb, &mut self.frame, &self.renderer);
        }
        // Widescreen HUD: continue the classic border flat beside the
        // centered 4:3 status bar instead of leaving bare black flanks.
        self.fill_status_bar_flanks();

        if wipe_started && high_res {
            let prev = prev_frame_pixels.as_deref().unwrap_or(&self.frame.pixels);
            self.ui.start_external_wipe_with_rng(
                self.target.width,
                self.target.height,
                prev,
                &self.frame.pixels,
                &mut self.state.rng,
            );
            self.ui.wipe.blit_to(&mut self.frame);
        } else if high_res && self.ui.wipe_active() {
            self.ui.wipe.blit_to(&mut self.frame);
        }
    }

    /// Render the automap directly at target resolution (or the viewable
    /// content rect for pillarbox/letterbox modes), using an interpolated
    /// follow pose and smoothly interpolated pan offset.
    fn render_automap_layer(&mut self, pose: Option<ViewPose>, interpolating: bool) {
        let mut view = self.ui.automap_view.clone();
        if interpolating && !view.follow_player {
            view.pan_x = lerp_fixed(
                self.prev_automap_pan.0,
                self.curr_automap_pan.0,
                self.interpolation_alpha,
            );
            view.pan_y = lerp_fixed(
                self.prev_automap_pan.1,
                self.curr_automap_pan.1,
                self.interpolation_alpha,
            );
        }
        let mapped = self.renderer.mapped_lines.clone();
        let (ax, ay, aw, ah) = match self.renderer.aspect_policy {
            AspectPolicy::Widescreen => (
                self.renderer.content_x.max(0),
                self.renderer.content_y.max(0),
                (self.renderer.content_width + self.renderer.extra_width).max(1),
                self.renderer.content_height.max(1),
            ),
            AspectPolicy::Pillarbox43 => (
                self.renderer.content_x.max(0),
                self.renderer.content_y.max(0),
                self.renderer.content_width.max(1),
                self.renderer.content_height.max(1),
            ),
        };
        let target_w = self.renderer.screen.width;
        let target_h = self.renderer.screen.height;
        let ax = ax as usize;
        let ay = ay as usize;
        let aw = (aw as usize).min(target_w.saturating_sub(ax)).max(1);
        let ah = (ah as usize).min(target_h.saturating_sub(ay)).max(1);
        if ax == 0 && ay == 0 && aw == target_w && ah == target_h {
            draw_automap_view_with_pose(
                &mut self.renderer.screen,
                &self.state,
                &mapped,
                &view,
                pose,
            );
            return;
        }
        if self.automap_fb.width != aw || self.automap_fb.height != ah {
            self.automap_fb = Framebuffer::new(aw, ah);
        }
        draw_automap_view_with_pose(&mut self.automap_fb, &self.state, &mapped, &view, pose);
        self.renderer.screen.clear(0);
        for row in 0..ah {
            let src = row * aw;
            let dst = (ay + row) * target_w + ax;
            self.renderer.screen.pixels[dst..dst + aw]
                .copy_from_slice(&self.automap_fb.pixels[src..src + aw]);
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

    /// Fill the side flanks beside the centered 4:3 status bar in widescreen
    /// modes with the same tiled border flat used around the reduced view
    /// (`FLOOR7_2`/`GRNROCK`).  Leaves classic 4:3 and pillarbox framing alone.
    fn fill_status_bar_flanks(&mut self) {
        if self.ui.screen != GameScreen::Level {
            return;
        }
        if self.ui.screenblocks == 11 && !self.ui.automap_active {
            return;
        }
        if self.renderer.aspect_policy != AspectPolicy::Widescreen || self.renderer.extra_width <= 0
        {
            return;
        }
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
        let (cx, cy, cw, ch) = layout_rect(&self.renderer);
        let sw = self.frame.width;
        let sh = self.frame.height;
        if cw == 0 || ch == 0 || cx == 0 && cx + cw >= sw {
            return;
        }
        let sbar_top = (cy + ch * 168 / 200).min(sh);
        let bottom = (cy + ch).min(sh);
        if sbar_top >= bottom {
            return;
        }
        let cw_i = cw.max(1) as i32;
        let ch_i = ch.max(1) as i32;
        for ty in sbar_top..bottom {
            let ly = (((ty as i32 - cy as i32) * 200) / ch_i).rem_euclid(64) as usize;
            let row = ty * sw;
            for tx in 0..sw {
                if tx >= cx && tx < cx + cw {
                    continue;
                }
                let lx = (((tx as i32 - cx as i32) * 320) / cw_i).rem_euclid(64) as usize;
                self.frame.pixels[row + tx] = flat[ly * 64 + lx];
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
        let palette = self
            .palettes
            .get(palette_index)
            .copied()
            .unwrap_or([0u8; 768]);
        gamma_palette(&palette, self.usegamma)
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

fn build_net_setup_info(
    mode: GameMode,
    settings: &SessionSettings,
    options: &NetOptions,
) -> SetupInfo {
    let label = settings
        .start_map
        .as_deref()
        .unwrap_or(if mode.is_commercial() {
            "MAP01"
        } else {
            "E1M1"
        });
    let (episode, map) = map_label_parts(label);
    let deathmatch = options.deathmatch.clamp(0, 2) as u8;
    SetupInfo {
        skill: settings.skill,
        episode: if mode.is_commercial() {
            1
        } else {
            episode.clamp(1, 4) as u8
        },
        map: map.clamp(1, if mode.is_commercial() { 32 } else { 9 }) as u8,
        deathmatch,
        nomonsters: settings.nomonsters,
        respawn: settings.respawn,
        fast: settings.fast,
        ticdup: options.ticdup.clamp(1, 9) as u8,
        extratic: options.extratic,
        timer_minutes: if deathmatch != 0 {
            options.timer_minutes.unwrap_or(0)
        } else {
            0
        },
    }
}

fn lerp_fixed(a: Fixed, b: Fixed, alpha: u32) -> Fixed {
    let alpha = i64::from(alpha.min(1_000_000));
    let delta = i64::from(b) - i64::from(a);
    (i64::from(a) + (delta * alpha) / 1_000_000) as Fixed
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
    mouse_capture_allowed: bool,
    last_fullscreen: bool,
    saved: bool,
    audio: Option<crate::audio::AudioHandle>,
    fatal_error: Option<String>,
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
        session.ui.video_fit = fit_index(fit);
        session.ui.video_max_fps = max_fps.min(1000);
        session.ui.video_interpolate = interpolate;
        session.ui.video_fullscreen = fullscreen;
        session.ui.video_mouse_capture = true;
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
            mouse_capture_allowed: true,
            last_fullscreen: fullscreen,
            saved: false,
            audio: None,
            fatal_error: None,
        }
    }

    pub fn set_audio(&mut self, audio: Option<crate::audio::AudioHandle>) {
        self.audio = audio;
    }

    /// Initial mouse-capture preference (`-nocapture` sets false).
    pub fn set_mouse_capture_allowed(&mut self, allowed: bool) {
        self.mouse_capture_allowed = allowed;
        self.session.ui.video_mouse_capture = allowed;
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
        cfg.fit = fit_from_index(self.session.ui.video_fit);
        cfg.max_fps = self.session.ui.video_max_fps.min(1000);
        cfg.interpolate = self.session.ui.video_interpolate;
        cfg.snd_channels = self.session.ui.snd_channels.clamp(1, 8);
        cfg.usegamma = self.session.usegamma.clamp(0, 4);
        cfg.aspect = match self.session.renderer.aspect_policy {
            AspectPolicy::Widescreen => doom_platform::AspectMode::Widescreen,
            AspectPolicy::Pillarbox43 => doom_platform::AspectMode::Pillarbox43,
        };
        // Reflect menu-adjustable options back into `.doomrc`.
        let runtime = RuntimeSettings {
            width: cfg.screen_width as usize,
            height: cfg.screen_height as usize,
            aspect: self.session.renderer.aspect_policy,
            fullscreen,
            fit: fit_from_index(self.session.ui.video_fit),
            max_fps: self.session.ui.video_max_fps.min(1000),
            screenblocks: cfg.screenblocks,
            detail: cfg.detaillevel,
            show_messages: self.session.ui.show_messages,
            mouse_sensitivity: self.session.ui.mouse_sensitivity,
            sfx_volume: self.session.ui.sfx_volume,
            music_volume: self.session.ui.music_volume,
            interpolate: self.session.ui.video_interpolate,
            skill: self.session.ui.skill,
            start_map: None,
            play_demo: None,
            timedemo: None,
            nomonsters: self.session.runtime_flags.nomonsters,
            fast: self.session.runtime_flags.fast,
            respawn: self.session.runtime_flags.respawn,
            audio: self.audio.is_some(),
            loadgame: None,
            record: None,
            max_demo_kb: crate::cli::DEFAULT_MAX_DEMO_KB,
            max_demo_bytes: crate::cli::DEFAULT_MAX_DEMO_BYTES,
            turbo_scale: crate::cli::DEFAULT_TURBO_SCALE,
            usegamma: cfg.usegamma.clamp(0, 4),
            key_bindings: self.session.bindings().clone(),
            mouseb_fire: cfg.mouseb_fire,
            mouseb_strafe: cfg.mouseb_strafe,
            mouseb_forward: cfg.mouseb_forward,
            use_mouse: cfg.use_mouse,
            snd_channels: self.session.ui.snd_channels.clamp(1, 8),
            screen_preset: None,
            net: None,
            capture_mouse: self.session.ui.video_mouse_capture,
            renderer: if self.session.ui.video_renderer_gpu {
                RendererBackend::Gpu
            } else {
                RendererBackend::Software
            },
            filter: FilterMode::from_index(self.session.ui.video_filter),
            mouselook: self.session.ui.mouselook,
            mouselook_invert: self.session.ui.mouselook_invert,
            mouselook_sensitivity: self.session.ui.mouselook_sensitivity.clamp(0, 9),
        };
        apply_settings_to_config(&runtime, &mut cfg);
        if let Err(err) = cfg.save(&path) {
            eprintln!("DOOM: failed to save config {}: {err}", path.display());
        }
        self.config = cfg;
        self.saved = true;
    }

    /// Apply menu-driven presentation/input settings to the app and window
    /// layer.  Keeps session UI values, pacer, presenter and AppControl in
    /// sync in both directions (including external Alt+Enter/Alt+M changes).
    fn sync_app_settings(&mut self, control: Option<&mut AppControl>) {
        let fit = fit_from_index(self.session.ui.video_fit);
        if fit != self.fit {
            self.fit = fit;
            self.frame_dirty = true;
        }
        if self.interpolate != self.session.ui.video_interpolate {
            self.interpolate = self.session.ui.video_interpolate;
            self.frame_dirty = true;
        }
        self.session.set_interpolation(self.interpolate);
        let fps = self.session.ui.video_max_fps.min(1000);
        if self.pacer.max_fps() != fps {
            self.pacer.set_max_fps(fps);
        }
        self.mouse_capture_allowed = self.session.ui.video_mouse_capture;
        if let Some(control) = control {
            control.set_max_fps(fps);
            let desired_fullscreen = self.session.ui.video_fullscreen;
            if control.is_fullscreen() != desired_fullscreen {
                control.set_fullscreen(desired_fullscreen);
            }
            self.last_fullscreen = control.is_fullscreen();
            self.session.ui.video_fullscreen = self.last_fullscreen;
            // Feed the current monitor's physical resolution to the Video
            // menu so Retina/HiDPI displays can be selected at native pixels.
            let native = control
                .monitor_size()
                .map(|(w, h)| (w as usize, h as usize));
            if native.is_some() && self.session.ui.native_resolution != native {
                self.session.ui.native_resolution = native;
                self.frame_dirty = true;
            }
        }
    }

    fn render_if_needed(&mut self) {
        if self.frame_dirty || self.interpolate {
            self.session.render_frame();
            self.frame_dirty = false;
        }
    }

    fn step_simulation(&mut self) {
        let step = self.pacer.step_clock(&self.clock);
        let net = self.session.is_netgame();
        if step.tics > 0 || net {
            // Network games pump packets/commands every display frame even
            // when no new 35 Hz tic is due yet.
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
    }

    fn step_and_render(&mut self) {
        self.step_simulation();
        self.sync_app_settings(None);
        self.render_if_needed();
    }

    fn finish_session_errors(&mut self, control: &mut AppControl) {
        if let Some(err) = self.session.pending_error.take() {
            self.fatal_error = Some(err);
            self.session.quit_requested = true;
        }
        if self.session.quit_requested {
            self.session.disconnect_network();
            if self.fatal_error.is_none() {
                self.save_config(control.is_fullscreen());
            }
            control.exit();
        }
    }

    fn present_frame(&mut self, presenter: &mut Presenter) {
        let desired = if self.session.ui.video_renderer_gpu {
            RendererBackend::Gpu
        } else {
            RendererBackend::Software
        };
        if presenter.active_backend() != desired
            && let Err(err) = presenter.set_backend(desired)
        {
            eprintln!("DOOM: GPU renderer unavailable ({err}); falling back to software");
            self.session.ui.video_renderer_gpu = false;
        }
        let color_filter = FilterMode::from_index(self.session.ui.video_filter);
        let palette = self.session.frame_palette();
        if let Err(err) = presenter.present_indexed(
            &self.session.frame.pixels,
            self.session.frame.width,
            self.session.frame.height,
            &palette,
            self.fit,
            color_filter,
        ) {
            self.fatal_error = Some(format!("presentation error: {err}"));
            self.session.quit_requested = true;
        }
    }

    pub fn take_fatal_error(&mut self) -> Option<String> {
        self.fatal_error.take()
    }
}

impl AppHandler for DoomApp {
    fn on_event(&mut self, event: PlatformEvent, control: &mut AppControl) {
        match event {
            PlatformEvent::QuitRequested => {
                self.session.disconnect_network();
                if self.fatal_error.is_none() {
                    self.save_config(control.is_fullscreen());
                }
                control.exit();
            }
            PlatformEvent::FocusLost => {
                self.session.on_input_focus_lost();
                self.pacer.on_focus_lost();
            }
            PlatformEvent::ToggleFullscreen => {
                control.toggle_fullscreen();
                self.last_fullscreen = control.is_fullscreen();
                self.session.ui.video_fullscreen = self.last_fullscreen;
            }
            PlatformEvent::ToggleMouseCapture => {
                self.mouse_capture_allowed = !self.mouse_capture_allowed;
                self.session.ui.video_mouse_capture = self.mouse_capture_allowed;
                if self.mouse_capture_allowed {
                    self.session.ui.show_message("Mouse capture ON");
                    let want = self.session.wants_mouse_capture();
                    if want {
                        control.set_mouse_capture(true);
                        self.captured = true;
                    }
                } else {
                    self.session.ui.show_message("Mouse capture OFF");
                    control.set_mouse_capture(false);
                    self.captured = false;
                }
            }
            other => self.session.on_platform_event(other),
        }
    }

    fn on_frame(&mut self, presenter: &mut Presenter) {
        self.step_and_render();
        self.present_frame(presenter);
    }

    fn on_frame_with_control(&mut self, presenter: &mut Presenter, control: &mut AppControl) {
        self.step_simulation();
        self.sync_app_settings(Some(control));
        self.render_if_needed();
        self.present_frame(presenter);

        let want_capture = self.session.wants_mouse_capture() && self.mouse_capture_allowed;
        if want_capture != self.captured {
            control.set_mouse_capture(want_capture);
            self.captured = want_capture;
        }
        self.last_fullscreen = control.is_fullscreen();
        self.finish_session_errors(control);
    }

    fn needs_background_ticks(&self) -> bool {
        self.session.is_netgame()
    }

    fn on_background_frame(&mut self, presenter: &mut Presenter, control: &mut AppControl) {
        self.step_simulation();
        self.sync_app_settings(Some(control));
        self.render_if_needed();
        self.present_frame(presenter);
        self.last_fullscreen = control.is_fullscreen();
        self.finish_session_errors(control);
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
    const MAX_W: usize = 1920;
    const MAX_H: usize = 1080;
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
    let mut config_unreadable = false;
    let config = match &config_path {
        Some(path) => match Config::load_or_default(path) {
            Ok(cfg) => cfg,
            Err(err) => {
                eprintln!(
                    "DOOM: failed to read config {}: {err}; using defaults",
                    path.display()
                );
                config_unreadable = true;
                Config::default()
            }
        },
        None => Config::default(),
    };
    let config_save_path = if config_unreadable {
        None
    } else {
        config_path.clone()
    };

    let wad_path = crate::resolve_iwad_path(cli.wad.as_deref())?;
    let mut wads = WadDirectory::new();
    wads.add_file(&wad_path)
        .map_err(|e| format!("failed to load {}: {e}", wad_path.display()))?;
    let game_mode = detect_game_mode(Some(&wad_path), &wads);
    // Auto-load PWAD mods/extensions from custom_wads/ (sorted), then any
    // explicit -file PWADs on top.
    let mut pwads = crate::find_custom_wads();
    pwads.extend(cli.pwads.iter().cloned());
    for pwad in &pwads {
        if let Err(err) = wads.add_file(pwad) {
            // C W_AddFile prints a warning and continues when a -file PWAD
            // cannot be opened (d_main.c/w_wad.c).
            eprintln!(" couldn't open {}", pwad.display());
            let _ = err;
        }
    }
    crate::cli::validate_modified_game(game_mode, &wads, !pwads.is_empty())?;

    let mut settings = resolve_settings(&cli, &config, game_mode)?;
    if let Some(demo_name) = &settings.timedemo {
        drop(wads);
        return run_timedemo(&wad_path, &pwads, demo_name);
    }
    let loadgame = if settings.play_demo.is_none() {
        settings.loadgame.clone()
    } else {
        None
    };
    if loadgame.is_some() {
        settings.start_map = None;
        settings.record = None;
    }
    let mut session = DoomSession::from_runtime(wads, game_mode, &settings)?;
    session
        .state
        .sound
        .set_num_channels(settings.snd_channels.clamp(1, 8) as usize);
    for i in 0..10usize {
        if let Some(value) = config.extra_string(&format!("chatmacro{i}")) {
            session.ui.set_chat_macro(i, value);
        }
    }
    if let Some(raw) = loadgame {
        let env = doom_platform::EnvContext::from_process();
        let trimmed = raw.trim();
        let path = if std::path::Path::new(trimmed).is_file()
            || trimmed.contains(std::path::MAIN_SEPARATOR)
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.to_ascii_lowercase().ends_with(".dsg")
        {
            PathBuf::from(trimmed)
        } else {
            let slot: u32 = trimmed
                .parse()
                .map_err(|_| format!("invalid -loadgame slot '{raw}'"))?;
            if slot > QUICK_SAVE_SLOT as u32 {
                return Err(format!("invalid -loadgame slot '{raw}'"));
            }
            doom_platform::resolve_load_save_path(slot, &env)
        };
        let data =
            std::fs::read(&path).map_err(|_| format!("Couldn't read file {}", path.display()))?;
        session.load_from_save_bytes(&data)?;
    }
    let (win_w, win_h) = initial_window_size(settings.width, settings.height);
    let mut app = DoomApp::new(
        session,
        config,
        config_save_path,
        settings.fit,
        settings.max_fps,
        settings.interpolate,
        settings.fullscreen,
    );
    app.set_mouse_capture_allowed(settings.capture_mouse);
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
        renderer: settings.renderer,
    };
    let loop_result = doom_platform::run_window_with_options(options, &mut app);
    if let Some(err) = app.take_fatal_error() {
        return Err(err);
    }
    loop_result.map_err(|e| e.to_string())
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
    let mode = detect_game_mode(Some(iwad_path), &wads);
    let demo = demo_lump_or_file(&wads, demo_name)?;
    let resources = Resources::load(&wads).map_err(|e| format!("failed to load resources: {e}"))?;
    let start = Instant::now();
    let result = doom_engine::demo::play_demo_with_options(
        &wads,
        resources,
        &demo,
        Some(mode),
        None,
        doom_engine::demo::DemoPlayOptions::c_compat(),
    )
    .map_err(|e| e.to_string())?;
    let elapsed = start.elapsed();
    let realtics = (elapsed.as_secs_f64() * 35.0).floor().max(1.0) as u64;
    Err(format!(
        "timed {} gametics in {} realtics",
        result.tics, realtics
    ))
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
            RenderTarget::new(1024, 768, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
            RenderTarget::new(1920, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(1920, 1080, AspectPolicy::Pillarbox43),
            RenderTarget::new(1440, 900, AspectPolicy::Widescreen),
            RenderTarget::new(2560, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(800, 1000, AspectPolicy::Widescreen),
            RenderTarget::new(800, 1000, AspectPolicy::Pillarbox43),
        ];
        let mut hashes = Vec::new();
        for (index, target) in variations.into_iter().enumerate() {
            let mut session = map_session(&wads, mode, &map, target, 11);
            session.set_interpolation(true);
            session.set_interpolation_alpha(if index % 2 == 0 { 0 } else { 500_000 });
            session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
            session.on_platform_event(PlatformEvent::KeyDown(KEY_RIGHTARROW));
            session.tick_tics(35);
            session.render_frame();
            assert_eq!(session.frame.width, target.width);
            assert_eq!(session.frame.height, target.height);
            assert_eq!(session.state.leveltime, 35);
            hashes.push((
                session.state.trace_hash(),
                session.state.gameplay_hash(),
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
        let targets = [
            RenderTarget::classic(),
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            RenderTarget::new(1920, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
            RenderTarget::new(2560, 1080, AspectPolicy::Widescreen),
        ];
        let mut traces = Vec::new();
        for (index, target) in targets.into_iter().enumerate() {
            let settings = SessionSettings {
                target,
                screenblocks: 11,
                play_demo: Some("DEMO1".to_string()),
                ..SessionSettings::default()
            };
            let mut session = DoomSession::new(wads.clone(), mode, settings).expect("demo");
            session.set_interpolation(true);
            session.set_interpolation_alpha(if index % 2 == 0 { 0 } else { 600_000 });
            session.tick_tics(30);
            session.render_frame();
            assert_eq!(session.state.leveltime, 30);
            assert!(session.demo.is_some());
            let nonzero = session.frame.pixels.iter().filter(|&&p| p != 0).count();
            assert!(nonzero > session.frame.pixels.len() / 10);
            traces.push((
                session.state.trace_hash(),
                session.state.gameplay_hash(),
                session.state.rng.rnd_index(),
                session.state.rng.prnd_index(),
            ));
        }
        assert!(traces.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn demo_playback_interpolates_presentation_without_changing_trace() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("DEMO1").is_none() {
            return;
        }
        let make = || {
            let mut session = DoomSession::new(
                wads.clone(),
                mode,
                SessionSettings {
                    target: RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
                    screenblocks: 11,
                    play_demo: Some("DEMO1".to_string()),
                    ..SessionSettings::default()
                },
            )
            .expect("demo");
            session.tick_tics(30);
            session
        };
        let mut plain = make();
        let mut interp = make();
        interp.set_interpolation(true);
        assert_eq!(plain.state.trace_hash(), interp.state.trace_hash());
        interp.set_interpolation_alpha(0);
        interp.render_frame();
        let start = interp.frame.region_hash(0, 0, 1280, 720);
        interp.set_interpolation_alpha(600_000);
        interp.render_frame();
        let mid = interp.frame.region_hash(0, 0, 1280, 720);
        assert_ne!(start, mid, "demo playback did not use interpolation");
        plain.set_interpolation_alpha(1_000_000);
        plain.render_frame();
        interp.set_interpolation_alpha(1_000_000);
        interp.render_frame();
        assert_eq!(plain.state.trace_hash(), interp.state.trace_hash());
        assert_eq!(
            plain.frame.region_hash(0, 0, 1280, 720),
            interp.frame.region_hash(0, 0, 1280, 720)
        );
        // Continue both demos: interpolation must not alter simulation/demo sync.
        plain.tick_tics(20);
        interp.tick_tics(20);
        assert_eq!(plain.state.trace_hash(), interp.state.trace_hash());
        assert_eq!(plain.state.rng.rnd_index(), interp.state.rng.rnd_index());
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
        for _ in 0..1200 {
            if session.ui.screen == GameScreen::Level {
                break;
            }
            session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ENTER));
            session.tick_tics(1);
        }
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
        for _ in 0..1200 {
            if session.ui.screen == GameScreen::Level {
                break;
            }
            session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_ENTER));
            session.tick_tics(1);
        }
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
        assert_eq!(
            session.frame_palette(),
            gamma_palette(&session.palettes[0], 0)
        );
        session.ui.screen = GameScreen::Level;
        session.state.players[0].damage_count = 8;
        assert_eq!(
            session.frame_palette(),
            gamma_palette(&session.palettes[2], 0)
        );
        session.state.players[0].damage_count = 0;
        session.state.players[0].bonus_count = 8;
        assert_eq!(
            session.frame_palette(),
            gamma_palette(&session.palettes[10], 0)
        );
        session.state.players[0].bonus_count = 0;
        session.state.players[0].powers[3] = 500;
        assert_eq!(
            session.frame_palette(),
            gamma_palette(&session.palettes[13], 0)
        );
    }

    #[test]
    fn window_size_scaling_and_map_parts() {
        assert_eq!(initial_window_size(320, 200), (800, 600));
        assert_eq!(initial_window_size(640, 400), (800, 600));
        assert_eq!(initial_window_size(800, 600), (800, 600));
        assert_eq!(initial_window_size(1920, 1080), (1920, 1080));
        assert_eq!(map_label_parts("E2M5"), (2, 5));
        assert_eq!(map_label_parts("MAP07"), (1, 7));
    }

    fn temp_test_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("doom-m5-{label}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn wasd_layout_moves_and_strafes_via_keyboard() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                start_map: Some(map),
                bindings: InputBindings::wasd(),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        assert_eq!(session.ui.key_bindings, doom_engine::ui::WASD_KEY_BINDINGS);
        assert_eq!(session.ui.key_layout(), doom_engine::ui::KeyLayout::Wasd);
        // Drive the bindings directly as the input edge loop does after the
        // level screen consumes movement keys.
        session.keys_down[usize::from(b'w')] = true;
        let cmd = session.build_ticcmd();
        assert_eq!(cmd.forward_move, 25);
        session.keys_down.fill(false);
        session.keys_down[usize::from(b's')] = true;
        assert_eq!(session.build_ticcmd().forward_move, -25);
        session.keys_down.fill(false);
        session.keys_down[usize::from(b'a')] = true;
        assert!(session.build_ticcmd().side_move < 0);
        session.keys_down.fill(false);
        session.keys_down[usize::from(b'd')] = true;
        assert!(session.build_ticcmd().side_move > 0);
        session.keys_down.fill(false);
        session.keys_down[usize::from(KEY_RIGHTARROW)] = true;
        assert_ne!(session.build_ticcmd().angle_turn, 0);
        session.keys_down.fill(false);

        // The UI layout action updates the live session binding table too.
        session.apply_ui_action(UiAction::SetKeyBindings(
            doom_engine::ui::C_DEFAULT_KEY_BINDINGS,
        ));
        assert_eq!(session.bindings().key_up, KEY_UPARROW);
        assert_eq!(session.bindings().key_strafeleft, b',');
        assert_eq!(session.ui.key_layout(), doom_engine::ui::KeyLayout::Arrows);
    }

    #[test]
    fn custom_bindings_turbo_and_gamma_work() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let bindings = doom_platform::InputBindings {
            key_up: b'w',
            key_fire: b'f',
            key_use: b'u',
            ..doom_platform::InputBindings::default()
        };
        let mut session = DoomSession::new(
            wads.clone(),
            mode,
            SessionSettings {
                start_map: Some(map.clone()),
                bindings,
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.keys_down[usize::from(b'w')] = true;
        session.keys_down[usize::from(b'f')] = true;
        session.keys_down[usize::from(b'u')] = true;
        let cmd = session.build_ticcmd();
        assert_eq!(cmd.forward_move, 25);
        assert_eq!(cmd.buttons & BT_ATTACK, BT_ATTACK);
        assert_eq!(cmd.buttons & BT_USE, BT_USE);

        // C turbo scales forwardmove and MAXPLMOVE; 400% wraps as i8.
        let mut turbo200 = DoomSession::new(
            wads.clone(),
            mode,
            SessionSettings {
                start_map: Some(map.clone()),
                turbo_scale: 200,
                ..SessionSettings::default()
            },
        )
        .expect("turbo200");
        turbo200.keys_down[usize::from(KEY_UPARROW)] = true;
        turbo200.keys_down[usize::from(doom_platform::input::KEY_RSHIFT)] = true;
        assert_eq!(turbo200.build_ticcmd().forward_move, 100);
        let mut turbo400 = DoomSession::new(
            wads.clone(),
            mode,
            SessionSettings {
                start_map: Some(map.clone()),
                turbo_scale: 400,
                ..SessionSettings::default()
            },
        )
        .expect("turbo400");
        turbo400.keys_down[usize::from(KEY_UPARROW)] = true;
        turbo400.keys_down[usize::from(doom_platform::input::KEY_RSHIFT)] = true;
        assert_eq!(turbo400.build_ticcmd().forward_move, -56);

        session.apply_ui_action(UiAction::SetGamma(2));
        assert_eq!(session.usegamma, 2);
        session.ui.screen = GameScreen::Level;
        if !session.palettes.is_empty() {
            assert_eq!(
                session.frame_palette(),
                gamma_palette(&session.palettes[0], 2)
            );
        }
    }

    #[test]
    fn pause_shell_advances_global_tic_and_status_random() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        let Some(map) = first_map(&wads) else {
            return;
        };
        let mut session = map_session(&wads, mode, &map, RenderTarget::classic(), 11);
        session.tick_tics(1);
        let leveltime = session.state.leveltime;
        let gametic = session.state.gametic;
        let rnd = session.state.rng.rnd_index();
        session.on_platform_event(PlatformEvent::KeyDown(KEY_PAUSE));
        session.tick_tics(2);
        assert_eq!(session.state.leveltime, leveltime);
        assert_eq!(session.state.gametic, gametic + 2);
        assert_eq!(session.state.sound.gametic, session.state.gametic);
        assert_ne!(session.state.rng.rnd_index(), rnd);
    }

    #[test]
    fn save_load_slot_roundtrip_with_env_override() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let dir = temp_test_dir("save");
        let env = doom_platform::EnvContext {
            home: Some(dir.clone()),
            cwd: Some(dir.clone()),
            ..Default::default()
        };
        let settings = SessionSettings {
            start_map: Some("E1M1".into()),
            save_env: Some(env.clone()),
            ..SessionSettings::default()
        };
        let mut session = DoomSession::new(wads.clone(), mode, settings.clone()).expect("session");
        session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
        session.tick_tics(12);
        session.on_platform_event(PlatformEvent::KeyUp(KEY_UPARROW));
        session.state.players[0].health = 73;
        session.state.players[0].ammo[0] = 17;
        let saved_hash = session.state.trace_hash();
        session
            .save_game_to_slot(1, "M5 TEST SAVE")
            .expect("save slot");
        let path = doom_platform::save_slot_path(1, &env);
        assert!(path.is_file(), "save file missing at {}", path.display());
        session.refresh_save_slots();
        assert_eq!(session.ui.save_slot_description(1), "M5 TEST SAVE");
        let meta_data = std::fs::read(&path).expect("read save");
        let meta = load_save_meta(&meta_data).expect("save meta");
        assert_eq!(meta.description, "M5 TEST SAVE");

        let mut loaded = DoomSession::new(wads.clone(), mode, settings).expect("fresh session");
        loaded.apply_ui_action(UiAction::LoadGame { slot: 1 });
        assert_eq!(loaded.state.trace_hash(), saved_hash);
        assert_eq!(loaded.state.players[0].health, 73);
        assert_eq!(loaded.state.players[0].ammo[0], 17);
        assert_eq!(
            loaded.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M1")
        );
        // Both sessions continue identically from the restored state.
        for _ in 0..8 {
            session.tick_tics(1);
            loaded.tick_tics(1);
        }
        assert_eq!(loaded.state.trace_hash(), session.state.trace_hash());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_demo_roundtrip_and_q_stop() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let dir = temp_test_dir("record");
        let prefix = dir.join("rec");
        let settings = SessionSettings {
            start_map: Some("E1M1".into()),
            record: Some(prefix.to_string_lossy().into_owned()),
            max_demo_bytes: crate::cli::DEFAULT_MAX_DEMO_BYTES,
            ..SessionSettings::default()
        };
        let mut session = DoomSession::new(wads.clone(), mode, settings).expect("session");
        session.set_interpolation(true);
        session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
        session.tick_tics(10);
        let recorded_hash = session.state.trace_hash();
        // Recording keeps the live presentation interpolation enabled and
        // rendering at a sub-tic alpha never alters the recorded simulation.
        session.set_interpolation_alpha(0);
        session.render_frame();
        let rec_start = session.frame.region_hash(0, 0, 320, 200);
        session.set_interpolation_alpha(600_000);
        session.render_frame();
        let rec_mid = session.frame.region_hash(0, 0, 320, 200);
        assert_ne!(
            rec_start, rec_mid,
            "recording presentation did not interpolate"
        );
        assert_eq!(session.state.trace_hash(), recorded_hash);
        session.on_platform_event(PlatformEvent::KeyDown(b'q'));
        session.tick_tics(1);
        assert!(session.quit_requested);
        assert!(
            session
                .pending_error
                .as_deref()
                .is_some_and(|err| err.contains("recorded"))
        );
        let path = dir.join("rec.lmp");
        let bytes = std::fs::read(&path).expect("recorded demo file");
        let header = DemoHeader::parse(&bytes).expect("recorded header");
        assert_eq!(header.version, 110);
        let resources = Resources::load(&wads).expect("resources");
        let replay = doom_engine::demo::play_demo_with_options(
            &wads,
            resources,
            &bytes,
            Some(mode),
            None,
            doom_engine::demo::DemoPlayOptions::c_compat(),
        )
        .expect("replay recorded demo");
        assert_eq!(replay.tics, 10);
        assert_eq!(replay.final_hash, recorded_hash);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn high_res_presets_render_and_mouse_aim_is_resolution_invariant() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        for (w, h) in [
            (800, 600),
            (1024, 768),
            (1280, 720),
            (1920, 1080),
            (1280, 800),
            (1440, 900),
        ] {
            let mut session = map_session(
                &wads,
                mode,
                "E1M1",
                RenderTarget::new(w, h, AspectPolicy::Widescreen),
                9,
            );
            session.tick_tics(1);
            session.render_frame();
            assert_eq!((session.frame.width, session.frame.height), (w, h));
            let nonblack = session.frame.pixels.iter().filter(|&&p| p != 0).count();
            assert!(nonblack > (w * h) / 4, "{w}x{h} frame unexpectedly blank");
        }
        let mut a = map_session(
            &wads,
            mode,
            "E1M1",
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            11,
        );
        let mut b = map_session(
            &wads,
            mode,
            "E1M1",
            RenderTarget::new(1440, 900, AspectPolicy::Widescreen),
            11,
        );
        for session in [&mut a, &mut b] {
            session.on_platform_event(PlatformEvent::MouseMove { dx: 37, dy: -21 });
            session.tick_tics(1);
        }
        assert_eq!(
            a.state.players[0].cmd.angle_turn,
            b.state.players[0].cmd.angle_turn
        );
        assert_eq!(
            a.state.players[0].cmd.forward_move,
            b.state.players[0].cmd.forward_move
        );
        assert_eq!(
            a.state.players[0].cmd.side_move,
            b.state.players[0].cmd.side_move
        );
    }

    #[test]
    fn automap_allows_movement_with_follow_and_pans_when_follow_disabled() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let mut session = map_session(&wads, mode, "E1M1", RenderTarget::classic(), 11);
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_TAB));
        session.tick_tics(1);
        assert!(session.ui.automap_active);
        assert!(session.ui.automap_view.follow_player);
        let mo_id = session.state.players[0].mo.expect("player mobj");
        let (x0, y0) = {
            let mo = &session.state.mobjs[mo_id.index()];
            (mo.x, mo.y)
        };
        session.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
        session.tick_tics(5);
        let (x1, y1) = {
            let mo = &session.state.mobjs[mo_id.index()];
            (mo.x, mo.y)
        };
        assert_ne!((x0, y0), (x1, y1), "player did not move in follow automap");

        // Turn follow off with 'f'; clear residual momentum so arrow keys
        // panning the map rather than moving/turning the player is exact.
        session.on_platform_event(PlatformEvent::KeyUp(KEY_UPARROW));
        session.on_platform_event(PlatformEvent::KeyDown(b'f'));
        session.tick_tics(1);
        {
            let mo = &mut session.state.mobjs[mo_id.index()];
            mo.momx = 0;
            mo.momy = 0;
        }
        assert!(!session.ui.automap_view.follow_player);
        let (x2, y2, a2) = {
            let mo = &session.state.mobjs[mo_id.index()];
            (mo.x, mo.y, mo.angle)
        };
        session.on_platform_event(PlatformEvent::KeyDown(KEY_RIGHTARROW));
        session.tick_tics(3);
        let (x3, y3, a3) = {
            let mo = &session.state.mobjs[mo_id.index()];
            (mo.x, mo.y, mo.angle)
        };
        assert_eq!((x2, y2, a2), (x3, y3, a3));
        assert_ne!(session.ui.automap_view.pan_x, 0);
    }

    #[test]
    fn quick_save_load_restores_high_res_wipe() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let dir = temp_test_dir("quicksave");
        let env = doom_platform::EnvContext {
            home: Some(dir.clone()),
            cwd: Some(dir.clone()),
            ..Default::default()
        };
        let mut session = DoomSession::new(
            wads.clone(),
            mode,
            SessionSettings {
                target: RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
                start_map: Some("E1M1".into()),
                save_env: Some(env.clone()),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.tick_tics(2);
        session.render_frame();
        session.state.players[0].health = 64;
        session.state.players[0].ammo[0] = 23;
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_F6));
        session.tick_tics(1);
        let quick_path =
            doom_platform::save_slot_path(doom_engine::ui::QUICK_SAVE_SLOT as u32, &env);
        assert!(quick_path.is_file());
        assert!(session.ui.quick_save_available());
        assert_eq!(session.ui.menu, MenuState::None);

        session.state.players[0].health = 10;
        session.state.players[0].ammo[0] = 0;
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_F9));
        session.tick_tics(1);
        assert_eq!(session.state.players[0].health, 64);
        assert_eq!(session.state.players[0].ammo[0], 23);
        assert_eq!(session.ui.menu, MenuState::None);
        // The classic melt wipe is restored, but runs at the native target
        // resolution instead of stretching a 320x200 frame.
        session.render_frame();
        assert!(session.ui.wipe_active());
        assert_eq!(
            (session.ui.wipe.width(), session.ui.wipe.height()),
            (1280, 720)
        );
        for _ in 0..300 {
            if !session.ui.wipe_active() {
                break;
            }
            session.tick_tics(1);
            session.render_frame();
        }
        assert!(!session.ui.wipe_active());
        assert_eq!(
            session.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M1")
        );
        // Loading a normal F3 slot shows the same high-res melt transition.
        session.state.players[0].health = 11;
        session.save_game_to_slot(1, "F3 TEST").unwrap();
        session.state.players[0].health = 50;
        session.ui.set_gamestate(GameScreen::Level);
        session.apply_ui_action(UiAction::LoadGame { slot: 1 });
        assert_eq!(session.state.players[0].health, 11);
        session.render_frame();
        assert!(session.ui.wipe_active());
        assert_eq!(
            (session.ui.wipe.width(), session.ui.wipe.height()),
            (1280, 720)
        );
        for _ in 0..300 {
            if !session.ui.wipe_active() {
                break;
            }
            session.tick_tics(1);
            session.render_frame();
        }
        assert!(!session.ui.wipe_active());
        assert_eq!(session.ui.menu, MenuState::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn automap_follow_and_pan_interpolate_at_native_resolution() {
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
                start_map: Some("E1M1".into()),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.set_interpolation(true);
        session.tick_tics(2);
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_TAB));
        session.tick_tics(1);
        assert!(session.ui.automap_active);
        // Automap is rasterized natively at target resolution rather than
        // upscaling the 320x200 logical frame (which creates 3px/4px blocks).
        session.render_frame();
        let mut crisp_edges = 0usize;
        for y in 0..720 {
            for x in 0..1279 {
                if session.frame.get(x, y) != session.frame.get(x + 1, y)
                    && (!(160..1120).contains(&x) || (x - 160) % 3 != 2)
                {
                    crisp_edges += 1;
                }
            }
        }
        assert!(
            crisp_edges > 100,
            "automap does not appear to be rendered at native resolution"
        );
        // Follow scrolling is interpolated between tics; zoom in enough that
        // a sub-tic shift is visible in the rasterized map.
        session.ui.automap_view.zoom_percent = 300;
        session.on_platform_event(PlatformEvent::KeyDown(doom_platform::input::KEY_UPARROW));
        session.tick_tics(8);
        session.on_platform_event(PlatformEvent::KeyUp(doom_platform::input::KEY_UPARROW));
        session.set_interpolation_alpha(0);
        session.render_frame();
        let h0 = session.frame.region_hash(0, 0, 1280, 720);
        session.set_interpolation_alpha(600_000);
        session.render_frame();
        let hmid = session.frame.region_hash(0, 0, 1280, 720);
        assert_ne!(h0, hmid, "automap follow did not interpolate between tics");
        // Panning (follow off) is also interpolated per tic.
        session.on_platform_event(PlatformEvent::KeyDown(b'f'));
        session.tick_tics(1);
        assert!(!session.ui.automap_view.follow_player);
        session.on_platform_event(PlatformEvent::KeyDown(KEY_RIGHTARROW));
        session.tick_tics(1);
        session.on_platform_event(PlatformEvent::KeyUp(KEY_RIGHTARROW));
        let trace = session.state.trace_hash();
        session.set_interpolation_alpha(0);
        session.render_frame();
        let p0 = session.frame.region_hash(0, 0, 1280, 720);
        session.set_interpolation_alpha(600_000);
        session.render_frame();
        let pmid = session.frame.region_hash(0, 0, 1280, 720);
        assert_ne!(p0, pmid, "automap pan did not interpolate between tics");
        assert_eq!(session.state.trace_hash(), trace);
    }
    #[test]
    fn high_res_cutover_hud_anchoring_border_and_bars_matrix() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let targets = [
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            RenderTarget::new(1024, 768, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Pillarbox43),
            RenderTarget::new(1920, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(1920, 1080, AspectPolicy::Pillarbox43),
            RenderTarget::new(1440, 900, AspectPolicy::Widescreen),
            RenderTarget::new(2560, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(800, 1000, AspectPolicy::Widescreen),
            RenderTarget::new(800, 1000, AspectPolicy::Pillarbox43),
        ];
        for target in targets {
            let w = target.width;
            let h = target.height;
            let mut session = map_session(&wads, mode, "E1M1", target, 9);
            session.tick_tics(2);
            session.render_frame();
            assert_eq!((session.frame.width, session.frame.height), (w, h));
            let (cx, cy, cw, ch) = layout_rect(&session.renderer);
            assert!(cx + cw <= w && cy + ch <= h);
            // The status bar is anchored to the bottom of the 4:3 content
            // rectangle: logical y=168..199 maps to that band.
            let bar_top = cy + (168 * ch) / 200;
            let bar_area = cw * (h - bar_top).max(1);
            let bar_nonzero = (bar_top..h)
                .flat_map(|y| (cx..cx + cw).map(move |x| y * w + x))
                .filter(|&i| session.frame.pixels[i] != 0)
                .count();
            assert!(
                bar_nonzero * 4 > bar_area,
                "status bar missing at {}x{:?} (cx={cx} cy={cy} cw={cw} ch={ch}): {bar_nonzero}/{bar_area}",
                w,
                target.aspect
            );
            // Top-left border uses the tiled flat around the screenblocks 9
            // view rather than bare black.
            let bw = (cw / 8).max(1);
            let bh = (ch / 12).max(1);
            let border_nonzero = (cy..cy + bh)
                .flat_map(|y| (cx..cx + bw).map(move |x| y * w + x))
                .filter(|&i| session.frame.pixels[i] != 0)
                .count();
            assert!(
                border_nonzero > (bw * bh) / 4,
                "view border flat missing at {w}x{h} {:?}",
                target.aspect
            );
            // Widescreen HUD side flanks are filled with the tiled border
            // flat instead of bare black beside the centered status bar.
            if target.aspect == AspectPolicy::Widescreen && cx > 0 {
                let flank_area = cx * (h - bar_top).max(1);
                let flank_nonzero = (bar_top..h)
                    .flat_map(|y| (0..cx).map(move |x| y * w + x))
                    .filter(|&i| session.frame.pixels[i] != 0)
                    .count();
                assert!(
                    flank_nonzero * 2 > flank_area,
                    "status bar flank flat missing at {w}x{h} ({flank_nonzero}/{flank_area})"
                );
            }
            // Pillarbox/letterbox regions outside the 4:3 content rect stay
            // black (palette index 0) when the aspect policy pillarboxes.
            if target.aspect == AspectPolicy::Pillarbox43 {
                let outside_nonzero = (0..h)
                    .flat_map(|y| {
                        let row = y * w;
                        (0..w)
                            .filter(move |x| *x < cx || *x >= cx + cw)
                            .map(move |x| row + x)
                    })
                    .filter(|&i| session.frame.pixels[i] != 0)
                    .count();
                assert_eq!(outside_nonzero, 0, "pillarbox bars not black at {w}x{h}");
            }
        }
    }

    #[test]
    fn high_res_intermission_bars_are_black_on_both_sides() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        for aspect in [AspectPolicy::Widescreen, AspectPolicy::Pillarbox43] {
            let mut session = map_session(
                &wads,
                mode,
                "E1M1",
                RenderTarget::new(1280, 720, aspect),
                11,
            );
            session.state.level_completed = true;
            session.tick_tics(1);
            assert_eq!(session.ui.screen, GameScreen::Intermission);
            session.render_frame();
            for _ in 0..300 {
                if !session.ui.wipe_active() {
                    break;
                }
                session.tick_tics(1);
                session.render_frame();
            }
            assert!(!session.ui.wipe_active());
            let left_nonzero = (0..720)
                .filter(|&y| session.frame.pixels[y * 1280] != 0)
                .count();
            let right_nonzero = (0..720)
                .filter(|&y| session.frame.pixels[y * 1280 + 1279] != 0)
                .count();
            assert_eq!(left_nonzero, 0, "left intermission bar not black");
            assert_eq!(right_nonzero, 0, "right intermission bar not black");
            let center_nonzero = (0..720)
                .filter(|&y| session.frame.pixels[y * 1280 + 640] != 0)
                .count();
            assert!(center_nonzero > 100, "intermission content missing");
        }
    }

    #[test]
    fn melt_wipe_consumes_exact_c_m_random_across_targets() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        for target in [
            RenderTarget::classic(),
            RenderTarget::new(800, 600, AspectPolicy::Widescreen),
            RenderTarget::new(1280, 720, AspectPolicy::Widescreen),
            RenderTarget::new(1920, 1080, AspectPolicy::Widescreen),
            RenderTarget::new(2560, 1080, AspectPolicy::Widescreen),
        ] {
            let mut session = map_session(&wads, mode, "E1M1", target, 11);
            session.tick_tics(2);
            session.render_frame();
            assert!(!session.ui.wipe_active());
            // Force a screen transition with a pending wipe and render once.
            session.ui.set_gamestate(GameScreen::Level);
            assert!(session.ui.will_start_wipe());
            let before = session.state.rng.rnd_index();
            session.render_frame();
            let expected = (before as u16 + 320) % 256;
            assert_eq!(
                session.state.rng.rnd_index(),
                expected as u8,
                "wipe must consume exactly 320 M_Random draws at {}x{}",
                target.width,
                target.height
            );
            assert!(
                session.ui.wipe_active(),
                "wipe did not start at {}x{}",
                target.width,
                target.height
            );
            // Redraws while active must not consume more RNG.
            let mid = session.state.rng.rnd_index();
            session.render_frame();
            assert_eq!(session.state.rng.rnd_index(), mid);
        }
    }

    #[test]
    fn loopback_two_player_chat_roundtrip_and_display() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let p1 = free_udp_port();
        let p2 = free_udp_port();
        if p1 == p2 {
            return;
        }
        let ports = [p1, p2];
        let make_settings = |player: usize, port: u16| SessionSettings {
            target: RenderTarget::classic(),
            screenblocks: 11,
            start_map: Some("E1M1".into()),
            net: Some(net_options(player, &ports, port, 0, Some(1))),
            ..SessionSettings::default()
        };
        let rx1 = spawn_net_session(wads.clone(), mode, make_settings(0, p1));
        let rx2 = spawn_net_session(wads.clone(), mode, make_settings(1, p2));
        let mut s1 = recv_net_session(rx1).expect("player 1 session");
        let mut s2 = recv_net_session(rx2).expect("player 2 session");
        for guard in 0..500 {
            s1.tick_tics(1);
            s2.tick_tics(1);
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            if s1.state.gametic >= 2 && s1.state.gametic == s2.state.gametic {
                break;
            }
        }
        assert_eq!(s1.state.gametic, s2.state.gametic);
        // Player 1 opens broadcast chat, types "hi", and sends with Enter.
        for code in [b't', b'h', b'i', 13] {
            s1.on_platform_event(PlatformEvent::KeyDown(code));
        }
        s1.tick_tics(1);
        s2.tick_tics(1);
        assert!(!s1.ui.chat_open());
        assert_eq!(s1.ui.chat_lastmessage().to_ascii_uppercase(), "HI");
        let mut guard = 0usize;
        let mut heard_tink = false;
        while guard < 500 {
            s1.tick_tics(1);
            s2.tick_tics(1);
            for command in s2.state.sound.take_commands() {
                if matches!(
                    command,
                    doom_engine::sound::SoundCommand::Start { sfx_id, .. }
                        if sfx_id == doom_core::sounds::SFX_TINK
                ) {
                    heard_tink = true;
                }
            }
            if s2
                .ui
                .current_message()
                .is_some_and(|msg| msg.contains("Green: HI"))
            {
                break;
            }
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            guard += 1;
        }
        assert!(guard < 500, "chat message did not arrive");
        assert_eq!(s2.ui.current_message(), Some("Green: HI"));
        assert!(
            heard_tink,
            "chat display did not play sfx_tink on registered WAD"
        );
        assert!(!s2.ui.chat_open());
    }

    #[test]
    fn port_settings_actions_update_session_presentation_and_config() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let dir = temp_test_dir("portsettings");
        let cfg_path = dir.join("doomrc");
        let mut session = DoomSession::new(
            wads,
            mode,
            SessionSettings {
                start_map: Some("E1M1".into()),
                ..SessionSettings::default()
            },
        )
        .expect("session");
        session.tick_tics(2);
        session.render_frame();
        let trace = session.state.trace_hash();
        assert_eq!((session.frame.width, session.frame.height), (320, 200));
        let mut app = DoomApp::new(
            session,
            Config::default(),
            Some(cfg_path.clone()),
            FitMode::Fit,
            120,
            true,
            false,
        );

        app.session.apply_ui_action(UiAction::SetResolution {
            width: 800,
            height: 600,
        });
        assert_eq!(
            (
                app.session.target.width,
                app.session.target.height,
                app.session.frame.width,
                app.session.frame.height,
                app.session.ui.video_width,
                app.session.ui.video_height
            ),
            (800, 600, 800, 600, 800, 600)
        );
        app.session.render_frame();
        assert_eq!(app.session.frame.pixels.len(), 800 * 600);
        assert!(app.session.frame.pixels.iter().any(|&p| p != 0));
        assert_eq!(app.session.state.trace_hash(), trace);

        app.session
            .apply_ui_action(UiAction::SetAspect(AspectPolicy::Pillarbox43));
        assert_eq!(
            app.session.renderer.aspect_policy,
            AspectPolicy::Pillarbox43
        );
        assert!(app.session.ui.video_pillarbox);
        app.session.apply_ui_action(UiAction::SetFit(2));
        app.session.apply_ui_action(UiAction::SetFullscreen(true));
        app.session.apply_ui_action(UiAction::SetMaxFps(75));
        app.session
            .apply_ui_action(UiAction::SetInterpolation(false));
        app.session.apply_ui_action(UiAction::SetSoundChannels(5));
        app.session
            .apply_ui_action(UiAction::SetMouseCapture(false));
        app.session.apply_ui_action(UiAction::SetGamma(2));
        app.session.apply_ui_action(UiAction::SetRenderer(true));
        app.session.apply_ui_action(UiAction::SetFilter(3));
        app.session.apply_ui_action(UiAction::SetMouselook(true));
        app.session
            .apply_ui_action(UiAction::SetMouselookInvert(true));
        app.session
            .apply_ui_action(UiAction::SetMouselookSensitivity(7));
        app.session
            .apply_ui_action(UiAction::SetKeyBindings(doom_engine::ui::WASD_KEY_BINDINGS));
        app.sync_app_settings(None);
        assert_eq!(app.session.bindings().key_up, b'w');
        assert_eq!(app.session.bindings().key_down, b's');
        assert_eq!(app.session.bindings().key_strafeleft, b'a');
        assert_eq!(app.session.bindings().key_straferight, b'd');
        assert_eq!(
            app.session.ui.key_layout(),
            doom_engine::ui::KeyLayout::Wasd
        );
        assert_eq!(app.fit, FitMode::Stretch);
        assert_eq!(app.pacer.max_fps(), 75);
        assert!(!app.interpolate);
        assert!(!app.mouse_capture_allowed);
        assert_eq!(app.session.state.sound.num_channels, 5);
        assert_eq!(app.session.usegamma, 2);

        app.save_config(true);
        let saved = Config::load(&cfg_path).expect("saved config");
        assert_eq!((saved.screen_width, saved.screen_height), (800, 600));
        assert_eq!(saved.aspect, doom_platform::AspectMode::Pillarbox43);
        assert_eq!(saved.fit, FitMode::Stretch);
        assert_eq!(saved.max_fps, 75);
        assert!(!saved.interpolate);
        assert_eq!(saved.snd_channels, 5);
        assert_eq!(saved.usegamma, 2);
        assert!(!saved.capture_mouse);
        assert!(saved.fullscreen);
        assert_eq!(saved.renderer, RendererBackend::Gpu);
        assert_eq!(saved.filter, FilterMode::Scanlines);
        assert!(saved.mouselook);
        assert!(saved.mouselook_invert);
        assert_eq!(saved.mouselook_sensitivity, 7);
        assert!(app.session.mouselook);
        assert!(app.session.mouselook_invert);
        assert_eq!(app.session.mouselook_sensitivity, 7);
        assert_eq!(saved.bindings(), app.session.bindings().clone());
        assert_eq!(saved.key_up, b'w');
        assert_eq!(saved.key_down, b's');
        assert_eq!(saved.key_strafeleft, b'a');
        assert_eq!(saved.key_straferight, b'd');

        // Switching back to the classic parity target stays deterministic.
        app.session.apply_ui_action(UiAction::SetResolution {
            width: 320,
            height: 200,
        });
        app.session
            .apply_ui_action(UiAction::SetAspect(AspectPolicy::Widescreen));
        assert_eq!(
            (app.session.target.width, app.session.target.height),
            (320, 200)
        );
        assert!(!app.session.ui.video_pillarbox);
        app.session.render_frame();
        assert_eq!(
            (app.session.frame.width, app.session.frame.height),
            (320, 200)
        );
        assert_eq!(app.session.state.trace_hash(), trace);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn free_udp_port() -> u16 {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind ephemeral");
        socket.local_addr().expect("local addr").port()
    }

    fn net_options(
        consoleplayer: usize,
        ports: &[u16],
        port: u16,
        deathmatch: i32,
        timer_minutes: Option<u16>,
    ) -> NetOptions {
        let hosts = ports
            .iter()
            .copied()
            .filter(|_| true)
            .enumerate()
            .filter(|(idx, _)| *idx != consoleplayer)
            .map(|(_, p)| format!("127.0.0.1:{p}"))
            .collect();
        NetOptions {
            consoleplayer,
            hosts,
            port,
            ticdup: 1,
            extratic: false,
            deathmatch,
            timer_minutes,
        }
    }

    fn spawn_net_session(
        wads: WadDirectory,
        mode: GameMode,
        settings: SessionSettings,
    ) -> std::sync::mpsc::Receiver<Result<DoomSession, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = DoomSession::new(wads, mode, settings);
            let _ = tx.send(result);
        });
        rx
    }

    fn recv_net_session(
        rx: std::sync::mpsc::Receiver<Result<DoomSession, String>>,
    ) -> Result<DoomSession, String> {
        rx.recv_timeout(std::time::Duration::from_secs(15))
            .map_err(|e| format!("network session thread timed out: {e}"))?
    }

    #[test]
    fn loopback_two_player_deathmatch_timer_completes_level_consistently() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let p1 = free_udp_port();
        let p2 = free_udp_port();
        if p1 == p2 {
            return;
        }
        let ports = [p1, p2];
        let make_settings = |player: usize, port: u16| SessionSettings {
            target: RenderTarget::classic(),
            screenblocks: 11,
            start_map: Some("E1M1".into()),
            net: Some(net_options(player, &ports, port, 1, Some(1))),
            ..SessionSettings::default()
        };
        let rx1 = spawn_net_session(wads.clone(), mode, make_settings(0, p1));
        let rx2 = spawn_net_session(wads.clone(), mode, make_settings(1, p2));
        let mut s1 = recv_net_session(rx1).expect("player 1 session");
        let mut s2 = recv_net_session(rx2).expect("player 2 session");
        assert!(s1.is_netgame() && s2.is_netgame());
        assert_eq!(s1.state.console_player, 0);
        assert_eq!(s2.state.console_player, 1);
        assert!(s1.state.netgame && s2.state.netgame);
        assert_eq!(s1.state.deathmatch, 1);
        assert!(s1.state.player_in_game[0] && s1.state.player_in_game[1]);
        assert_eq!(
            s1.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M1")
        );
        // Both players spawn at deterministic random deathmatch starts.
        for s in [&s1, &s2] {
            assert!(s.state.players[0].mo.is_some());
            assert!(s.state.players[1].mo.is_some());
        }
        assert_eq!(
            s1.state.mobjs[s1.state.players[0].mo.unwrap().index()].x,
            s2.state.mobjs[s2.state.players[0].mo.unwrap().index()].x
        );

        let mut guard = 0usize;
        while guard < 120_000 {
            let done = s1.state.level.as_ref().is_some_and(|l| l.name == "E1M2")
                && s2.state.level.as_ref().is_some_and(|l| l.name == "E1M2")
                && s1.state.leveltime >= 35
                && s2.state.leveltime >= 35
                && s1.state.gametic == s2.state.gametic;
            if done {
                break;
            }
            s1.tick_tics(1);
            s2.tick_tics(1);
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            guard += 1;
        }
        assert!(guard < 120_000, "loopback sessions did not finish E1M1");
        assert_eq!(
            s1.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M2")
        );
        assert_eq!(
            s2.state.level.as_ref().map(|l| l.name.as_str()),
            Some("E1M2")
        );
        assert_eq!(s1.state.leveltime, s2.state.leveltime);
        assert_eq!(s1.state.gametic, s2.state.gametic);
        assert_eq!(s1.state.gameplay_hash(), s2.state.gameplay_hash());
        assert_eq!(s1.state.rng.prnd_index(), s2.state.rng.prnd_index());
        assert!(s1.state.player_in_game[0] && s1.state.player_in_game[1]);

        // Input from player 1 is broadcast and moves player 1 on both peers.
        if let Some(net) = s2.net.as_mut() {
            net.budget = 0;
        }
        if let Some(net) = s1.net.as_mut() {
            net.budget = 0;
        }
        let p0_before = s1.state.mobjs[s1.state.players[0].mo.unwrap().index()].x;
        let start_gametic = s1.state.gametic;
        s1.on_platform_event(PlatformEvent::KeyDown(KEY_UPARROW));
        let mut guard2 = 0usize;
        while guard2 < 500 {
            s1.tick_tics(1);
            s2.tick_tics(1);
            if guard2 == 12 {
                s1.on_platform_event(PlatformEvent::KeyUp(KEY_UPARROW));
            }
            if s1.state.gametic >= start_gametic + 12
                && s1.state.gametic == s2.state.gametic
                && s1.state.leveltime == s2.state.leveltime
            {
                break;
            }
            if guard2 % 8 == 0 {
                std::thread::yield_now();
            }
            guard2 += 1;
        }
        assert!(guard2 < 500, "network input tics stalled");
        let p0_after = s1.state.mobjs[s1.state.players[0].mo.unwrap().index()].x;
        assert_ne!(p0_before, p0_after, "broadcast input did not move player 1");
        assert_eq!(s1.state.gameplay_hash(), s2.state.gameplay_hash());

        // Clean disconnect: one peer sends EXIT, the other removes that player
        // and keeps running alone. Drop any leftover test pacing budget so
        // the exit event is processed without extra catch-up tics.
        if let Some(net) = s2.net.as_mut() {
            net.budget = 0;
        }
        s1.disconnect_network();
        for _ in 0..100 {
            s2.tick_tics(0);
            if !s2.state.player_in_game[0] {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!s2.state.player_in_game[0]);
        assert!(s2.state.player_in_game[1]);
        let cp = s2.state.console_player;
        let msg = s2
            .ui
            .current_message()
            .map(str::to_string)
            .or_else(|| s2.state.players[cp].message.clone());
        assert!(
            msg.as_deref()
                .is_some_and(|m| m.contains("Player 1 left the game")),
            "missing disconnect message, got {msg:?}"
        );
        let before = s2.state.leveltime;
        s2.tick_tics(1);
        for _ in 0..100 {
            s2.tick_tics(0);
            if s2.state.leveltime > before {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(s2.state.leveltime > before);
    }
    #[test]
    fn loopback_three_player_altdeath_stays_consistent_and_disconnects() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let mut ports = [0u16; 3];
        for slot in &mut ports {
            *slot = free_udp_port();
        }
        if ports[0] == ports[1] || ports[1] == ports[2] || ports[0] == ports[2] {
            return;
        }
        let make_settings = |player: usize| SessionSettings {
            target: RenderTarget::classic(),
            screenblocks: 11,
            start_map: Some("E1M1".into()),
            net: Some(net_options(player, &ports, ports[player], 2, Some(1))),
            ..SessionSettings::default()
        };
        let mut receivers = Vec::new();
        for player in 0..3 {
            receivers.push(spawn_net_session(wads.clone(), mode, make_settings(player)));
        }
        let mut sessions: Vec<DoomSession> = receivers
            .into_iter()
            .map(|rx| recv_net_session(rx).expect("peer session"))
            .collect();
        for (i, s) in sessions.iter().enumerate() {
            assert!(s.is_netgame());
            assert_eq!(s.state.console_player, i);
            assert_eq!(s.state.deathmatch, 2);
            assert_eq!(s.state.player_in_game.iter().filter(|&&on| on).count(), 3);
            assert!(s.state.players.iter().take(3).all(|p| p.mo.is_some()));
        }
        let mut guard = 0usize;
        while guard < 180_000 {
            let done = sessions.iter().all(|s| {
                s.state.level.as_ref().is_some_and(|l| l.name == "E1M2") && s.state.leveltime >= 20
            }) && sessions
                .iter()
                .all(|s| s.state.gametic == sessions[0].state.gametic);
            if done {
                break;
            }
            for s in &mut sessions {
                s.tick_tics(1);
            }
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            guard += 1;
        }
        assert!(guard < 180_000, "three-player game did not finish E1M1");
        let h = sessions[0].state.gameplay_hash();
        for s in &sessions {
            assert_eq!(s.state.gameplay_hash(), h);
            assert_eq!(s.state.leveltime, sessions[0].state.leveltime);
            assert_eq!(
                s.state.level.as_ref().map(|l| l.name.as_str()),
                Some("E1M2")
            );
        }
        // Player 2 leaves; both remaining peers remove them and keep running.
        sessions[1].disconnect_network();
        let (first, rest) = sessions.split_at_mut(1);
        let (middle, after) = rest.split_at_mut(1);
        let peer0 = &mut first[0];
        let peer2 = &mut after[0];
        let _ = &middle[0];
        if let Some(net) = peer0.net.as_mut() {
            net.budget = 0;
        }
        if let Some(net) = peer2.net.as_mut() {
            net.budget = 0;
        }
        for _ in 0..100 {
            peer0.tick_tics(0);
            peer2.tick_tics(0);
            if !peer0.state.player_in_game[1] && !peer2.state.player_in_game[1] {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!peer0.state.player_in_game[1]);
        assert!(!peer2.state.player_in_game[1]);
        assert!(peer0.state.player_in_game[0]);
        assert!(peer2.state.player_in_game[2]);
        let before = peer0.state.leveltime;
        peer0.tick_tics(1);
        peer2.tick_tics(1);
        for _ in 0..100 {
            peer0.tick_tics(0);
            peer2.tick_tics(0);
            if peer0.state.leveltime > before && peer0.state.leveltime == peer2.state.leveltime {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(peer0.state.leveltime > before);
        assert_eq!(peer0.state.leveltime, peer2.state.leveltime);
        assert_eq!(peer0.state.gameplay_hash(), peer2.state.gameplay_hash());
    }

    #[test]
    fn loopback_network_save_broadcast_writes_local_descriptions() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let p1 = free_udp_port();
        let p2 = free_udp_port();
        if p1 == p2 {
            return;
        }
        let ports = [p1, p2];
        let dir1 = temp_test_dir("netsave1");
        let dir2 = temp_test_dir("netsave2");
        let env1 = doom_platform::EnvContext {
            home: Some(dir1.clone()),
            cwd: Some(dir1.clone()),
            ..Default::default()
        };
        let env2 = doom_platform::EnvContext {
            home: Some(dir2.clone()),
            cwd: Some(dir2.clone()),
            ..Default::default()
        };
        let make_settings =
            |player: usize, port: u16, env: doom_platform::EnvContext| SessionSettings {
                target: RenderTarget::classic(),
                screenblocks: 11,
                start_map: Some("E1M1".into()),
                save_env: Some(env),
                net: Some(net_options(player, &ports, port, 1, None)),
                ..SessionSettings::default()
            };
        let rx1 = spawn_net_session(wads.clone(), mode, make_settings(0, p1, env1.clone()));
        let rx2 = spawn_net_session(wads.clone(), mode, make_settings(1, p2, env2.clone()));
        let mut s1 = recv_net_session(rx1).expect("player 1 session");
        let mut s2 = recv_net_session(rx2).expect("player 2 session");
        for guard in 0..500 {
            s1.tick_tics(1);
            s2.tick_tics(1);
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            if s1.state.gametic >= 2 && s1.state.gametic == s2.state.gametic {
                break;
            }
        }
        assert_eq!(s1.state.gametic, s2.state.gametic);

        // Initiating peer asks for a save; the BTS_SAVEGAME special button is
        // broadcast through the lockstep command stream and both peers write
        // their own local file on the following tic.
        s1.apply_ui_action(UiAction::SaveGame {
            slot: 2,
            description: "NET TEST".to_string(),
        });
        let path1 = doom_platform::save_slot_path(2, &env1);
        let path2 = doom_platform::save_slot_path(2, &env2);
        let mut guard = 0usize;
        while guard < 2000 {
            s1.tick_tics(1);
            s2.tick_tics(1);
            if path1.is_file() && path2.is_file() {
                break;
            }
            if guard % 8 == 0 {
                std::thread::yield_now();
            }
            guard += 1;
        }
        assert!(guard < 2000, "network save files were not written");
        let data1 = std::fs::read(&path1).expect("peer 1 save");
        let data2 = std::fs::read(&path2).expect("peer 2 save");
        let meta1 = load_save_meta(&data1).expect("peer 1 meta");
        let meta2 = load_save_meta(&data2).expect("peer 2 meta");
        assert_eq!(meta1.description, "NET TEST");
        assert_eq!(meta2.description, "NET GAME");
        assert_eq!(meta1.time, meta2.time);
        let resources = Resources::load(&wads).expect("resources");
        let loaded1 = GameState::load_save(&wads, resources, &data1).expect("load peer 1");
        let resources = Resources::load(&wads).expect("resources");
        let loaded2 = GameState::load_save(&wads, resources, &data2).expect("load peer 2");
        assert_eq!(loaded1.gameplay_hash(), loaded2.gameplay_hash());
        assert_eq!(loaded1.leveltime, loaded2.leveltime);
        assert!(loaded1.leveltime > 0);
        let _ = std::fs::remove_dir_all(&dir1);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn mouselook_is_opt_in_and_disabled_for_demos_and_recording() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("E1M1").is_none() {
            return;
        }
        let make = |mouselook: bool, invert: bool| {
            DoomSession::new(
                wads.clone(),
                mode,
                SessionSettings {
                    target: RenderTarget::classic(),
                    screenblocks: 11,
                    start_map: Some("E1M1".into()),
                    mouselook,
                    mouselook_invert: invert,
                    mouselook_sensitivity: 5,
                    ..SessionSettings::default()
                },
            )
            .expect("session")
        };

        // Default/off path: vertical mouse motion remains vanilla forward
        // movement and never changes pitch/camera or simulation fields.
        let mut vanilla = make(false, false);
        vanilla.tick_tics(1);
        vanilla.render_frame();
        let baseline = vanilla.frame.region_hash(0, 0, 320, 200);
        assert!(!vanilla.mouselook_active());
        vanilla.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 10 });
        vanilla.tick_tics(1);
        assert_eq!(vanilla.mouselook_pitch, 0);
        assert_eq!(vanilla.state.mouselook_slope, 0);
        assert!(vanilla.state.players[0].cmd.forward_move < 0);
        assert!(!vanilla.state.mouselook_active);

        // Opt-in path: Y looks down (negative pitch), no forward movement,
        // renderer uses pitch shear, and the simulation sees the slope.
        let mut look = make(true, false);
        look.tick_tics(1);
        look.render_frame();
        assert_eq!(
            look.frame.region_hash(0, 0, 320, 200),
            baseline,
            "pitch 0 must match the vanilla frame exactly"
        );
        assert!(look.mouselook_active());
        look.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 10 });
        look.tick_tics(1);
        assert!(look.mouselook_pitch < 0);
        assert_eq!(look.state.players[0].cmd.forward_move, 0);
        assert!(look.state.mouselook_active);
        assert!(look.state.mouselook_slope < 0);
        look.render_frame();
        let pitched = look.frame.region_hash(0, 0, 320, 200);
        assert_ne!(pitched, baseline, "mouselook pitch did not change view");

        // Turning it off resets pitch and restores the exact vanilla view.
        look.apply_ui_action(UiAction::SetMouselook(false));
        assert_eq!(look.mouselook_pitch, 0);
        assert_eq!(look.renderer.view_pitch(), 0);
        look.render_frame();
        assert_eq!(look.frame.region_hash(0, 0, 320, 200), baseline);

        // Invert-Y flips the sign.
        let mut invert = make(true, true);
        invert.tick_tics(1);
        invert.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 10 });
        invert.tick_tics(1);
        assert!(invert.mouselook_pitch > 0);
        assert!(invert.state.mouselook_slope > 0);

        // Pitch is clamped to +-MAX_LOOK_PITCH even under huge mouse motion.
        for _ in 0..100 {
            invert.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 100 });
        }
        invert.tick_tics(1);
        assert_eq!(invert.mouselook_pitch, doom_engine::maputl::MAX_LOOK_PITCH);

        // Demo playback automatically disables mouselook (vanilla demos).
        if wads.check_num_for_name("DEMO1").is_some() {
            let mut demo = DoomSession::new(
                wads.clone(),
                mode,
                SessionSettings {
                    screenblocks: 11,
                    play_demo: Some("DEMO1".into()),
                    mouselook: true,
                    mouselook_invert: true,
                    mouselook_sensitivity: 9,
                    ..SessionSettings::default()
                },
            )
            .expect("demo session");
            demo.tick_tics(1);
            assert!(!demo.mouselook_active());
            demo.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 20 });
            demo.tick_tics(1);
            assert_eq!(demo.mouselook_pitch, 0);
            assert!(!demo.state.mouselook_active);
            assert_eq!(demo.state.mouselook_slope, 0);
        }

        // Recording automatically disables mouselook too.
        let mut rec = make(true, false);
        rec.tick_tics(1);
        rec.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 10 });
        rec.tick_tics(1);
        assert!(rec.mouselook_pitch < 0);
        rec.start_recording("m8_mouselook_test_unused".into())
            .expect("start recording");
        assert!(!rec.mouselook_active());
        assert_eq!(rec.mouselook_pitch, 0);
        rec.render_frame();
        // No demo is finished/written; drop without stopping.
    }

    #[test]
    fn m8_opt_ins_do_not_affect_demo_trace_or_frames() {
        let Some((wads, mode)) = load_test_wad() else {
            return;
        };
        if wads.check_num_for_name("DEMO1").is_none() {
            return;
        }
        let run = |m8: bool| {
            let mut session = DoomSession::new(
                wads.clone(),
                mode,
                SessionSettings {
                    screenblocks: 11,
                    play_demo: Some("DEMO1".into()),
                    renderer: if m8 {
                        RendererBackend::Gpu
                    } else {
                        RendererBackend::Software
                    },
                    filter: if m8 {
                        FilterMode::Crt
                    } else {
                        FilterMode::Nearest
                    },
                    mouselook: m8,
                    mouselook_invert: m8,
                    mouselook_sensitivity: if m8 { 9 } else { 5 },
                    ..SessionSettings::default()
                },
            )
            .expect("demo session");
            assert_eq!(session.ui.video_renderer_gpu, m8);
            assert_eq!(session.ui.video_filter, i32::from(m8) * 2);
            assert_eq!(session.ui.mouselook, m8);
            assert!(!session.mouselook_active(), "demo must disable mouselook");
            // Even injected mouse motion must not produce pitch during demo.
            session.on_platform_event(PlatformEvent::MouseMove { dx: 0, dy: 25 });
            session.tick_tics(120);
            session.render_frame();
            assert!(!session.state.mouselook_active);
            assert_eq!(session.mouselook_pitch, 0);
            (
                session.state.trace_hash(),
                session.state.gameplay_hash(),
                session.state.rng.rnd_index(),
                session.frame.region_hash(0, 0, 320, 200),
            )
        };
        assert_eq!(run(false), run(true));
    }
}
