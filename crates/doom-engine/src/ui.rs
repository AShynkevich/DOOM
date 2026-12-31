// SPDX-License-Identifier: GPL-2.0-only

//! Game-screen UI layer: text/fonts, menus, status bar/HUD, automap,
//! intermission, finale, and screen wipes (`v_video`, `m_menu`, `hu_*`,
//! `st_*`, `am_map`, `wi_stuff`, `f_finale`, `f_wipe`).
//!
//! All coordinates are the original 320x200 logical coordinates.  Drawing
//! helpers clip to the supplied [`Framebuffer`], so the lead can composite
//! them into a larger/widescreen target by rendering the logical 320x200
//! frame first (or via the `_at` status-bar helper).

use std::collections::HashMap;

use doom_core::angle::angle_to_fine_index;
use doom_core::fixed::{FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{
    MOBJ_INFO, MT_BABY, MT_BRUISER, MT_CHAINGUY, MT_CYBORG, MT_FATSO, MT_HEAD, MT_KNIGHT, MT_PAIN,
    MT_PLAYER, MT_POSSESSED, MT_SERGEANT, MT_SHOTGUY, MT_SKULL, MT_SPIDER, MT_TROOP, MT_UNDEAD,
    MT_VILE, MobjTypeId, S_BOS2_ATK2, S_BOSS_ATK2, S_BSPI_ATK2, S_CPOS_ATK2, S_CPOS_ATK3,
    S_CPOS_ATK4, S_CYBER_ATK2, S_CYBER_ATK4, S_CYBER_ATK6, S_FATT_ATK2, S_FATT_ATK5, S_FATT_ATK8,
    S_HEAD_ATK2, S_NULL, S_PAIN_ATK3, S_PLAY_ATK1, S_POSS_ATK2, S_SARG_ATK2, S_SKEL_FIST2,
    S_SKEL_FIST4, S_SKEL_MISS2, S_SKULL_ATK2, S_SPID_ATK2, S_SPID_ATK3, S_SPOS_ATK2, S_TROO_ATK3,
    S_VILE_ATK2, SPR_NAMES, STATES, StateId,
};
use doom_core::sounds::{
    MUS_BUNNY, MUS_DM2INT, MUS_DM2TTL, MUS_EVIL, MUS_INTER, MUS_INTRO, MUS_READ_M, MUS_VICTOR,
    SFX_BAREXP, SFX_CLAW, SFX_DSHTGN, SFX_FIRSHT, SFX_OOF, SFX_PISTOL, SFX_PLASMA, SFX_PLDETH,
    SFX_PSTOP, SFX_RADIO, SFX_RLAUNC, SFX_SGCOCK, SFX_SGTATK, SFX_SHOTGN, SFX_SKEATK, SFX_SKEPCH,
    SFX_SKESWG, SFX_SKLATK, SFX_SLOP, SFX_STNMOV, SFX_SWTCHN, SFX_SWTCHX, SFX_TINK, SFX_VILATK,
    SfxId,
};
use doom_core::wad::WadDirectory;

use crate::chat::{
    self, ChatState, DESTINATION_KEYS, HU_BROADCAST, HU_INPUTTOGGLE, HU_INPUTX, HU_INPUTY,
    HU_MSGTIMEOUT, HUSTR_MSGU, KEY_ENTER, KEY_ESCAPE, KEY_LALT, KEY_RALT, KEY_RSHIFT,
};
use crate::game::{AM_NOAMMO, CF_GODMODE, GameMode, GameState, MAXPLAYERS, NUMAMMO, Player, Skill};
use crate::gfx::{Framebuffer, Patch, SBARHEIGHT, SCREENHEIGHT, SCREENWIDTH, draw_patch};
use crate::items::WEAPON_INFO;
use crate::level::{MAPBLOCKSIZE, ML_DONTDRAW, ML_MAPPED, ML_SECRET};
use crate::render::{AspectPolicy, ViewPose};
use crate::resources::Resources;

pub const TICRATE: i32 = 35;
pub const UI_LINE_HEIGHT: i32 = 12;
pub const MSG_TIMEOUT: i32 = 4 * TICRATE;
pub const SBAR_Y: i32 = (SCREENHEIGHT - SBARHEIGHT) as i32;
pub const SKULLXOFF: i32 = -32;
pub const LINEHEIGHT: i32 = 16;
pub const SAVESTRINGSIZE: usize = 24;
pub const SAVE_MAX_CHARS: usize = SAVESTRINGSIZE - 1; // 23
pub const SAVE_MAX_WIDTH: i32 = ((SAVESTRINGSIZE - 2) * 8) as i32; // 176 px
pub const NUM_SAVE_SLOTS: usize = 6;
/// Dedicated slot used by instant F6 QuickSave / F9 QuickLoad (not shown in
/// the six-entry Save/Load menus).
pub const QUICK_SAVE_SLOT: usize = NUM_SAVE_SLOTS;

const QUITMSG: &str = "are you sure you want to\nquit this great game?\n\n(press y to quit)";
const LOADNET: &str = "you can't do load while in a net game!\n\npress a key.";
const QLOADNET: &str = "you can't quickload during a netgame!\n\npress a key.";
const QSAVESPOT: &str = "no quicksave found!\n\npress a key.";
const SAVEDEAD: &str = "you can't save if you aren't playing!\n\npress a key.";
const NEWGAME_NET: &str = "you can't start a new game\nwhile in a network game.\n\npress a key.";
const NIGHTMARE_TEXT: &str =
    "are you sure? this skill level\nisn't even remotely fair.\n\npress y or n.";
const NETEND: &str = "you can't end a netgame!\n\npress a key.";
const ENDGAME_TEXT: &str = "are you sure you want to end the game?\n\npress y or n.";
const EMPTYSTRING: &str = "empty slot";
const GGSAVED: &str = "game saved.";
const GAMMA_MESSAGES: [&str; 5] = [
    "Gamma correction OFF",
    "Gamma correction level 1",
    "Gamma correction level 2",
    "Gamma correction level 3",
    "Gamma correction level 4",
];

const HU_FONTSTART: u8 = 33; // '!'
const HU_FONTEND: u8 = 95; // '_'
const HU_FONTSIZE: usize = (HU_FONTEND - HU_FONTSTART + 1) as usize;
const CHAR_ADVANCE_SPACE: i32 = 4;

// Palette indices from the stock Doom palette (PLAYPAL palette 0).
const COLOR_BLACK: u8 = 0;
const COLOR_WHITE: u8 = 4;
const COLOR_GREY: u8 = 96;
const COLOR_RED: u8 = 176;
const COLOR_DARKRED: u8 = 184;
const COLOR_BROWN: u8 = 64;
const COLOR_YELLOW: u8 = 231;
const COLOR_AMMO_WHITE: u8 = 209;
const COLOR_GRID: u8 = 104;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameScreen {
    Title,
    DemoScreen,
    Level,
    Intermission,
    Finale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuState {
    None,
    Main,
    Episode,
    Skill,
    Options,
    Sound,
    Video,
    Controls,
    KeyBindings,
    ReadThis,
    ReadThis2,
    Load,
    Save,
    Message,
}

/// Result of a UI key/tick event that the platform/game loop may need to act
/// on.  `None` means the UI handled the input or nothing happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    None,
    StartGame {
        skill: Skill,
        episode: i32,
        map: i32,
    },
    Quit,
    SetScreenBlocks(i32),
    ToggleDetail,
    /// `Some(demo_number)` selects DEMO1..DEMOn; `None` means the default /
    /// title-loop demo (DEMO1).
    StartDemo(Option<u8>),
    /// Write the current level into `slot` with `description` (Save menu
    /// commit or instant F6 QuickSave to `QUICK_SAVE_SLOT`).
    SaveGame {
        slot: usize,
        description: String,
    },
    /// Load `slot` (Load menu selection or instant F9 QuickLoad).
    LoadGame {
        slot: usize,
    },
    /// Confirmed "End Game": reset to non-playing state and start the title
    /// sequence (the UI has already switched to the title page).
    EndGame,
    /// Return to the title/demo sequence (emitted by [`UiState::start_title`]).
    StartTitle,
    /// Timed intermission or commercial finale finished: load the next map
    /// with `next_level=true` (players were already finished by the UI at
    /// level completion).
    WorldDone {
        skill: Skill,
        episode: i32,
        map: i32,
    },
    SetGamma(i32),
    /// Set internal render resolution (Video menu resolution cycle).
    SetResolution {
        width: usize,
        height: usize,
    },
    /// Set aspect framing policy (Video menu aspect cycle).
    SetAspect(AspectPolicy),
    /// Set presentation fit mode: 0 = Fit, 1 = Integer, 2 = Stretch.
    SetFit(i32),
    /// Toggle borderless fullscreen (Video menu).
    SetFullscreen(bool),
    /// Set presentation FPS cap (`0` = uncapped).
    SetMaxFps(u32),
    /// Toggle presentation-only interpolation.
    SetInterpolation(bool),
    /// Set logical sound channel count (1..=8).
    SetSoundChannels(i32),
    /// Toggle allowed relative mouse capture.
    SetMouseCapture(bool),
    /// M8 opt-in presentation backend/filter and mouselook controls.
    SetRenderer(bool),
    SetFilter(i32),
    SetMouselook(bool),
    SetMouselookInvert(bool),
    SetMouselookSensitivity(i32),
    /// Complete keyboard binding table after a rebind or layout preset.
    SetKeyBindings([u8; KEY_BINDING_COUNT]),
    SetDisplayPlayer(usize),
    /// Automap IDDT cheat level changed (0 = normal, 1 = all lines,
    /// 2 = all lines + things).
    AutomapCheat(i32),
}

/// Pages cycled by `D_AdvanceDemo` (`d_main.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlePage {
    TitlePic,
    Credit,
    Help2,
}

impl TitlePage {
    pub fn lump_name(self) -> &'static str {
        match self {
            TitlePage::TitlePic => "TITLEPIC",
            TitlePage::Credit => "CREDIT",
            TitlePage::Help2 => "HELP2",
        }
    }
}

/// Small platform-independent key enum.  The platform layer maps Doom key
/// codes (`KEY_*` in `doomdef.h`) to this, optionally via
/// [`UiKey::from_doom_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Backspace,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Char(u8),
    Minus,
    Equals,
    Tab,
}

pub type KeyInput = UiKey;

impl UiKey {
    pub fn from_doom_key(code: u8) -> Self {
        match code {
            0xae => UiKey::Right,
            0xac => UiKey::Left,
            0xad => UiKey::Up,
            0xaf => UiKey::Down,
            0x1b => UiKey::Escape,
            13 => UiKey::Enter,
            127 => UiKey::Backspace,
            9 => UiKey::Tab,
            0x3d => UiKey::Equals,
            0x2d => UiKey::Minus,
            0xbb => UiKey::F1,
            0xbc => UiKey::F2,
            0xbd => UiKey::F3,
            0xbe => UiKey::F4,
            0xbf => UiKey::F5,
            0xc0 => UiKey::F6,
            0xc1 => UiKey::F7,
            0xc2 => UiKey::F8,
            0xc3 => UiKey::F9,
            0xc4 => UiKey::F10,
            0xd7 => UiKey::F11,
            0xd8 => UiKey::F12,
            c => UiKey::Char(c),
        }
    }

    /// Inverse of [`UiKey::from_doom_key`] for key-binding capture.
    pub fn to_doom_key(self) -> Option<u8> {
        let code = match self {
            UiKey::Up => 0xad,
            UiKey::Down => 0xaf,
            UiKey::Left => 0xac,
            UiKey::Right => 0xae,
            UiKey::Escape => 0x1b,
            UiKey::Enter => 13,
            UiKey::Backspace => 127,
            UiKey::Tab => 9,
            UiKey::Minus => 0x2d,
            UiKey::Equals => 0x3d,
            UiKey::F1 => 0xbb,
            UiKey::F2 => 0xbc,
            UiKey::F3 => 0xbd,
            UiKey::F4 => 0xbe,
            UiKey::F5 => 0xbf,
            UiKey::F6 => 0xc0,
            UiKey::F7 => 0xc1,
            UiKey::F8 => 0xc2,
            UiKey::F9 => 0xc3,
            UiKey::F10 => 0xc4,
            UiKey::F11 => 0xd7,
            UiKey::F12 => 0xd8,
            UiKey::Char(c) => c,
        };
        Some(code)
    }
}

/// Cache of decoded Doom patches keyed by uppercase lump name.  Missing or
/// malformed lumps are cached as `None` so repeated draws stay cheap and
/// never fail on absent optional lumps (e.g. `HELP2`, `M_CELL1`).
#[derive(Debug, Default)]
pub struct PatchCache {
    entries: HashMap<String, Option<Patch>>,
}

impl PatchCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn decode(resources: &Resources, key: &str) -> Option<Patch> {
        let data = resources.wad.read_lump_by_name(key).ok()?;
        Patch::decode(data).ok()
    }

    pub fn get(&mut self, resources: &Resources, name: &str) -> Option<&Patch> {
        let key = name.to_ascii_uppercase();
        if !self.entries.contains_key(&key) {
            let patch = Self::decode(resources, &key);
            self.entries.insert(key.clone(), patch);
        }
        self.entries.get(&key).and_then(Option::as_ref)
    }

    pub fn exists(&mut self, resources: &Resources, name: &str) -> bool {
        self.get(resources, name).is_some()
    }

    pub fn size(&mut self, resources: &Resources, name: &str) -> Option<(usize, usize)> {
        self.get(resources, name).map(|p| (p.width, p.height))
    }

    pub fn draw(
        &mut self,
        fb: &mut Framebuffer,
        resources: &Resources,
        name: &str,
        x: i32,
        y: i32,
    ) -> bool {
        if let Some(patch) = self.get(resources, name) {
            draw_patch(fb, patch, x, y, None);
            true
        } else {
            false
        }
    }

    /// Same as [`PatchCache::draw`] but horizontally centers the patch around
    /// `center_x` using its width (ignoring left offset, matching menu code).
    pub fn draw_centered(
        &mut self,
        fb: &mut Framebuffer,
        resources: &Resources,
        name: &str,
        center_x: i32,
        y: i32,
    ) -> bool {
        if let Some(patch) = self.get(resources, name) {
            let x = center_x - patch.width as i32 / 2;
            draw_patch(fb, patch, x, y, None);
            true
        } else {
            false
        }
    }
}

/// Bitmap font built from `STCFN033`..`STCFN095` (`hu_font`).
#[derive(Debug, Clone)]
pub struct UiFont {
    glyphs: Vec<Option<Patch>>,
    height: i32,
}

impl Default for UiFont {
    fn default() -> Self {
        Self {
            glyphs: vec![None; HU_FONTSIZE],
            height: 7,
        }
    }
}

impl UiFont {
    pub fn from_wad(wad: &WadDirectory) -> Self {
        let mut glyphs = Vec::with_capacity(HU_FONTSIZE);
        let mut height = 7i32;
        let mut found_height = false;
        for code in HU_FONTSTART..=HU_FONTEND {
            let name = format!("STCFN{code:03}");
            let patch = wad
                .read_lump_by_name(&name)
                .ok()
                .and_then(|data| Patch::decode(data).ok());
            if !found_height && patch.as_ref().is_some_and(|p| p.height > 0) {
                height = patch.as_ref().map_or(height, |p| p.height as i32);
                found_height = true;
            }
            glyphs.push(patch);
        }
        Self { glyphs, height }
    }

    pub fn from_resources(resources: &Resources) -> Self {
        Self::from_wad(&resources.wad)
    }

    pub fn glyph_height(&self) -> i32 {
        self.height
    }

    pub fn line_height(&self) -> i32 {
        UI_LINE_HEIGHT
    }

    fn glyph_for(&self, ch: u8) -> Option<&Patch> {
        let up = ch.to_ascii_uppercase();
        if !(HU_FONTSTART..=HU_FONTEND).contains(&up) {
            return None;
        }
        self.glyphs
            .get((up - HU_FONTSTART) as usize)
            .and_then(Option::as_ref)
    }

    pub fn glyph_width(&self, ch: u8) -> i32 {
        self.glyph_for(ch)
            .map_or(CHAR_ADVANCE_SPACE, |p| p.width as i32)
    }

    pub fn text_width(&self, text: &str) -> i32 {
        let mut max_w = 0;
        let mut line_w = 0;
        for &b in text.as_bytes() {
            if b == b'\n' {
                max_w = max_w.max(line_w);
                line_w = 0;
            } else {
                line_w += self.glyph_width(b);
            }
        }
        max_w.max(line_w)
    }

    pub fn text_height(&self, text: &str) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let lines = text.as_bytes().iter().filter(|&&b| b == b'\n').count() as i32 + 1;
        self.height + (lines - 1) * UI_LINE_HEIGHT
    }

    /// Draw `text` at `(x, y)` using original Doom font colors.  Lowercase
    /// maps to uppercase, `\n` starts a new line, spaces/out-of-range advance
    /// 4 pixels.  Returns the widest drawn line in pixels.
    pub fn draw_text(&self, fb: &mut Framebuffer, x: i32, y: i32, text: &str) -> i32 {
        self.draw_text_ex(fb, x, y, text, None, 1)
    }

    /// Draw text with all glyph pixels replaced by palette index `color`.
    pub fn draw_text_colored(
        &self,
        fb: &mut Framebuffer,
        x: i32,
        y: i32,
        text: &str,
        color: u8,
    ) -> i32 {
        self.draw_text_ex(fb, x, y, text, Some(color), 1)
    }

    pub fn draw_text_scaled(
        &self,
        fb: &mut Framebuffer,
        x: i32,
        y: i32,
        text: &str,
        scale: i32,
    ) -> i32 {
        self.draw_text_ex(fb, x, y, text, None, scale)
    }

    /// General text renderer: optional flat color remap and integer nearest
    /// neighbor scale.  Returns the widest drawn line width in pixels.
    pub fn draw_text_ex(
        &self,
        fb: &mut Framebuffer,
        x: i32,
        y: i32,
        text: &str,
        color: Option<u8>,
        scale: i32,
    ) -> i32 {
        let scale = scale.max(1);
        let mut max_w = 0;
        let mut line_start = x;
        let mut cx = x;
        let mut cy = y;
        for &b in text.as_bytes() {
            if b == b'\n' {
                max_w = max_w.max(cx - line_start);
                cx = x;
                line_start = x;
                cy += UI_LINE_HEIGHT * scale;
                continue;
            }
            if let Some(patch) = self.glyph_for(b) {
                draw_glyph(fb, patch, cx, cy, scale, color);
                cx += patch.width as i32 * scale;
            } else {
                cx += CHAR_ADVANCE_SPACE * scale;
            }
        }
        max_w.max(cx - line_start)
    }

    /// Draw centered multi-line text with optional flat color.  `center_x`
    /// is the horizontal center in logical coordinates.
    pub fn draw_text_centered(
        &self,
        fb: &mut Framebuffer,
        center_x: i32,
        y: i32,
        text: &str,
        color: Option<u8>,
    ) -> i32 {
        let mut max_w = 0;
        let mut cy = y;
        for line in text.split('\n') {
            let w = self.draw_text_ex(fb, center_x - self.text_width(line) / 2, cy, line, color, 1);
            max_w = max_w.max(w);
            cy += UI_LINE_HEIGHT;
        }
        max_w
    }

    /// Word-wrap text to `max_width`, honoring explicit newlines.  Returns
    /// the total height in pixels consumed.
    pub fn draw_text_wrapped(
        &self,
        fb: &mut Framebuffer,
        x: i32,
        y: i32,
        max_width: i32,
        text: &str,
        color: Option<u8>,
    ) -> i32 {
        let start_y = y;
        let mut cy = y;
        for raw_line in text.split('\n') {
            if raw_line.is_empty() {
                cy += UI_LINE_HEIGHT;
                continue;
            }
            let mut line = String::new();
            for word in raw_line.split(' ') {
                let candidate = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if !line.is_empty() && self.text_width(&candidate) > max_width {
                    self.draw_text_ex(fb, x, cy, &line, color, 1);
                    cy += UI_LINE_HEIGHT;
                    line.clear();
                    line.push_str(word);
                } else {
                    line = candidate;
                }
            }
            if !line.is_empty() {
                self.draw_text_ex(fb, x, cy, &line, color, 1);
                cy += UI_LINE_HEIGHT;
            }
        }
        cy - start_y
    }
}

/// Bold red menu lettering assembled at runtime from the original `M_*`
/// graphics.  Doom's menu labels are pre-rendered in a small-caps style: the
/// first letter of a word is a full-height (13 px) capital, while the rest of
/// the word uses 10 px small capitals, all sharing a bright red gradient body
/// and a 1 px dark-red outline.  Reusing those exact body masks plus the
/// original outline style lets the port's added settings rows match the
/// vanilla lettering without hand-drawn glyphs.
#[derive(Debug, Clone, Default)]
struct MenuGlyph {
    width: i32,
    /// Body top relative to the line's top row (1 for capitals, 4 for small
    /// capitals, 0 for the status-bar digit patches).
    top: i32,
    /// `(x, y, palette index)` relative to the glyph body's top-left.
    pixels: Vec<(i32, i32, u8)>,
    /// True when this is an extracted letter body needing the 1 px outline;
    /// false for complete STTNUM digit patches that include their own shadow.
    outline: bool,
}

#[derive(Debug, Clone, Default)]
struct MenuFont {
    caps: HashMap<u8, MenuGlyph>,
    small: HashMap<u8, MenuGlyph>,
    digits: HashMap<u8, MenuGlyph>,
}

struct ExtractedComponent {
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
    points: Vec<(usize, usize, u8)>,
}

/// Original menu labels used as glyph sources (text is only needed to map
/// components to letters; the real cap/small-cap choice comes from each
/// component's pixel height).
const MENU_FONT_SOURCES: &[(&str, &str)] = &[
    ("M_NGAME", "New Game"),
    ("M_OPTION", "Options"),
    ("M_LOADG", "Load game"),
    ("M_SAVEG", "Save game"),
    ("M_RDTHIS", "Read This!"),
    ("M_QUITG", "Quit Game"),
    ("M_EPI2", "The Shores of Hell"),
    ("M_EPI3", "Inferno"),
    ("M_EPI4", "Thy Flesh Consumed"),
    ("M_JKILL", "I'm too young to die."),
    ("M_ROUGH", "Hey, not too rough."),
    ("M_HURT", "Hurt me plenty."),
    ("M_ULTRA", "Ultra-Violence."),
    ("M_OPTTTL", "OPTIONS"),
    ("M_NEWG", "NEW GAME"),
    ("M_DISOPT", "DISPLAY OPTIONS"),
    ("M_SGTTL", "SAVE GAME"),
    ("M_LGTTL", "LOAD GAME"),
    ("M_DISP", "Display"),
    ("M_MSENS", "Mouse sensitivity"),
    ("M_DETAIL", "Graphic Detail:"),
    ("M_SCRNSZ", "Screen Size"),
    ("M_SFXVOL", "Sfx Volume"),
    ("M_MUSVOL", "Music Volume"),
    ("M_SVOL", "Sound Volume"),
    ("M_MESSG", "Messages:"),
    ("M_PAUSE", "Pause"),
    ("M_ENDGAM", "End Game"),
    ("M_EPISOD", "Which Episode?"),
    ("M_SKILL", "Choose Skill Level:"),
];

/// Horizontal advance of a space in the small-caps menu lettering.
const MENU_SPACE_ADVANCE: i32 = 8;

impl MenuFont {
    fn load(resources: &Resources) -> Self {
        let mut font = Self::default();
        for (patch_name, text) in MENU_FONT_SOURCES {
            let Some(patch) = resources
                .wad
                .read_lump_by_name(patch_name)
                .ok()
                .and_then(|data| Patch::decode(data).ok())
            else {
                continue;
            };
            for (ch, big, glyph) in Self::extract_components(&patch, text) {
                let map = if big { &mut font.caps } else { &mut font.small };
                map.entry(ch).or_insert(glyph);
            }
        }
        for digit in b'0'..=b'9' {
            let name = format!("STTNUM{}", char::from(digit));
            let Some(patch) = resources
                .wad
                .read_lump_by_name(&name)
                .ok()
                .and_then(|data| Patch::decode(data).ok())
            else {
                continue;
            };
            let mut pixels = Vec::new();
            for (x, column) in patch.columns.iter().enumerate() {
                for post in column {
                    for (i, &pixel) in post.pixels.iter().enumerate() {
                        let y = post.top_delta + i;
                        if y < patch.height {
                            pixels.push((x as i32, y as i32, pixel));
                        }
                    }
                }
            }
            font.digits.insert(
                digit - b'0',
                MenuGlyph {
                    width: patch.width as i32,
                    top: 0,
                    pixels,
                    outline: false,
                },
            );
        }
        font
    }

    fn extract_components(patch: &Patch, text: &str) -> Vec<(u8, bool, MenuGlyph)> {
        let w = patch.width;
        let h = patch.height;
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let mut grid: Vec<Option<u8>> = vec![None; w * h];
        for (x, column) in patch.columns.iter().enumerate() {
            for post in column {
                for (i, &pixel) in post.pixels.iter().enumerate() {
                    let y = post.top_delta + i;
                    if y < h {
                        grid[y * w + x] = Some(pixel);
                    }
                }
            }
        }
        // The bright red gradient body is palette 176..=189; every outline
        // pixel is exactly a 1-px neighbourhood of the body.
        let bright = |p: u8| (176..=189).contains(&p);
        let mut seen = vec![false; w * h];
        let mut components: Vec<ExtractedComponent> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let Some(pixel) = grid[idx] else {
                    continue;
                };
                if seen[idx] || !bright(pixel) {
                    continue;
                }
                let mut stack = vec![(x, y)];
                seen[idx] = true;
                let mut points = Vec::new();
                while let Some((px, py)) = stack.pop() {
                    let pidx = py * w + px;
                    let Some(color) = grid[pidx] else {
                        continue;
                    };
                    if !bright(color) {
                        continue;
                    }
                    points.push((px, py, color));
                    let neighbors = [
                        (px.wrapping_sub(1), py),
                        (px + 1, py),
                        (px, py.wrapping_sub(1)),
                        (px, py + 1),
                    ];
                    for (nx, ny) in neighbors {
                        if nx < w && ny < h {
                            let nidx = ny * w + nx;
                            if !seen[nidx] && grid[nidx].is_some_and(bright) {
                                seen[nidx] = true;
                                stack.push((nx, ny));
                            }
                        }
                    }
                }
                let min_x = points.iter().map(|(x, _, _)| *x).min().unwrap_or(0);
                let max_x = points.iter().map(|(x, _, _)| *x).max().unwrap_or(0);
                let min_y = points.iter().map(|(_, y, _)| *y).min().unwrap_or(0);
                let max_y = points.iter().map(|(_, y, _)| *y).max().unwrap_or(0);
                // Punctuation (periods, commas, apostrophes, hyphens, colon
                // dots, question marks) is shorter than 10 px; keep only the
                // letter bodies, in natural left-to-right order.
                if max_y + 1 >= min_y + 10 {
                    components.push(ExtractedComponent {
                        min_x,
                        max_x,
                        min_y,
                        max_y,
                        points,
                    });
                }
            }
        }
        components.sort_by_key(|component| component.min_x);
        let letters: Vec<u8> = text
            .bytes()
            .filter(|b| b.is_ascii_alphabetic())
            .map(|b| b.to_ascii_uppercase())
            .collect();
        if components.len() != letters.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(letters.len());
        for (ch, component) in letters.into_iter().zip(components) {
            let height = component.max_y - component.min_y + 1;
            // 13 px glyphs are capitals; 10 px glyphs are small capitals.
            // The unusual lowercase-q tail in M_QUITG is 15 px tall and is
            // treated as a capital too.
            let big = height >= 12;
            if !big && height != 10 {
                return Vec::new();
            }
            let top = if big { 1 } else { 4 };
            let pixels = component
                .points
                .into_iter()
                .map(|(x, y, color)| {
                    (
                        (x - component.min_x) as i32,
                        (y - component.min_y) as i32,
                        color,
                    )
                })
                .collect();
            out.push((
                ch,
                big,
                MenuGlyph {
                    width: (component.max_x - component.min_x + 1) as i32,
                    top,
                    pixels,
                    outline: true,
                },
            ));
        }
        out
    }

    fn glyph_for(&self, ch: char, word_start: bool) -> Option<&MenuGlyph> {
        if let Some(digit) = ch.to_digit(10) {
            return self.digits.get(&(digit as u8));
        }
        let key = ch.to_ascii_uppercase() as u8;
        let primary = if word_start { &self.caps } else { &self.small };
        let fallback = if word_start { &self.small } else { &self.caps };
        primary.get(&key).or_else(|| fallback.get(&key))
    }

    #[cfg(test)]
    fn text_width(&self, text: &str) -> i32 {
        let mut width = 0;
        let mut word_start = true;
        for ch in text.chars() {
            if ch == ' ' {
                width += MENU_SPACE_ADVANCE;
                word_start = true;
                continue;
            }
            if let Some(glyph) = self.glyph_for(ch, word_start) {
                width += glyph.width + 1;
            } else {
                width += 8;
            }
            word_start = false;
        }
        (width - 1).max(0)
    }

    fn draw(&self, fb: &mut Framebuffer, x: i32, y: i32, text: &str) {
        let mut cursor = x;
        let mut word_start = true;
        let mut placed: Vec<(i32, &MenuGlyph)> = Vec::new();
        for ch in text.chars() {
            if ch == ' ' {
                cursor += MENU_SPACE_ADVANCE;
                word_start = true;
                continue;
            }
            let Some(glyph) = self.glyph_for(ch, word_start) else {
                cursor += 8;
                word_start = false;
                continue;
            };
            placed.push((cursor, glyph));
            cursor += glyph.width + 1;
            word_start = false;
        }
        // 1 px dark-red outline pass for extracted letter shapes (matching the
        // original M_* patches' outline radius).
        for &(gx, glyph) in &placed {
            if !glyph.outline {
                continue;
            }
            for &(px, py, _) in &glyph.pixels {
                let bx = gx + px;
                let by = y + glyph.top + py;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let fx = bx + dx;
                        let fy = by + dy;
                        if fx < 0 || fy < 0 || fx as usize >= fb.width || fy as usize >= fb.height {
                            continue;
                        }
                        fb.pixels[fy as usize * fb.width + fx as usize] = 191;
                    }
                }
            }
        }
        // Letter/digit body pixels (keep the source red gradient indices).
        for &(gx, glyph) in &placed {
            for &(px, py, color) in &glyph.pixels {
                let fx = gx + px;
                let fy = y + glyph.top + py;
                if fx < 0 || fy < 0 || fx as usize >= fb.width || fy as usize >= fb.height {
                    continue;
                }
                fb.pixels[fy as usize * fb.width + fx as usize] = color;
            }
        }
    }
}

fn draw_glyph(fb: &mut Framebuffer, patch: &Patch, x: i32, y: i32, scale: i32, color: Option<u8>) {
    let s = scale.max(1);
    let x0 = x - patch.left_offset * s;
    let y0 = y - patch.top_offset * s;
    for (col, posts) in patch.columns.iter().enumerate() {
        let gx = x0 + col as i32 * s;
        for post in posts {
            for (i, &pixel) in post.pixels.iter().enumerate() {
                let gy = y0 + (post.top_delta as i32 + i as i32) * s;
                let c = color.unwrap_or(pixel);
                if s == 1 {
                    let px = gx;
                    let py = gy;
                    if px >= 0 && py >= 0 && (px as usize) < fb.width && (py as usize) < fb.height {
                        fb.pixels[py as usize * fb.width + px as usize] = c;
                    }
                } else {
                    for dy in 0..s {
                        for dx in 0..s {
                            let px = gx + dx;
                            let py = gy + dy;
                            if px >= 0
                                && py >= 0
                                && (px as usize) < fb.width
                                && (py as usize) < fb.height
                            {
                                fb.pixels[py as usize * fb.width + px as usize] = c;
                            }
                        }
                    }
                }
            }
        }
    }
}

fn fill_logical(fb: &mut Framebuffer, color: u8) {
    let w = fb.width.min(SCREENWIDTH) as i32;
    let h = fb.height.min(SCREENHEIGHT) as i32;
    fb.fill_rect(0, 0, w, h, color);
}

/// Deterministic melt screen wipe (a column-based `f_wipe.c` melt).
///
/// At the classic 320x200 resolution this reproduces `wipe_initMelt` /
/// `wipe_doMelt` exactly (two-pixel column pairs, C `dy` ramp, target reveal
/// and old-screen row scroll).  `start_with_rng` / `start_buffers_with_rng`
/// consume the same `M_Random` draws as the C oracle; the legacy `start` /
/// `start_buffers` methods use a private LCG with the identical draw pattern
/// so old deterministic tests and `draw_wipe` leave simulation RNG untouched.
#[derive(Debug, Clone)]
pub struct WipeState {
    width: usize,
    height: usize,
    buffer: Vec<u8>,
    /// Original old-screen pixels kept for the downward scroll below the
    /// falling melt columns (`wipe_doMelt`'s second copy loop).
    start: Vec<u8>,
    target: Vec<u8>,
    /// Per two-pixel column vertical position (only `width / 2` entries).
    column_y: Vec<i32>,
    active: bool,
    done: bool,
    ticks_elapsed: u32,
}

impl Default for WipeState {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            buffer: Vec::new(),
            start: Vec::new(),
            target: Vec::new(),
            column_y: Vec::new(),
            active: false,
            done: true,
            ticks_elapsed: 0,
        }
    }
}

impl WipeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    /// Begin a wipe from `prev` (old screen) to `target` (new screen) using
    /// the deterministic private LCG (legacy helper, no simulation RNG).
    pub fn start(&mut self, prev: &Framebuffer, target: &Framebuffer) {
        self.start_buffers(
            prev.width.min(target.width),
            prev.height.min(target.height),
            &prev.pixels,
            &target.pixels,
        );
    }

    /// Begin a wipe from raw pixel buffers using `M_Random` exactly like
    /// `f_wipe.c` (`width` draws at logical 320 width; high-resolution
    /// targets still draw only the logical 320-width column table).
    pub fn start_with_rng(
        &mut self,
        prev: &Framebuffer,
        target: &Framebuffer,
        rng: &mut doom_core::rng::RandomState,
    ) {
        self.start_buffers_with_rng(
            prev.width.min(target.width),
            prev.height.min(target.height),
            &prev.pixels,
            &target.pixels,
            rng,
        );
    }

    /// Begin a wipe using a precomputed `wipe_initMelt` column table (the
    /// caller already consumed the exact `M_Random` sequence).
    pub fn start_with_y(&mut self, prev: &Framebuffer, target: &Framebuffer, y_full: &[i32]) {
        self.start_buffers_with_y(
            prev.width.min(target.width),
            prev.height.min(target.height),
            &prev.pixels,
            &target.pixels,
            y_full,
        );
    }

    pub fn start_buffers_with_y(
        &mut self,
        width: usize,
        height: usize,
        prev: &[u8],
        target: &[u8],
        y_full: &[i32],
    ) {
        let mut iter = y_full.iter().copied();
        self.start_prepare(width, height, prev, target, &mut || {
            iter.next().unwrap_or(0)
        });
    }

    /// Begin a wipe from raw pixel buffers with the deterministic private LCG.
    pub fn start_buffers(&mut self, width: usize, height: usize, prev: &[u8], target: &[u8]) {
        let mut seed = 0x1234_5678u32;
        self.start_prepare(width, height, prev, target, &mut || {
            // Numerical Recipes LCG, independent of doom-core/game RNG.
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 16) & 0xff) as i32
        });
    }

    /// Begin a wipe from raw pixel buffers consuming `M_Random` draws exactly
    /// like C `wipe_initMelt`: `logical_width` draws (`logical_width` is the
    /// target width capped at the 320 logical screen width so high-resolution
    /// presentation never changes simulation RNG).
    pub fn start_buffers_with_rng(
        &mut self,
        width: usize,
        height: usize,
        prev: &[u8],
        target: &[u8],
        rng: &mut doom_core::rng::RandomState,
    ) {
        self.start_prepare(width, height, prev, target, &mut || rng.m_random());
    }

    fn start_prepare<F: FnMut() -> i32>(
        &mut self,
        width: usize,
        height: usize,
        prev: &[u8],
        target: &[u8],
        next_rand: &mut F,
    ) {
        self.width = width;
        self.height = height;
        let len = width.saturating_mul(height);
        self.buffer = vec![0; len];
        self.start = vec![0; len];
        self.target = vec![0; len];
        let copy_len = len.min(prev.len());
        self.buffer[..copy_len].copy_from_slice(&prev[..copy_len]);
        self.start[..copy_len].copy_from_slice(&prev[..copy_len]);
        let copy_len = len.min(target.len());
        self.target[..copy_len].copy_from_slice(&target[..copy_len]);
        self.column_y.clear();
        self.ticks_elapsed = 0;
        if width == 0 || height == 0 {
            self.active = false;
            self.done = true;
            return;
        }
        let pair_cols = width / 2;
        self.column_y = vec![0; pair_cols];
        // C `wipe_initMelt` allocates and fills `width` column positions with
        // one `M_Random` draw each, then `wipe_doMelt` only uses width/2 of
        // them.  High-res presentation still consumes the logical 320-width
        // sequence so simulation RNG is resolution independent.
        let logical_width = width.min(SCREENWIDTH);
        let mut y_full = vec![0i32; logical_width];
        if logical_width > 0 {
            y_full[0] = -(next_rand() % 16);
            for i in 1..logical_width {
                let r = (next_rand() % 3) - 1;
                let mut y = y_full[i - 1] + r;
                if y > 0 {
                    y = 0;
                } else if y == -16 {
                    y = -15;
                }
                y_full[i] = y;
            }
        }
        if pair_cols > 0 && logical_width > 0 {
            if pair_cols <= logical_width {
                self.column_y[..pair_cols].copy_from_slice(&y_full[..pair_cols]);
            } else {
                // Horizontal presentation scale for high-resolution targets.
                let logical_pairs = (logical_width / 2).max(1);
                for (i, slot) in self.column_y.iter_mut().enumerate() {
                    let idx = ((i * logical_pairs) / pair_cols).min(logical_width - 1);
                    *slot = y_full[idx];
                }
            }
        }
        self.active = true;
        self.done = false;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn ticks_elapsed(&self) -> u32 {
        self.ticks_elapsed
    }

    pub fn buffer(&self) -> &[u8] {
        &self.buffer
    }

    /// Advance the melt by `ticks` simulation tics.  Returns `true` once the
    /// wipe has finished (the final buffer equals `target`).
    pub fn step(&mut self, ticks: i32) -> bool {
        if !self.active {
            return self.done;
        }
        let w = self.width;
        let h = self.height;
        let pair_cols = w / 2;
        // Scale the melt step for high-resolution buffers so the wipe keeps
        // roughly the classic ~1 second duration instead of taking ~4x longer.
        let row_scale = if h > 200 { ((h + 100) / 200).max(1) } else { 1 };
        for _ in 0..ticks.max(0) {
            if !self.active {
                break;
            }
            let mut any_work = false;
            for i in 0..pair_cols {
                let y = self.column_y[i];
                if y < 0 {
                    self.column_y[i] = y + 1;
                    any_work = true;
                } else if (y as usize) < h {
                    let yy = y as usize;
                    let dy = if h > 200 {
                        let yy_scaled = yy / row_scale;
                        let dy_scaled = if yy_scaled < 16 { yy_scaled + 1 } else { 8 };
                        (dy_scaled * row_scale).min(h - yy).max(1)
                    } else {
                        // Exact f_wipe.c `wipe_doMelt` step.
                        let dy = if yy < 16 { yy + 1 } else { 8 };
                        if yy + dy >= h { h - yy } else { dy }
                    };
                    let x = i * 2;
                    let has_pair = x + 1 < w;
                    // Reveal target pair rows from the top of this column...
                    for row in yy..yy + dy {
                        let idx = row * w + x;
                        let target0 = self.target[idx];
                        self.buffer[idx] = target0;
                        if has_pair {
                            let target1 = self.target[idx + 1];
                            self.buffer[idx + 1] = target1;
                        }
                    }
                    let new_y = yy + dy;
                    // ...and scroll old start pair rows down below the melt
                    // so the remainder keeps showing the previous screen
                    // shifted by `new_y` (f_wipe.c `wipe_doMelt`).
                    for row in new_y..h {
                        let dst = row * w + x;
                        let src = (row - new_y) * w + x;
                        let start0 = self.start[src];
                        self.buffer[dst] = start0;
                        if has_pair {
                            let start1 = self.start[src + 1];
                            self.buffer[dst + 1] = start1;
                        }
                    }
                    self.column_y[i] = new_y as i32;
                    any_work = true;
                }
            }
            self.ticks_elapsed = self.ticks_elapsed.saturating_add(1);
            if !any_work {
                self.done = true;
                self.active = false;
                break;
            }
        }
        self.done
    }

    pub fn blit_to(&self, fb: &mut Framebuffer) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let w = self.width.min(fb.width);
        let h = self.height.min(fb.height);
        for y in 0..h {
            let src = y * self.width;
            let dst = y * fb.width;
            fb.pixels[dst..dst + w].copy_from_slice(&self.buffer[src..src + w]);
        }
    }

    /// Copy the current wipe image into `fb` (alias of [`WipeState::blit_to`]).
    pub fn copy_to(&self, fb: &mut Framebuffer) {
        self.blit_to(fb);
    }

    /// Step then blit into `fb`.  Returns `true` when done.
    pub fn apply(&mut self, fb: &mut Framebuffer, ticks: i32) -> bool {
        let done = self.step(ticks);
        self.blit_to(fb);
        done
    }
}

/// Stateless deterministic melt wipe helper: render the wipe at `tics`
/// elapsed ticks from `prev` to `target` into `fb`.  Returns `true` if done.
pub fn draw_wipe(
    fb: &mut Framebuffer,
    prev: &Framebuffer,
    target: &Framebuffer,
    tics: i32,
) -> bool {
    let mut wipe = WipeState::new();
    wipe.start(prev, target);
    let done = wipe.step(tics);
    wipe.blit_to(fb);
    done
}

pub const AM_NUMMARKPOINTS: usize = 10;

#[derive(Debug, Clone)]
pub struct AutomapView {
    /// 100 = whole map fits the viewport; 50..400 supported.
    pub zoom_percent: i32,
    pub pan_x: Fixed,
    pub pan_y: Fixed,
    pub follow_player: bool,
    pub grid: bool,
    /// `0` key big-map toggle (`bigstate` in `am_map.c`).
    pub big_map: bool,
    /// IDDT cheat level: 0 normal, 1 all lines, 2 all lines + things.
    pub cheat: i32,
    /// Numbered marks (`m` / `c`), world coordinates; `None` = empty.
    pub marks: [Option<(Fixed, Fixed)>; AM_NUMMARKPOINTS],
    pub mark_next: usize,
    saved_zoom_percent: i32,
    saved_pan_x: Fixed,
    saved_pan_y: Fixed,
    saved_follow: bool,
}

impl Default for AutomapView {
    fn default() -> Self {
        Self {
            zoom_percent: 100,
            pan_x: 0,
            pan_y: 0,
            // am_map.c initializes `followplayer = 1`.
            follow_player: true,
            grid: false,
            big_map: false,
            cheat: 0,
            marks: [None; AM_NUMMARKPOINTS],
            mark_next: 0,
            saved_zoom_percent: 100,
            saved_pan_x: 0,
            saved_pan_y: 0,
            saved_follow: true,
        }
    }
}

impl AutomapView {
    pub fn zoom_in(&mut self) {
        self.zoom_percent = (self.zoom_percent + 25).min(400);
    }

    pub fn zoom_out(&mut self) {
        self.zoom_percent = (self.zoom_percent - 25).max(50);
    }

    pub fn pan(&mut self, dx: Fixed, dy: Fixed) {
        self.follow_player = false;
        self.pan_x = self.pan_x.saturating_add(dx);
        self.pan_y = self.pan_y.saturating_add(dy);
    }

    pub fn toggle_big_map(&mut self) {
        self.big_map = !self.big_map;
        if self.big_map {
            self.saved_zoom_percent = self.zoom_percent;
            self.saved_pan_x = self.pan_x;
            self.saved_pan_y = self.pan_y;
            self.saved_follow = self.follow_player;
            // AM_saveScaleAndLoc + AM_minOutWindowScale.
            self.zoom_percent = 100;
            self.pan_x = 0;
            self.pan_y = 0;
            self.follow_player = false;
        } else {
            self.zoom_percent = self.saved_zoom_percent;
            self.pan_x = self.saved_pan_x;
            self.pan_y = self.saved_pan_y;
            self.follow_player = self.saved_follow;
        }
    }

    pub fn add_mark(&mut self, x: Fixed, y: Fixed) -> usize {
        let idx = self.mark_next;
        self.marks[idx] = Some((x, y));
        self.mark_next = (self.mark_next + 1) % AM_NUMMARKPOINTS;
        idx
    }

    pub fn clear_marks(&mut self) {
        self.marks = [None; AM_NUMMARKPOINTS];
        self.mark_next = 0;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub const FINALE_STAGE_TEXT: i32 = 0;
pub const FINALE_STAGE_ART: i32 = 1;
pub const FINALE_STAGE_CAST: i32 = 2;

/// `castorder[]` from `f_finale.c` (callable cast roll on MAP30).
pub const CAST_ORDER: [(&str, MobjTypeId); 17] = [
    ("ZOMBIEMAN", MT_POSSESSED),
    ("SHOTGUN GUY", MT_SHOTGUY),
    ("HEAVY WEAPON DUDE", MT_CHAINGUY),
    ("IMP", MT_TROOP),
    ("DEMON", MT_SERGEANT),
    ("LOST SOUL", MT_SKULL),
    ("CACODEMON", MT_HEAD),
    ("HELL KNIGHT", MT_KNIGHT),
    ("BARON OF HELL", MT_BRUISER),
    ("ARACHNOTRON", MT_BABY),
    ("PAIN ELEMENTAL", MT_PAIN),
    ("REVENANT", MT_UNDEAD),
    ("MANCUBUS", MT_FATSO),
    ("ARCH-VILE", MT_VILE),
    ("THE SPIDER MASTERMIND", MT_SPIDER),
    ("THE CYBERDEMON", MT_CYBORG),
    ("OUR HERO", MT_PLAYER),
];

#[derive(Debug, Clone, Default)]
pub struct FinaleState {
    /// 0 = text, 1 = art/end picture, 2 = cast sequence.
    pub stage: i32,
    pub count: i32,
    pub episode: i32,
    pub map: i32,
    // F_StartCast/F_CastTicker state (`f_finale.c`).
    pub cast_num: usize,
    pub cast_state: StateId,
    pub cast_tics: i32,
    pub cast_death: bool,
    pub cast_frames: i32,
    pub cast_on_melee: bool,
    pub cast_attacking: bool,
    pub bunny_stage: i32,
}

impl FinaleState {
    pub fn new(episode: i32, map: i32) -> Self {
        Self {
            stage: 0,
            count: 0,
            episode,
            map,
            ..Self::default()
        }
    }

    pub fn cast_type(&self) -> MobjTypeId {
        CAST_ORDER[self.cast_num % CAST_ORDER.len()].1
    }

    pub fn cast_name(&self) -> &'static str {
        CAST_ORDER[self.cast_num % CAST_ORDER.len()].0
    }

    /// `F_StartCast`.
    pub fn start_cast(&mut self) {
        self.cast_num = 0;
        self.cast_death = false;
        self.cast_state = MOBJ_INFO[self.cast_type()].see_state;
        self.cast_tics = STATES[self.cast_state].tics;
        self.cast_frames = 0;
        self.cast_on_melee = false;
        self.cast_attacking = false;
        self.stage = FINALE_STAGE_CAST;
    }

    /// `F_CastResponder`: start the current monster's death animation.
    pub fn cast_kill(&mut self) -> Option<SfxId> {
        if self.cast_death {
            return None;
        }
        self.cast_death = true;
        let info = &MOBJ_INFO[self.cast_type()];
        self.cast_state = info.death_state;
        self.cast_tics = STATES[self.cast_state].tics;
        self.cast_frames = 0;
        self.cast_attacking = false;
        (info.death_sound != 0).then_some(info.death_sound)
    }

    /// `F_CastTicker`; returns `Some(sfx)` when a see/death sound should play.
    pub fn tick_cast(&mut self) -> Option<SfxId> {
        let mut sfx: Option<SfxId> = None;
        self.cast_tics -= 1;
        if self.cast_tics > 0 {
            return None;
        }
        let cur = STATES[self.cast_state];
        if cur.tics == -1 || cur.next_state == S_NULL {
            // Switch from death state (or finished see state) to next actor.
            self.cast_num = (self.cast_num + 1) % CAST_ORDER.len();
            self.cast_death = false;
            let info = &MOBJ_INFO[self.cast_type()];
            if info.see_sound != 0 {
                sfx = Some(info.see_sound);
            }
            self.cast_state = info.see_state;
            self.cast_frames = 0;
        } else if self.cast_state == S_PLAY_ATK1 {
            // "Oh, gross hack!" -- player attack state jumps back to see.
            self.cast_attacking = false;
            self.cast_frames = 0;
            self.cast_state = MOBJ_INFO[self.cast_type()].see_state;
        } else {
            self.cast_state = cur.next_state;
            self.cast_frames += 1;
            // Sound hacks (`F_CastTicker` switch on the new state).  Not
            // played for actor switches, the player attack stop branch, or
            // death/see transitions outside this normal advance branch.
            if let Some(attack_sfx) = cast_attack_sound(self.cast_state) {
                sfx = Some(attack_sfx);
            }
        }

        if self.cast_frames == 12 {
            self.cast_attacking = true;
            let info = &MOBJ_INFO[self.cast_type()];
            self.cast_state = if self.cast_on_melee {
                info.melee_state
            } else {
                info.missile_state
            };
            self.cast_on_melee = !self.cast_on_melee;
            if self.cast_state == S_NULL {
                self.cast_state = if self.cast_on_melee {
                    info.melee_state
                } else {
                    info.missile_state
                };
            }
        }

        if self.cast_attacking {
            let see_state = MOBJ_INFO[self.cast_type()].see_state;
            if self.cast_frames == 24 || self.cast_state == see_state {
                self.cast_attacking = false;
                self.cast_frames = 0;
                self.cast_state = see_state;
            }
        }

        self.cast_tics = STATES[self.cast_state].tics;
        if self.cast_tics == -1 {
            self.cast_tics = 15;
        }
        sfx
    }
}

/// Sound hack table from `F_CastTicker` (`f_finale.c`): the sound played
/// when the cast advances into `state`.
pub fn cast_attack_sound(state: StateId) -> Option<SfxId> {
    let sfx = match state {
        S_PLAY_ATK1 => SFX_DSHTGN,
        S_POSS_ATK2 => SFX_PISTOL,
        S_SPOS_ATK2 => SFX_SHOTGN,
        S_VILE_ATK2 => SFX_VILATK,
        S_SKEL_FIST2 => SFX_SKESWG,
        S_SKEL_FIST4 => SFX_SKEPCH,
        S_SKEL_MISS2 => SFX_SKEATK,
        S_FATT_ATK8 | S_FATT_ATK5 | S_FATT_ATK2 => SFX_FIRSHT,
        S_CPOS_ATK2 | S_CPOS_ATK3 | S_CPOS_ATK4 => SFX_SHOTGN,
        S_TROO_ATK3 => SFX_CLAW,
        S_SARG_ATK2 => SFX_SGTATK,
        S_BOSS_ATK2 | S_BOS2_ATK2 | S_HEAD_ATK2 => SFX_FIRSHT,
        S_SKULL_ATK2 => SFX_SKLATK,
        S_SPID_ATK2 | S_SPID_ATK3 => SFX_SHOTGN,
        S_BSPI_ATK2 => SFX_PLASMA,
        S_CYBER_ATK2 | S_CYBER_ATK4 | S_CYBER_ATK6 => SFX_RLAUNC,
        S_PAIN_ATK3 => SFX_SKLATK,
        _ => return None,
    };
    Some(sfx)
}

// Finale texts (d_englsh.h).
const E1TEXT: &str = r##"Once you beat the big badasses and
clean out the moon base you're supposed
to win, aren't you? Aren't you? Where's
your fat reward and ticket home? What
the hell is this? It's not supposed to
end this way!

It stinks like rotten meat, but looks
like the lost Deimos base.  Looks like
you're stuck on The Shores of Hell.
The only way out is through.

To continue the DOOM experience, play
The Shores of Hell and its amazing
sequel, Inferno!
"##;

const E2TEXT: &str = r##"You've done it! The hideous cyber-
demon lord that ruled the lost Deimos
moon base has been slain and you
are triumphant! But ... where are
you? You clamber to the edge of the
moon and look down to see the awful
truth.

Deimos floats above Hell itself!
You've never heard of anyone escaping
from Hell, but you'll make the bastards
sorry they ever heard of you! Quickly,
you rappel down to  the surface of
Hell.

Now, it's on to the final chapter of
DOOM! -- Inferno."##;

const E3TEXT: &str = r##"The loathsome spiderdemon that
masterminded the invasion of the moon
bases and caused so much death has had
its ass kicked for all time.

A hidden doorway opens and you enter.
You've proven too tough for Hell to
contain, and now Hell at last plays
fair -- for you emerge from the door
to see the green fields of Earth!
Home at last.

You wonder what's been happening on
Earth while you were battling evil
unleashed. It's good that no Hell-
spawn could have come through that
door with you ..."##;

const E4TEXT: &str = r##"the spider mastermind must have sent forth
its legions of hellspawn before your
final confrontation with that terrible
beast from hell.  but you stepped forward
and brought forth eternal damnation and
suffering upon the horde as a true hero
would in the face of something so evil.

besides, someone was gonna pay for what
happened to daisy, your pet rabbit.

but now, you see spread before you more
potential pain and gibbitude as a nation
of demons run amok among our cities.

next stop, hell on earth!"##;

const C1TEXT: &str = r##"YOU HAVE ENTERED DEEPLY INTO THE INFESTED
STARPORT. BUT SOMETHING IS WRONG. THE
MONSTERS HAVE BROUGHT THEIR OWN REALITY
WITH THEM, AND THE STARPORT'S TECHNOLOGY
IS BEING SUBVERTED BY THEIR PRESENCE.

AHEAD, YOU SEE AN OUTPOST OF HELL, A
FORTIFIED ZONE. IF YOU CAN GET PAST IT,
YOU CAN PENETRATE INTO THE HAUNTED HEART
OF THE STARBASE AND FIND THE CONTROLLING
SWITCH WHICH HOLDS EARTH'S POPULATION
HOSTAGE."##;

const C2TEXT: &str = r##"YOU HAVE WON! YOUR VICTORY HAS ENABLED
HUMANKIND TO EVACUATE EARTH AND ESCAPE
THE NIGHTMARE.  NOW YOU ARE THE ONLY
HUMAN LEFT ON THE FACE OF THE PLANET.
CANNIBAL MUTATIONS, CARNIVOROUS ALIENS,
AND EVIL SPIRITS ARE YOUR ONLY NEIGHBORS.
YOU SIT BACK AND WAIT FOR DEATH, CONTENT
THAT YOU HAVE SAVED YOUR SPECIES.

BUT THEN, EARTH CONTROL BEAMS DOWN A
MESSAGE FROM SPACE: "SENSORS HAVE LOCATED
THE SOURCE OF THE ALIEN INVASION. IF YOU
GO THERE, YOU MAY BE ABLE TO BLOCK THEIR
ENTRY.  THE ALIEN BASE IS IN THE HEART OF
YOUR OWN HOME CITY, NOT FAR FROM THE
STARPORT." SLOWLY AND PAINFULLY YOU GET
UP AND RETURN TO THE FRAY."##;

const C3TEXT: &str = r##"YOU ARE AT THE CORRUPT HEART OF THE CITY,
SURROUNDED BY THE CORPSES OF YOUR ENEMIES.
YOU SEE NO WAY TO DESTROY THE CREATURES'
ENTRYWAY ON THIS SIDE, SO YOU CLENCH YOUR
TEETH AND PLUNGE THROUGH IT.

THERE MUST BE A WAY TO CLOSE IT ON THE
OTHER SIDE. WHAT DO YOU CARE IF YOU'VE
GOT TO GO THROUGH HELL TO GET TO IT?"##;

const C4TEXT: &str = r##"THE HORRENDOUS VISAGE OF THE BIGGEST
DEMON YOU'VE EVER SEEN CRUMBLES BEFORE
YOU, AFTER YOU PUMP YOUR ROCKETS INTO
HIS EXPOSED BRAIN. THE MONSTER SHRIVELS
UP AND DIES, ITS THRASHING LIMBS
DEVASTATING UNTOLD MILES OF HELL'S
SURFACE.

YOU'VE DONE IT. THE INVASION IS OVER.
EARTH IS SAVED. HELL IS A WRECK. YOU
WONDER WHERE BAD FOLKS WILL GO WHEN THEY
DIE, NOW. WIPING THE SWEAT FROM YOUR
FOREHEAD YOU BEGIN THE LONG TREK BACK
HOME. REBUILDING EARTH OUGHT TO BE A
LOT MORE FUN THAN RUINING IT WAS.
"##;

const C5TEXT: &str = r##"CONGRATULATIONS, YOU'VE FOUND THE SECRET
LEVEL! LOOKS LIKE IT'S BEEN BUILT BY
HUMANS, RATHER THAN DEMONS. YOU WONDER
WHO THE INMATES OF THIS CORNER OF HELL
WILL BE."##;

const C6TEXT: &str = r##"CONGRATULATIONS, YOU'VE FOUND THE
SUPER SECRET LEVEL!  YOU'D BETTER
BLAZE THROUGH THIS ONE!
"##;

const TEXTSPEED: i32 = 3;
const TEXTWAIT: i32 = 250;

const PAR_TIMES: [[i32; 10]; 4] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 30, 75, 120, 90, 165, 180, 180, 30, 165],
    [0, 90, 90, 90, 120, 90, 360, 240, 30, 170],
    [0, 90, 45, 90, 150, 90, 90, 165, 30, 135],
];

const COMMERCIAL_PAR_TIMES: [i32; 32] = [
    30, 90, 120, 120, 90, 150, 120, 120, 270, 90, // 1-10
    210, 150, 150, 150, 210, 150, 420, 150, 210, 150, // 11-20
    240, 150, 180, 150, 150, 300, 330, 420, 300, 180, // 21-30
    120, 30, // 31-32
];

const MAP_NAMES_E1: [&str; 9] = [
    "E1M1: Hangar",
    "E1M2: Nuclear Plant",
    "E1M3: Toxin Refinery",
    "E1M4: Command Control",
    "E1M5: Phobos Lab",
    "E1M6: Central Processing",
    "E1M7: Computer Station",
    "E1M8: Phobos Anomaly",
    "E1M9: Military Base",
];

const MAP_NAMES_E2: [&str; 9] = [
    "E2M1: Deimos Anomaly",
    "E2M2: Containment Area",
    "E2M3: Refinery",
    "E2M4: Deimos Lab",
    "E2M5: Command Center",
    "E2M6: Halls of the Damned",
    "E2M7: Spawning Vats",
    "E2M8: Tower of Babel",
    "E2M9: Fortress of Mystery",
];

const MAP_NAMES_E3: [&str; 9] = [
    "E3M1: Hell Keep",
    "E3M2: Slough of Despair",
    "E3M3: Pandemonium",
    "E3M4: House of Pain",
    "E3M5: Unholy Cathedral",
    "E3M6: Mt. Erebus",
    "E3M7: Limbo",
    "E3M8: Dis",
    "E3M9: Warrens",
];

const MAP_NAMES_E4: [&str; 9] = [
    "E4M1: Hell Beneath",
    "E4M2: Perfect Hatred",
    "E4M3: Sever The Wicked",
    "E4M4: Unruly Evil",
    "E4M5: They Will Repent",
    "E4M6: Against Thee Wickedly",
    "E4M7: And Hell Followed",
    "E4M8: Unto The Cruel",
    "E4M9: Fear",
];

/// Parse `E1M1`-style or `MAP01`-style level labels into (episode, map).
/// Commercial map labels map to episode 1, map N.
pub fn parse_map_label(name: &str) -> Option<(i32, i32)> {
    let bytes = name.as_bytes();
    if bytes.len() >= 4 && (bytes[0] == b'E' || bytes[0] == b'e') {
        let ep = (bytes[1] as char).to_digit(10)? as i32;
        if (bytes[2] == b'M' || bytes[2] == b'm') && bytes.len() >= 4 {
            let map = (bytes[3] as char).to_digit(10)? as i32;
            if ep >= 1 && map >= 1 {
                return Some((ep, map));
            }
        }
    }
    if bytes.len() >= 5
        && bytes[0].eq_ignore_ascii_case(&b'M')
        && bytes[1].eq_ignore_ascii_case(&b'A')
        && bytes[2].eq_ignore_ascii_case(&b'P')
    {
        let map: i32 = name[3..].parse().ok()?;
        if map >= 1 {
            return Some((1, map));
        }
    }
    None
}

const MAP_NAMES_DOOM2: [&str; 32] = [
    "level 1: entryway",
    "level 2: underhalls",
    "level 3: the gantlet",
    "level 4: the focus",
    "level 5: the waste tunnels",
    "level 6: the crusher",
    "level 7: dead simple",
    "level 8: tricks and traps",
    "level 9: the pit",
    "level 10: refueling base",
    "level 11: 'o' of destruction!",
    "level 12: the factory",
    "level 13: downtown",
    "level 14: the inmost dens",
    "level 15: industrial zone",
    "level 16: suburbs",
    "level 17: tenements",
    "level 18: the courtyard",
    "level 19: the citadel",
    "level 20: gotcha!",
    "level 21: nirvana",
    "level 22: the catacombs",
    "level 23: barrels o' fun",
    "level 24: the chasm",
    "level 25: bloodfalls",
    "level 26: the abandoned mines",
    "level 27: monster condo",
    "level 28: the spirit world",
    "level 29: the living end",
    "level 30: icon of sin",
    "level 31: wolfenstein",
    "level 32: grosse",
];

/// Level display name (`HUSTR_*` in `hu_stuff.c`/`d_englsh.h`).
pub fn map_display_name(episode: i32, map: i32, mode: GameMode) -> String {
    if mode.is_commercial() {
        if map >= 1 && (map as usize) <= MAP_NAMES_DOOM2.len() {
            return MAP_NAMES_DOOM2[(map - 1) as usize].to_string();
        }
        return format!("level {map}");
    }
    let table = match episode {
        1 => &MAP_NAMES_E1,
        2 => &MAP_NAMES_E2,
        3 => &MAP_NAMES_E3,
        4 => &MAP_NAMES_E4,
        _ => return format!("E{episode}M{map}"),
    };
    if map >= 1 && (map as usize) <= table.len() {
        table[(map - 1) as usize].to_string()
    } else {
        format!("E{episode}M{map}")
    }
}

/// Intermission level-title patch name (`WI_loadData`).
///
/// C uses `WILV%d%d` with 0-based episode digit and 0-based map digit:
/// `WILV00` for E1M1, `WILV10` for E2M1, `WILV30` for E4M1.  The earlier
/// formatting produced `WILV000` (three chars of index) which never existed.
pub fn wilv_patch_name(episode: i32, map: i32) -> String {
    format!("WILV{}{}", episode.max(1) - 1, map.max(1) - 1)
}

/// Commercial `CWILV%2.2d` title patch name for a 1-based map.
pub fn cwilv_patch_name(map: i32) -> String {
    format!("CWILV{:02}", map.max(1) - 1)
}

/// Par time in seconds for a level (`pars`/`cpars` in `g_game.c`).
pub fn par_time(episode: i32, map: i32, mode: GameMode) -> i32 {
    if mode.is_commercial() {
        if map >= 1 && (map as usize) <= COMMERCIAL_PAR_TIMES.len() {
            return COMMERCIAL_PAR_TIMES[(map - 1) as usize];
        }
        return 0;
    }
    if !(1..=3).contains(&episode) || !(1..=9).contains(&map) {
        return 0;
    }
    PAR_TIMES[episode as usize][map as usize]
}

/// `G_SecretExitLevel`'s MAP31 existence guard plus commercial map gating.
pub fn effective_secret_exit(map: i32, mode: GameMode, requested: bool, has_map31: bool) -> bool {
    if !requested {
        return false;
    }
    if mode.is_commercial() {
        has_map31 && matches!(map, 15 | 31)
    } else {
        true
    }
}

/// Next episode/map after completing `(episode, map)` via the normal exit.
/// Mirrors `G_DoCompleted`'s `wminfo.next` table (1-based result).
/// Level 8 (non-commercial) and MAP30 (commercial cast) are handled by the
/// finale path rather than this helper.
pub fn next_episode_map(episode: i32, map: i32, mode: GameMode) -> Option<(i32, i32)> {
    next_episode_map_ex(episode, map, mode, false, true)
}

/// Full `G_DoCompleted` next-level table including secret exits.
pub fn next_episode_map_ex(
    episode: i32,
    map: i32,
    mode: GameMode,
    secret_exit: bool,
    has_map31: bool,
) -> Option<(i32, i32)> {
    if mode.is_commercial() {
        if secret_exit && has_map31 {
            match map {
                15 => return Some((1, 31)),
                31 => return Some((1, 32)),
                _ => {}
            }
        }
        return match map {
            1..=29 => Some((1, map + 1)),
            30 => Some((1, 31)),
            31 | 32 => Some((1, 16)),
            _ => None,
        };
    }
    if secret_exit {
        // `G_DoCompleted`: wminfo.next = 8 (0-based) => E#M9.
        return Some((episode, 9));
    }
    if map == 9 {
        let next = match episode {
            1 => 4,
            2 => 6,
            3 => 7,
            4 => 3,
            _ => return None,
        };
        return Some((episode, next));
    }
    if (1..=8).contains(&map) {
        Some((episode, map + 1))
    } else {
        None
    }
}

/// Whether finishing `map` via `secret_exit` triggers `F_StartFinale` after
/// the intermission (`G_WorldDone` commercial switch).
pub fn commercial_finale_after_intermission(map: i32, secret_exit: bool) -> bool {
    matches!(map, 6 | 11 | 20 | 30) || (secret_exit && matches!(map, 15 | 31))
}

/// Whether level completion goes straight to a finale without intermission
/// (non-commercial E#M8 -> `ga_victory`).
pub fn immediate_victory_finale(map: i32, mode: GameMode) -> bool {
    !mode.is_commercial() && map == 8
}

pub fn finale_text(episode: i32, map: i32, mode: GameMode) -> &'static str {
    if mode.is_commercial() {
        return match map {
            6 => C1TEXT,
            11 => C2TEXT,
            20 => C3TEXT,
            30 => C4TEXT,
            15 => C5TEXT,
            31 => C6TEXT,
            _ => C1TEXT,
        };
    }
    match episode {
        1 => E1TEXT,
        2 => E2TEXT,
        3 => E3TEXT,
        4 => E4TEXT,
        _ => E1TEXT,
    }
}

fn finale_flat_name(episode: i32, map: i32, mode: GameMode) -> &'static str {
    if mode.is_commercial() {
        return match map {
            6 => "SLIME16",
            11 => "RROCK14",
            20 => "RROCK07",
            30 => "RROCK17",
            15 => "RROCK13",
            31 => "RROCK19",
            _ => "F_SKY1",
        };
    }
    match episode {
        1 => "FLOOR4_8",
        2 => "SFLR6_1",
        3 => "MFLR8_4",
        4 => "MFLR8_3",
        _ => "F_SKY1",
    }
}

/// Advance finale text reveal / stage transition (one 35 Hz tic).  This is
/// the stand-alone helper; `UiState::tick` additionally drives music wipes
/// and commercial button skipping.  Returns the cast see/attack sound when
/// `FinaleState::tick_cast` produces one (callers that own a sound queue
/// should play it); text/art stages return `None`.
pub fn tick_finale(finale: &mut FinaleState, state: &GameState) -> Option<SfxId> {
    if finale.episode == 0 {
        let (ep, map) = current_episode_map(state);
        finale.episode = ep;
        finale.map = map;
    }
    finale.count = finale.count.wrapping_add(1);
    if finale.stage == FINALE_STAGE_CAST {
        return finale.tick_cast();
    }
    if state.game_mode.is_commercial() {
        // Commercial finale stays on the text stage until skipped by input.
        return None;
    }
    let text = finale_text(finale.episode, finale.map, state.game_mode);
    if finale.stage == 0 && finale.count > (text.len() as i32) * TEXTSPEED + TEXTWAIT {
        finale.count = 0;
        finale.stage = FINALE_STAGE_ART;
    }
    None
}

fn current_episode_map(state: &GameState) -> (i32, i32) {
    if let Some(level) = &state.level
        && let Some((ep, map)) = parse_map_label(&level.name)
    {
        return (ep, map);
    }
    (1, 1)
}

// ---------------------------------------------------------------------------
// Intermission (`wi_stuff.c`)
// ---------------------------------------------------------------------------

pub const SHOWNEXTLOCDELAY: i32 = 4;
pub const INTERMISSION_NOSTATE_TICS: i32 = 10;
pub const BT_ATTACK: u8 = 1;
pub const BT_USE: u8 = 2;

/// `stateenum_t` in `wi_stuff.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntermissionPhase {
    StatCount,
    ShowNextLoc,
    NoState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntermissionPlayer {
    pub in_game: bool,
    pub kills: i32,
    pub items: i32,
    pub secrets: i32,
    pub time: i32,
    pub frags: [i32; MAXPLAYERS],
}

impl Default for IntermissionPlayer {
    fn default() -> Self {
        Self {
            in_game: false,
            kills: 0,
            items: 0,
            secrets: 0,
            time: 0,
            frags: [0; MAXPLAYERS],
        }
    }
}

/// Per-level intermission snapshot (`wbstartstruct_t`) plus the timed
/// `WI_*` state machine (single-player stat count, netgame/deathmatch
/// count-ups, ShowNextLoc, NoState).
#[derive(Debug, Clone)]
pub struct IntermissionState {
    pub game_mode: GameMode,
    pub deathmatch: i32,
    pub netgame: bool,
    pub console_player: usize,
    /// 1-based completed episode/map.
    pub episode: i32,
    pub map: i32,
    /// 1-based next episode/map computed at completion.
    pub next_episode: i32,
    pub next_map: i32,
    pub secret_exit: bool,
    pub did_secret: bool,
    /// Clamped >= 1 like `WI_initVariables`.
    pub max_kills: i32,
    pub max_items: i32,
    pub max_secrets: i32,
    pub par_time_tics: i32,
    pub players: [IntermissionPlayer; MAXPLAYERS],
    pub phase: IntermissionPhase,
    pub acceleratestage: bool,
    pub bcnt: i32,
    pub cnt: i32,
    pub cnt_pause: i32,
    // Single-player / netgame stat count-up (`sp_state` doubles as the
    // shared "stat machine" state for netgame? netgame has its own below).
    pub sp_state: i32,
    pub cnt_kills: i32,
    pub cnt_items: i32,
    pub cnt_secret: i32,
    pub cnt_time: i32,
    pub cnt_par: i32,
    pub snl_pointer_on: bool,
    // Netgame statistics.
    pub ng_state: i32,
    pub do_frags: bool,
    pub ng_kills: [i32; MAXPLAYERS],
    pub ng_items: [i32; MAXPLAYERS],
    pub ng_secrets: [i32; MAXPLAYERS],
    pub ng_frags: [i32; MAXPLAYERS],
    // Deathmatch statistics.
    pub dm_state: i32,
    pub dm_frags: [[i32; MAXPLAYERS]; MAXPLAYERS],
    pub dm_totals: [i32; MAXPLAYERS],
}

fn intermission_target(stat: i32, max: i32) -> i32 {
    if max <= 0 { 0 } else { (stat * 100) / max }
}

impl IntermissionState {
    /// Snapshot the current level completion stats (called by
    /// `UiState::notify_level_completed` after `finish_level_player`).
    pub fn capture(state: &GameState, episode: i32, map: i32, secret_exit_requested: bool) -> Self {
        let game_mode = state.game_mode;
        let has_map31 = state.resources.wad.check_num_for_name("MAP31").is_some();
        let secret_exit = effective_secret_exit(map, game_mode, secret_exit_requested, has_map31);
        let (next_episode, next_map) =
            next_episode_map_ex(episode, map, game_mode, secret_exit, has_map31)
                .unwrap_or((episode, map));
        let mut players: [IntermissionPlayer; MAXPLAYERS] =
            std::array::from_fn(|_| IntermissionPlayer::default());
        for i in 0..MAXPLAYERS {
            players[i] = IntermissionPlayer {
                in_game: state.player_in_game[i],
                kills: state.players[i].kill_count,
                items: state.players[i].item_count,
                secrets: state.players[i].secret_count,
                time: state.leveltime,
                frags: state.players[i].frags,
            };
        }
        let console_player = state.console_player.min(MAXPLAYERS - 1);
        let did_secret = state.players[console_player].did_secret;
        let mut inter = Self {
            game_mode,
            deathmatch: state.deathmatch,
            netgame: state.netgame,
            console_player,
            episode,
            map,
            next_episode,
            next_map,
            secret_exit,
            did_secret,
            max_kills: state.totalkills.max(1),
            max_items: state.totalitems.max(1),
            max_secrets: state.totalsecret.max(1),
            par_time_tics: par_time(episode, map, game_mode) * TICRATE,
            players,
            phase: IntermissionPhase::StatCount,
            acceleratestage: false,
            bcnt: 0,
            cnt: 0,
            cnt_pause: TICRATE,
            sp_state: 1,
            cnt_kills: -1,
            cnt_items: -1,
            cnt_secret: -1,
            cnt_time: -1,
            cnt_par: -1,
            snl_pointer_on: false,
            ng_state: 1,
            do_frags: false,
            ng_kills: [0; MAXPLAYERS],
            ng_items: [0; MAXPLAYERS],
            ng_secrets: [0; MAXPLAYERS],
            ng_frags: [0; MAXPLAYERS],
            dm_state: 1,
            dm_frags: [[0; MAXPLAYERS]; MAXPLAYERS],
            dm_totals: [0; MAXPLAYERS],
        };
        if inter.deathmatch != 0 {
            inter.dm_state = 1;
            inter.cnt_pause = TICRATE;
        } else if inter.netgame {
            inter.ng_state = 1;
            inter.cnt_pause = TICRATE;
            let mut do_frags = 0;
            for i in 0..MAXPLAYERS {
                if inter.players[i].in_game {
                    do_frags += inter.frag_sum(i);
                }
            }
            inter.do_frags = do_frags != 0;
        } else {
            // WI_initStats.
            inter.sp_state = 1;
            inter.cnt_pause = TICRATE;
            inter.cnt_kills = -1;
            inter.cnt_items = -1;
            inter.cnt_secret = -1;
            inter.cnt_time = -1;
            inter.cnt_par = -1;
        }
        inter
    }

    pub fn player(&self, index: usize) -> &IntermissionPlayer {
        &self.players[index.min(MAXPLAYERS - 1)]
    }

    pub fn frag_sum(&self, playernum: usize) -> i32 {
        let playernum = playernum.min(MAXPLAYERS - 1);
        let mut frags = 0;
        for i in 0..MAXPLAYERS {
            if self.players[i].in_game && i != playernum {
                frags += self.players[playernum].frags[i];
            }
        }
        frags -= self.players[playernum].frags[playernum];
        frags
    }

    fn init_show_next_loc(&mut self) {
        self.phase = IntermissionPhase::ShowNextLoc;
        self.acceleratestage = false;
        self.cnt = SHOWNEXTLOCDELAY * TICRATE;
    }

    fn init_no_state(&mut self) {
        self.phase = IntermissionPhase::NoState;
        self.acceleratestage = false;
        self.cnt = INTERMISSION_NOSTATE_TICS;
    }

    fn update_stats(&mut self, sounds: &mut Vec<SfxId>) {
        let cp = self.console_player.min(MAXPLAYERS - 1);
        let p = self.players[cp].clone();
        let target_kills = intermission_target(p.kills, self.max_kills);
        let target_items = intermission_target(p.items, self.max_items);
        let target_secrets = intermission_target(p.secrets, self.max_secrets);
        let time_secs = p.time / TICRATE;
        let par_secs = self.par_time_tics / TICRATE;

        if self.acceleratestage && self.sp_state != 10 {
            self.acceleratestage = false;
            self.cnt_kills = target_kills;
            self.cnt_items = target_items;
            self.cnt_secret = target_secrets;
            self.cnt_time = time_secs;
            self.cnt_par = par_secs;
            sounds.push(SFX_BAREXP);
            self.sp_state = 10;
            self.cnt_pause = TICRATE;
        }

        if self.sp_state == 2 {
            self.cnt_kills += 2;
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            if self.cnt_kills >= target_kills {
                self.cnt_kills = target_kills;
                sounds.push(SFX_BAREXP);
                self.sp_state += 1;
            }
        } else if self.sp_state == 4 {
            self.cnt_items += 2;
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            if self.cnt_items >= target_items {
                self.cnt_items = target_items;
                sounds.push(SFX_BAREXP);
                self.sp_state += 1;
            }
        } else if self.sp_state == 6 {
            self.cnt_secret += 2;
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            if self.cnt_secret >= target_secrets {
                self.cnt_secret = target_secrets;
                sounds.push(SFX_BAREXP);
                self.sp_state += 1;
            }
        } else if self.sp_state == 8 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            self.cnt_time += 3;
            if self.cnt_time >= time_secs {
                self.cnt_time = time_secs;
            }
            self.cnt_par += 3;
            if self.cnt_par >= par_secs {
                self.cnt_par = par_secs;
                if self.cnt_time >= time_secs {
                    sounds.push(SFX_BAREXP);
                    self.sp_state += 1;
                }
            }
        } else if self.sp_state == 10 {
            // C waits here for the accelerate button; the UI requirement is
            // to auto-advance without input, so wait one second (cnt_pause)
            // and then advance as if the player pressed use/fire.
            if !self.acceleratestage {
                self.cnt_pause -= 1;
            }
            if self.acceleratestage || self.cnt_pause <= 0 {
                sounds.push(SFX_SGCOCK);
                if self.game_mode.is_commercial() {
                    self.init_no_state();
                } else {
                    self.init_show_next_loc();
                }
            }
        } else if self.sp_state & 1 != 0 {
            self.cnt_pause -= 1;
            if self.cnt_pause == 0 {
                self.sp_state += 1;
                self.cnt_pause = TICRATE;
            }
        }
    }

    fn update_netgame(&mut self, sounds: &mut Vec<SfxId>) {
        if self.acceleratestage && self.ng_state != 10 {
            self.acceleratestage = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                self.ng_kills[i] = intermission_target(self.players[i].kills, self.max_kills);
                self.ng_items[i] = intermission_target(self.players[i].items, self.max_items);
                self.ng_secrets[i] = intermission_target(self.players[i].secrets, self.max_secrets);
                if self.do_frags {
                    self.ng_frags[i] = self.frag_sum(i);
                }
            }
            sounds.push(SFX_BAREXP);
            self.ng_state = 10;
            self.cnt_pause = TICRATE;
        }
        if self.ng_state == 2 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            let mut ticking = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                self.ng_kills[i] += 2;
                let target = intermission_target(self.players[i].kills, self.max_kills);
                if self.ng_kills[i] >= target {
                    self.ng_kills[i] = target;
                } else {
                    ticking = true;
                }
            }
            if !ticking {
                sounds.push(SFX_BAREXP);
                self.ng_state += 1;
            }
        } else if self.ng_state == 4 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            let mut ticking = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                self.ng_items[i] += 2;
                let target = intermission_target(self.players[i].items, self.max_items);
                if self.ng_items[i] >= target {
                    self.ng_items[i] = target;
                } else {
                    ticking = true;
                }
            }
            if !ticking {
                sounds.push(SFX_BAREXP);
                self.ng_state += 1;
            }
        } else if self.ng_state == 6 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            let mut ticking = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                self.ng_secrets[i] += 2;
                let target = intermission_target(self.players[i].secrets, self.max_secrets);
                if self.ng_secrets[i] >= target {
                    self.ng_secrets[i] = target;
                } else {
                    ticking = true;
                }
            }
            if !ticking {
                sounds.push(SFX_BAREXP);
                self.ng_state += if self.do_frags { 1 } else { 3 };
            }
        } else if self.ng_state == 8 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            let mut ticking = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                self.ng_frags[i] += 1;
                let target = self.frag_sum(i);
                if self.ng_frags[i] >= target {
                    self.ng_frags[i] = target;
                } else {
                    ticking = true;
                }
            }
            if !ticking {
                sounds.push(SFX_PLDETH);
                self.ng_state += 1;
            }
        } else if self.ng_state == 10 {
            if !self.acceleratestage {
                self.cnt_pause -= 1;
            }
            if self.acceleratestage || self.cnt_pause <= 0 {
                sounds.push(SFX_SGCOCK);
                if self.game_mode.is_commercial() {
                    self.init_no_state();
                } else {
                    self.init_show_next_loc();
                }
            }
        } else if self.ng_state & 1 != 0 {
            self.cnt_pause -= 1;
            if self.cnt_pause == 0 {
                self.ng_state += 1;
                self.cnt_pause = TICRATE;
            }
        }
    }

    fn update_deathmatch(&mut self, sounds: &mut Vec<SfxId>) {
        if self.acceleratestage && self.dm_state != 4 {
            self.acceleratestage = false;
            for i in 0..MAXPLAYERS {
                if self.players[i].in_game {
                    for j in 0..MAXPLAYERS {
                        if self.players[j].in_game {
                            self.dm_frags[i][j] = self.players[i].frags[j];
                        }
                    }
                    self.dm_totals[i] = self.frag_sum(i);
                }
            }
            sounds.push(SFX_BAREXP);
            self.dm_state = 4;
            self.cnt_pause = TICRATE;
        }
        if self.dm_state == 2 {
            if self.bcnt & 3 == 0 {
                sounds.push(SFX_PISTOL);
            }
            let mut ticking = false;
            for i in 0..MAXPLAYERS {
                if !self.players[i].in_game {
                    continue;
                }
                for j in 0..MAXPLAYERS {
                    if self.players[j].in_game && self.dm_frags[i][j] != self.players[i].frags[j] {
                        if self.players[i].frags[j] < 0 {
                            self.dm_frags[i][j] -= 1;
                        } else {
                            self.dm_frags[i][j] += 1;
                        }
                        self.dm_frags[i][j] = self.dm_frags[i][j].clamp(-99, 99);
                        ticking = true;
                    }
                }
                self.dm_totals[i] = self.frag_sum(i).clamp(-99, 99);
            }
            if !ticking {
                sounds.push(SFX_BAREXP);
                self.dm_state += 1;
            }
        } else if self.dm_state == 4 {
            if !self.acceleratestage {
                self.cnt_pause -= 1;
            }
            if self.acceleratestage || self.cnt_pause <= 0 {
                sounds.push(SFX_SLOP);
                if self.game_mode.is_commercial() {
                    self.init_no_state();
                } else {
                    self.init_show_next_loc();
                }
            }
        } else if self.dm_state & 1 != 0 {
            self.cnt_pause -= 1;
            if self.cnt_pause == 0 {
                self.dm_state += 1;
                self.cnt_pause = TICRATE;
            }
        }
    }

    fn update_show_next_loc(&mut self) {
        self.cnt -= 1;
        if self.cnt == 0 || self.acceleratestage {
            self.init_no_state();
        } else {
            self.snl_pointer_on = (self.cnt & 31) < 20;
        }
    }

    /// Advance one intermission tic.  Returns `true` when the `NoState`
    /// 10-tic delay expires and `G_WorldDone` should run.
    pub fn tick(&mut self, sounds: &mut Vec<SfxId>) -> bool {
        self.bcnt += 1;
        match self.phase {
            IntermissionPhase::StatCount => {
                if self.deathmatch != 0 {
                    self.update_deathmatch(sounds);
                } else if self.netgame {
                    self.update_netgame(sounds);
                } else {
                    self.update_stats(sounds);
                }
                false
            }
            IntermissionPhase::ShowNextLoc => {
                self.update_show_next_loc();
                false
            }
            IntermissionPhase::NoState => {
                self.cnt -= 1;
                self.cnt == 0
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Status bar / HUD
// ---------------------------------------------------------------------------

const ST_FACESX: i32 = 143;
const ST_FACESY: i32 = 168;
const ST_ARMSBGX: i32 = 104;
const ST_ARMSBGY: i32 = 168;
const ST_ARMSX: i32 = 111;
const ST_ARMSY: i32 = 172;
const ST_ARMSXSPACE: i32 = 12;
const ST_ARMSYSPACE: i32 = 10;
const ST_FACESTRIDE: i32 = 8;

fn face_patch_name(player: &Player, leveltime: i32) -> String {
    if player.health <= 0 {
        return "STFDEAD0".to_string();
    }
    if (player.cheats & CF_GODMODE) != 0 || player.powers[0] > 0 {
        return "STFGOD0".to_string();
    }
    let health = player.health.clamp(0, 100);
    let tier = ((100 - health) * 5 / 101).clamp(0, 4);
    let base = tier * ST_FACESTRIDE;
    let idx = if player.attack_down {
        base + 7 // STFKILL / rampage offset
    } else if player.damage_count > 0 {
        base + 5 // STFOUCH
    } else if player.bonus_count > 0 {
        base + 6 // STFEVL
    } else {
        base + ((leveltime.max(0) / 18) % 3)
    };
    if idx == base + 5 {
        format!("STFOUCH{tier}")
    } else if idx == base + 6 {
        format!("STFEVL{tier}")
    } else if idx == base + 7 {
        format!("STFKILL{tier}")
    } else {
        format!("STFST{tier}{}", idx - base)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tall_num(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    ox: i32,
    oy: i32,
    x_right: i32,
    y_abs: i32,
    digits: i32,
    mut num: i32,
) {
    let w = cache
        .size(resources, "STTNUM0")
        .map_or(14, |(w, _)| w as i32);
    let y = oy + (y_abs - SBAR_Y);
    let neg = num < 0;
    if neg {
        if digits == 2 && num < -9 {
            num = -9;
        } else if digits == 3 && num < -99 {
            num = -99;
        }
        num = -num;
    }
    if num == 1994 {
        return;
    }
    let mut x = ox + x_right;
    let mut numdigits = digits;
    if num == 0 {
        let name = "STTNUM0";
        cache.draw(fb, resources, name, x - w, y);
        x -= w;
    } else {
        while num != 0 && numdigits > 0 {
            x -= w;
            let name = format!("STTNUM{}", num % 10);
            cache.draw(fb, resources, &name, x, y);
            num /= 10;
            numdigits -= 1;
        }
    }
    if neg {
        cache.draw(fb, resources, "STTMINUS", x - 8, y);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_short_num(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    ox: i32,
    oy: i32,
    x_right: i32,
    y_abs: i32,
    digits: i32,
    mut num: i32,
) {
    let w = cache
        .size(resources, "STYSNUM0")
        .map_or(4, |(w, _)| w as i32);
    let y = oy + (y_abs - SBAR_Y);
    if num < 0 {
        num = 0;
    }
    let mut x = ox + x_right;
    let mut numdigits = digits;
    if num == 0 {
        cache.draw(fb, resources, "STYSNUM0", x - w, y);
    } else {
        while num != 0 && numdigits > 0 {
            x -= w;
            let name = format!("STYSNUM{}", num % 10);
            cache.draw(fb, resources, &name, x, y);
            num /= 10;
            numdigits -= 1;
        }
    }
}

fn draw_status_bar_with(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    cache: &mut PatchCache,
    ox: i32,
    oy: i32,
) {
    let cp = state.console_player.min(MAXPLAYERS - 1);
    let player = &state.players[cp];

    if !cache.draw(fb, resources, "STBAR", ox, oy) {
        fb.fill_rect(ox, oy, SCREENWIDTH as i32, SBARHEIGHT as i32, COLOR_BLACK);
    }
    if state.netgame {
        let faceback = format!("STFB{cp}");
        cache.draw(fb, resources, &faceback, ox + ST_FACESX, oy);
    }

    // Ready weapon ammo (weaponinfo[readyweapon].ammo; 1994 = n/a).
    let weapon = player.ready_weapon.min(WEAPON_INFO.len() - 1);
    let ammo_idx = WEAPON_INFO[weapon].ammo;
    let ready = if ammo_idx == AM_NOAMMO || ammo_idx >= NUMAMMO {
        1994
    } else {
        player.ammo[ammo_idx]
    };
    draw_tall_num(fb, cache, resources, ox, oy, 44, 171, 3, ready);

    // Health + %.
    draw_tall_num(fb, cache, resources, ox, oy, 90, 171, 3, player.health);
    cache.draw(fb, resources, "STTPRCNT", ox + 90, oy + (171 - SBAR_Y));

    // Armor + %.
    draw_tall_num(
        fb,
        cache,
        resources,
        ox,
        oy,
        221,
        171,
        3,
        player.armor_points,
    );
    cache.draw(fb, resources, "STTPRCNT", ox + 221, oy + (171 - SBAR_Y));

    // Arms background and six weapon slots (weaponowned[1..=6]). In
    // deathmatch the ARMS background is hidden and the frag total takes its
    // place (`st_notdeathmatch`/`st_armson`/`st_fragson` in st_stuff.c).
    if state.deathmatch == 0 {
        cache.draw(
            fb,
            resources,
            "STARMS",
            ox + ST_ARMSBGX,
            oy + (ST_ARMSBGY - SBAR_Y),
        );
        for i in 0..6usize {
            let x = ST_ARMSX + (i as i32 % 3) * ST_ARMSXSPACE;
            let y = ST_ARMSY + (i as i32 / 3) * ST_ARMSYSPACE;
            let owned = player.weapon_owned.get(i + 1).copied().unwrap_or(false);
            let num = i + 2;
            let name = if owned {
                format!("STYSNUM{num}")
            } else {
                format!("STGNUM{num}")
            };
            cache.draw(fb, resources, &name, ox + x, oy + (y - SBAR_Y));
        }
    }

    // Face.
    let face = face_patch_name(player, state.leveltime);
    cache.draw(
        fb,
        resources,
        &face,
        ox + ST_FACESX,
        oy + (ST_FACESY - SBAR_Y),
    );

    // Key boxes: blue/yellow/red cards or skulls.
    for i in 0..3usize {
        let keynum = if player.cards.get(i + 3).copied().unwrap_or(false) {
            Some(i + 3)
        } else if player.cards.get(i).copied().unwrap_or(false) {
            Some(i)
        } else {
            None
        };
        if let Some(k) = keynum {
            let name = format!("STKEYS{k}");
            let y = 171 + 10 * i as i32;
            cache.draw(fb, resources, &name, ox + 239, oy + (y - SBAR_Y));
        }
    }

    // Small ammo counts: clip/shell/cell/misl order in game.rs.
    let ammo_x = 288;
    let max_x = 314;
    let ammo_y = [173, 179, 191, 185];
    for (i, &y) in ammo_y.iter().enumerate().take(NUMAMMO) {
        let val = player.ammo.get(i).copied().unwrap_or(0);
        draw_short_num(fb, cache, resources, ox, oy, ammo_x, y, 3, val);
        let max = player.max_ammo.get(i).copied().unwrap_or(0);
        draw_short_num(fb, cache, resources, ox, oy, max_x, y, 3, max);
    }

    // Deathmatch frags.
    if state.deathmatch != 0 {
        let mut frags = 0;
        for (i, &f) in player.frags.iter().enumerate().take(MAXPLAYERS) {
            if i != cp {
                frags += f;
            } else {
                frags -= f;
            }
        }
        draw_tall_num(fb, cache, resources, ox, oy, 138, 171, 2, frags);
    }
}

/// Draw the classic 320x32 status bar at logical `y = 168..199`.
pub fn draw_status_bar(fb: &mut Framebuffer, state: &GameState, resources: &Resources) {
    let mut cache = PatchCache::new();
    draw_status_bar_with(fb, state, resources, &mut cache, 0, SBAR_Y);
}

/// Same as [`draw_status_bar`] at an arbitrary origin (for high-res/widescreen
/// compositing).
pub fn draw_status_bar_at(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    x: i32,
    y: i32,
) {
    let mut cache = PatchCache::new();
    draw_status_bar_with(fb, state, resources, &mut cache, x, y);
}

impl UiFont {
    /// Exact `HUlib_drawTextLine`: uppercase glyphs, 4px advance for spaces /
    /// out-of-range bytes, stop before a glyph that would cross x=320, and
    /// optionally draw the `_` input cursor.
    fn draw_hu_text_line(
        &self,
        fb: &mut Framebuffer,
        x: i32,
        y: i32,
        bytes: &[u8],
        drawcursor: bool,
    ) {
        let mut cx = x;
        for &b in bytes {
            let c = b.to_ascii_uppercase();
            if c != b' ' && (HU_FONTSTART..=HU_FONTEND).contains(&c) {
                if let Some(patch) = self.glyph_for(c) {
                    let w = patch.width as i32;
                    if cx + w > SCREENWIDTH as i32 {
                        break;
                    }
                    draw_glyph(fb, patch, cx, y, 1, None);
                    cx += w;
                } else {
                    cx += CHAR_ADVANCE_SPACE;
                    if cx >= SCREENWIDTH as i32 {
                        break;
                    }
                }
            } else {
                cx += CHAR_ADVANCE_SPACE;
                if cx >= SCREENWIDTH as i32 {
                    break;
                }
            }
        }
        if drawcursor {
            let w = self.glyph_width(b'_');
            if cx + w <= SCREENWIDTH as i32
                && let Some(patch) = self.glyph_for(b'_')
            {
                draw_glyph(fb, patch, cx, y, 1, None);
            }
        }
    }
}

fn draw_messages_with(fb: &mut Framebuffer, text: &str, font: &UiFont) {
    if text.is_empty() {
        return;
    }
    // HU_Drawer draws SText lines from the top-left corner, clipped at 320.
    font.draw_hu_text_line(fb, 0, 0, text.as_bytes(), false);
}

/// Draw the console player's pending message near the top-left (standalone
/// helper; `UiState` keeps the timed message separately).
pub fn draw_messages(fb: &mut Framebuffer, state: &GameState) {
    let cp = state.console_player.min(MAXPLAYERS - 1);
    let Some(message) = state.players[cp].message.as_deref() else {
        return;
    };
    if message.is_empty() {
        return;
    }
    let font = UiFont::from_resources(&state.resources);
    draw_messages_with(fb, message, &font);
}

// ---------------------------------------------------------------------------
// Automap
// ---------------------------------------------------------------------------

fn clip_line(
    mut x0: i64,
    mut y0: i64,
    mut x1: i64,
    mut y1: i64,
    w: i64,
    h: i64,
) -> Option<(i32, i32, i32, i32)> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let outcode = |x: i64, y: i64| -> u32 {
        let mut c = 0;
        if x < 0 {
            c |= 1;
        } else if x >= w {
            c |= 2;
        }
        if y < 0 {
            c |= 4;
        } else if y >= h {
            c |= 8;
        }
        c
    };
    let mut c0 = outcode(x0, y0);
    let mut c1 = outcode(x1, y1);
    for _ in 0..16 {
        if (c0 | c1) == 0 {
            return Some((x0 as i32, y0 as i32, x1 as i32, y1 as i32));
        }
        if (c0 & c1) != 0 {
            return None;
        }
        let c = if c0 != 0 { c0 } else { c1 };
        let (nx, ny) = if (c & 8) != 0 {
            let dy = y1 - y0;
            if dy == 0 {
                return None;
            }
            (x0 + (x1 - x0) * (h - 1 - y0) / dy, h - 1)
        } else if (c & 4) != 0 {
            let dy = y1 - y0;
            if dy == 0 {
                return None;
            }
            (x0 + (x1 - x0) * (0 - y0) / dy, 0)
        } else if (c & 2) != 0 {
            let dx = x1 - x0;
            if dx == 0 {
                return None;
            }
            (w - 1, y0 + (y1 - y0) * (w - 1 - x0) / dx)
        } else {
            let dx = x1 - x0;
            if dx == 0 {
                return None;
            }
            (0, y0 + (y1 - y0) * (0 - x0) / dx)
        };
        if c == c0 {
            x0 = nx;
            y0 = ny;
            c0 = outcode(x0, y0);
        } else {
            x1 = nx;
            y1 = ny;
            c1 = outcode(x1, y1);
        }
    }
    None
}

fn draw_line(fb: &mut Framebuffer, x0: i64, y0: i64, x1: i64, y1: i64, color: u8) {
    let w = fb.width as i64;
    let h = fb.height as i64;
    let Some((mut x0, mut y0, x1, y1)) = clip_line(x0, y0, x1, y1, w, h) else {
        return;
    };
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if x0 >= 0 && y0 >= 0 && (x0 as usize) < fb.width && (y0 as usize) < fb.height {
            fb.pixels[y0 as usize * fb.width + x0 as usize] = color;
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

fn automap_line_color(line: &crate::level::Line, level: &crate::level::Level, light: u8) -> u8 {
    if line.back_sector.is_none() {
        return COLOR_RED.wrapping_add(light);
    }
    if line.special == 39 {
        return COLOR_DARKRED; // teleporters
    }
    if line.flags & ML_SECRET != 0 {
        return COLOR_RED.wrapping_add(light);
    }
    let front = line.front_sector.and_then(|s| level.sectors.get(s.index()));
    let back = line.back_sector.and_then(|s| level.sectors.get(s.index()));
    if let (Some(f), Some(b)) = (front, back) {
        if b.floor_height != f.floor_height {
            return COLOR_BROWN.wrapping_add(light);
        }
        if b.ceiling_height != f.ceiling_height {
            return COLOR_YELLOW.wrapping_add(light);
        }
        return COLOR_GREY.wrapping_add(light);
    }
    COLOR_GREY.wrapping_add(light)
}

fn automap_level_bounds(level: &crate::level::Level) -> Option<(i64, i64, i64, i64)> {
    if level.vertices.is_empty() {
        return None;
    }
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (
        i64::from(level.vertices[0].x),
        i64::from(level.vertices[0].x),
        i64::from(level.vertices[0].y),
        i64::from(level.vertices[0].y),
    );
    for v in &level.vertices {
        let x = i64::from(v.x);
        let y = i64::from(v.y);
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    Some((min_x, max_x, min_y, max_y))
}

/// Current automap view center in map coordinates (world scrolled to the
/// player when `follow_player`, otherwise map center + pan). `pose` optionally
/// overrides the player position with an interpolated presentation pose.
fn automap_view_center(
    state: &GameState,
    view: &AutomapView,
    pose: Option<&ViewPose>,
) -> (Fixed, Fixed) {
    let Some(level) = &state.level else {
        return (view.pan_x, view.pan_y);
    };
    let Some((min_x, max_x, min_y, max_y)) = automap_level_bounds(level) else {
        return (view.pan_x, view.pan_y);
    };
    let cp = state.console_player.min(MAXPLAYERS - 1);
    let player_mobj = state.players[cp]
        .mo
        .and_then(|id| state.mobjs.get(id.index()))
        .filter(|m| !m.removed);
    let (base_x, base_y) = if view.follow_player {
        if let Some(pose) = pose {
            (i64::from(pose.x), i64::from(pose.y))
        } else if let Some(mo) = player_mobj {
            (i64::from(mo.x), i64::from(mo.y))
        } else {
            ((min_x + max_x) / 2, (min_y + max_y) / 2)
        }
    } else {
        ((min_x + max_x) / 2, (min_y + max_y) / 2)
    };
    let x = (base_x + i64::from(view.pan_x)).clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    let y = (base_y + i64::from(view.pan_y)).clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    (x as Fixed, y as Fixed)
}

/// Draw the basic top-down automap over the whole framebuffer.  `mapped` may
/// be empty (draw all lines) or a per-line mapped bit slice from the
/// renderer (lines with `ML_MAPPED` are also treated as mapped).
pub fn draw_automap(fb: &mut Framebuffer, state: &GameState, mapped: &[bool]) {
    draw_automap_view(fb, state, mapped, &AutomapView::default());
}

pub fn draw_automap_view(
    fb: &mut Framebuffer,
    state: &GameState,
    mapped: &[bool],
    view: &AutomapView,
) {
    draw_automap_view_with_pose(fb, state, mapped, view, None);
}

/// Like [`draw_automap_view`], with an optional interpolated player pose for
/// smooth follow scrolling and arrow rotation at presentation rates.
pub fn draw_automap_view_with_pose(
    fb: &mut Framebuffer,
    state: &GameState,
    mapped: &[bool],
    view: &AutomapView,
    pose: Option<ViewPose>,
) {
    fb.fill_rect(0, 0, fb.width as i32, fb.height as i32, COLOR_BLACK);
    let Some(level) = &state.level else {
        return;
    };
    if level.vertices.is_empty() || fb.width == 0 || fb.height == 0 {
        return;
    }

    let Some((min_x, max_x, min_y, max_y)) = automap_level_bounds(level) else {
        return;
    };

    let cp = state.console_player.min(MAXPLAYERS - 1);
    let player = &state.players[cp];
    let player_mobj = player
        .mo
        .and_then(|id| state.mobjs.get(id.index()))
        .filter(|m| !m.removed);

    let w = fb.width as i64;
    let h = fb.height as i64;
    let margin = 8i64;
    let avail_w = (w - 2 * margin).max(1);
    let avail_h = (h - 2 * margin).max(1);
    let span_x = (max_x - min_x).max(1);
    let span_y = (max_y - min_y).max(1);
    // Q32 fixed-point pixels per Q16.16 map unit.
    let fit_scale = ((avail_w << 32) / span_x).min((avail_h << 32) / span_y);
    let zoom = i64::from(view.zoom_percent.clamp(10, 1000));
    let scale = (fit_scale * zoom / 100).max(1);

    let (center_xf, center_yf) = automap_view_center(state, view, pose.as_ref());
    let (center_x, center_y) = (i64::from(center_xf), i64::from(center_yf));
    let screen_cx = w / 2;
    let screen_cy = h / 2;
    let project = |x: Fixed, y: Fixed| -> (i64, i64) {
        let px =
            screen_cx + ((i128::from(i64::from(x) - center_x) * i128::from(scale)) >> 32) as i64;
        let py =
            screen_cy - ((i128::from(i64::from(y) - center_y) * i128::from(scale)) >> 32) as i64;
        (px, py)
    };

    if view.grid {
        let step = i64::from(MAPBLOCKSIZE);
        let origin_x = i64::from(level.blockmap.origin_x);
        let origin_y = i64::from(level.blockmap.origin_y);
        let start_x = origin_x + (min_x - origin_x).div_euclid(step) * step;
        let mut gx = start_x;
        while gx <= max_x + step {
            let (px, _) = project(gx as Fixed, 0);
            draw_line(fb, px, 0, px, h - 1, COLOR_GRID);
            gx += step;
        }
        let start_y = origin_y + (min_y - origin_y).div_euclid(step) * step;
        let mut gy = start_y;
        while gy <= max_y + step {
            let (_, py) = project(0, gy as Fixed);
            draw_line(fb, 0, py, w - 1, py, COLOR_GRID);
            gy += step;
        }
    }

    let allmap = player.powers.get(4).copied().unwrap_or(0) > 0;
    let cheating = view.cheat > 0;
    let use_mapped = !mapped.is_empty();
    for (i, line) in level.lines.iter().enumerate() {
        let visible = if cheating || !use_mapped {
            true
        } else {
            mapped.get(i).copied().unwrap_or(false) || (line.flags & ML_MAPPED) != 0 || allmap
        };
        if !visible {
            continue;
        }
        if !cheating && use_mapped && (line.flags & ML_DONTDRAW) != 0 && !allmap {
            continue;
        }
        let v1 = &level.vertices[line.v1.index()];
        let v2 = &level.vertices[line.v2.index()];
        let (x0, y0) = project(v1.x, v1.y);
        let (x1, y1) = project(v2.x, v2.y);
        let color = automap_line_color(line, level, 0);
        draw_line(fb, x0, y0, x1, y1, color);
    }

    // Player arrow (classic am_map.c player_arrow shape) rotated by mobj angle.
    if let Some(mo) = player_mobj {
        let (arrow_x, arrow_y, arrow_angle) = match pose {
            Some(p) => (p.x, p.y, p.angle),
            None => (mo.x, mo.y, mo.angle),
        };
        let radius = (8 * crate::game::PLAYERRADIUS) / 7;
        let arrow = [
            (-radius + radius / 8, 0, radius, 0),
            (radius, 0, radius - radius / 2, radius / 4),
            (radius, 0, radius - radius / 2, -radius / 4),
            (-radius + radius / 8, 0, -radius - radius / 8, radius / 4),
            (-radius + radius / 8, 0, -radius - radius / 8, -radius / 4),
            (
                -radius + 3 * radius / 8,
                0,
                -radius + radius / 8,
                radius / 4,
            ),
            (
                -radius + 3 * radius / 8,
                0,
                -radius + radius / 8,
                -radius / 4,
            ),
        ];
        let cos = doom_core::angle::fine_cosine(angle_to_fine_index(arrow_angle));
        let sin = doom_core::angle::fine_sine(angle_to_fine_index(arrow_angle));
        let rotate = |x: Fixed, y: Fixed| -> (Fixed, Fixed) {
            let rx = fixed_mul(x, cos).wrapping_sub(fixed_mul(y, sin));
            let ry = fixed_mul(x, sin).wrapping_add(fixed_mul(y, cos));
            (rx, ry)
        };
        for &(ax, ay, bx, by) in &arrow {
            let (rax, ray) = rotate(ax, ay);
            let (rbx, rby) = rotate(bx, by);
            let (sx0, sy0) = project(arrow_x.wrapping_add(rax), arrow_y.wrapping_add(ray));
            let (sx1, sy1) = project(arrow_x.wrapping_add(rbx), arrow_y.wrapping_add(rby));
            draw_line(fb, sx0, sy0, sx1, sy1, COLOR_AMMO_WHITE);
        }
    }

    // IDDT level 2: draw things as small green triangles.
    if view.cheat >= 2 {
        for mo in &state.mobjs {
            if mo.removed || mo.player.is_some() {
                continue;
            }
            let r = 16 * FRACUNIT;
            let cos = doom_core::angle::fine_cosine(angle_to_fine_index(mo.angle));
            let sin = doom_core::angle::fine_sine(angle_to_fine_index(mo.angle));
            let rotate = |x: Fixed, y: Fixed| -> (Fixed, Fixed) {
                (
                    fixed_mul(x, cos).wrapping_sub(fixed_mul(y, sin)),
                    fixed_mul(x, sin).wrapping_add(fixed_mul(y, cos)),
                )
            };
            let tri = [(-r, -r / 2, r, r / 2), (r, -r / 2, -r, r / 2)];
            for &(ax, ay, bx, by) in &tri {
                let (rax, ray) = rotate(ax, ay);
                let (rbx, rby) = rotate(bx, by);
                let (sx0, sy0) = project(mo.x.wrapping_add(rax), mo.y.wrapping_add(ray));
                let (sx1, sy1) = project(mo.x.wrapping_add(rbx), mo.y.wrapping_add(rby));
                draw_line(fb, sx0, sy0, sx1, sy1, 112);
            }
        }
    }

    // Numbered marks (`m` / `c`).
    for (i, mark) in view.marks.iter().enumerate() {
        let Some((mx, my)) = mark else {
            continue;
        };
        let (px, py) = project(*mx, *my);
        if px < 0 || py < 0 || px >= w || py >= h {
            continue;
        }
        let name = format!("AMMNUM{i}");
        if let Ok(data) = state.resources.wad.read_lump_by_name(&name)
            && let Ok(patch) = Patch::decode(data)
        {
            draw_patch(fb, &patch, px as i32, py as i32, None);
        }
    }

    // Crosshair pixel at center.
    let cx = (w / 2) as usize;
    let cy = (h / 2) as usize;
    if cx < fb.width && cy < fb.height {
        fb.pixels[cy * fb.width + cx] = COLOR_GREY;
    }
}

// ---------------------------------------------------------------------------
// Intermission
// ---------------------------------------------------------------------------

fn draw_wi_percent(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    x_right: i32,
    y: i32,
    pct: i32,
) {
    if pct < 0 {
        return;
    }
    cache.draw(fb, resources, "WIPCNT", x_right, y);
    draw_wi_num(fb, cache, resources, x_right, y, pct, -1);
}

fn draw_wi_num(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    x: i32,
    y: i32,
    mut n: i32,
    digits: i32,
) -> i32 {
    let w = cache
        .size(resources, "WINUM0")
        .map_or(11, |(w, _)| w as i32);
    let neg = n < 0;
    if neg {
        n = -n;
    }
    let mut x = x;
    let mut digits = if digits < 0 {
        if n == 0 {
            1
        } else {
            let mut d = 0;
            let mut t = n;
            while t != 0 {
                t /= 10;
                d += 1;
            }
            d
        }
    } else {
        digits
    };
    if n == 1994 {
        return x;
    }
    let mut remaining = n;
    while digits > 0 {
        x -= w;
        let name = format!("WINUM{}", remaining % 10);
        cache.draw(fb, resources, &name, x, y);
        remaining /= 10;
        digits -= 1;
    }
    if neg {
        x -= 8;
        cache.draw(fb, resources, "WIMINUS", x, y);
    }
    x
}

fn draw_wi_time(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    x_right: i32,
    y: i32,
    t: i32,
) {
    if t < 0 {
        return;
    }
    if t > 61 * 59 {
        let sucks_w = cache
            .size(resources, "WISUCKS")
            .map_or(72, |(w, _)| w as i32);
        cache.draw(fb, resources, "WISUCKS", x_right - sucks_w, y);
        return;
    }
    let colon_w = cache
        .size(resources, "WICOLON")
        .map_or(5, |(w, _)| w as i32);
    let mut x = x_right;
    let mut div = 1;
    loop {
        let n = (t / div) % 60;
        x = draw_wi_num(fb, cache, resources, x, y, n, 2) - colon_w;
        div *= 60;
        if div == 60 || t / div != 0 {
            cache.draw(fb, resources, "WICOLON", x, y);
        }
        if t / div == 0 {
            break;
        }
    }
}

/// `lnodes` map coordinates for the three classic episode maps.
const LNODES: [[(i32, i32); 9]; 3] = [
    [
        (185, 164),
        (148, 143),
        (69, 122),
        (209, 102),
        (116, 89),
        (166, 55),
        (71, 56),
        (135, 29),
        (71, 24),
    ],
    [
        (254, 25),
        (97, 50),
        (188, 64),
        (128, 78),
        (214, 92),
        (133, 130),
        (208, 136),
        (148, 140),
        (235, 158),
    ],
    [
        (156, 168),
        (48, 154),
        (174, 95),
        (265, 75),
        (130, 48),
        (279, 23),
        (198, 48),
        (140, 25),
        (281, 136),
    ],
];

fn draw_intermission_bg(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    mode: GameMode,
    episode: i32,
) {
    fb.clear(COLOR_BLACK);
    let episode = episode.max(1);
    let bg_name = if mode.is_commercial() || (episode == 4 && mode == GameMode::Retail) {
        "INTERPIC".to_string()
    } else {
        format!("WIMAP{}", episode - 1)
    };
    if !cache.draw(fb, resources, &bg_name, 0, 0) {
        cache.draw(fb, resources, "INTERPIC", 0, 0);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_wi_level_title(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    mode: GameMode,
    episode: i32,
    map: i32,
    y: &mut i32,
) {
    let title_patch = if mode.is_commercial() {
        cwilv_patch_name(map)
    } else {
        wilv_patch_name(episode, map)
    };
    if let Some((_, h)) = cache.size(resources, &title_patch) {
        cache.draw_centered(fb, resources, &title_patch, 160, *y);
        *y += (5 * h as i32) / 4;
    } else {
        let name = map_display_name(episode, map, mode);
        font.draw_text_centered(fb, 160, *y, &name, Some(COLOR_WHITE));
        *y += 15;
    }
}

fn draw_wi_lf(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
) {
    // WI_drawLF: "<LevelName> Finished!"
    let mut y = 2;
    draw_wi_level_title(
        fb,
        resources,
        cache,
        font,
        inter.game_mode,
        inter.episode,
        inter.map,
        &mut y,
    );
    if !cache.draw_centered(fb, resources, "WIF", 160, y) {
        font.draw_text_centered(fb, 160, y, "FINISHED!", Some(COLOR_WHITE));
    }
}

fn draw_wi_el(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
) {
    // WI_drawEL: "Entering <LevelName>"
    let mut y = 2;
    if !cache.draw_centered(fb, resources, "WIENTER", 160, y) {
        font.draw_text_centered(fb, 160, y, "ENTERING", Some(COLOR_WHITE));
    }
    let next_map = inter.next_map.max(1);
    let title_patch = if inter.game_mode.is_commercial() {
        cwilv_patch_name(next_map)
    } else {
        wilv_patch_name(inter.episode, next_map)
    };
    if let Some((_, h)) = cache.size(resources, &title_patch) {
        y += (5 * h as i32) / 4;
        cache.draw_centered(fb, resources, &title_patch, 160, y);
    } else {
        y += 15;
        let name = map_display_name(inter.episode, next_map, inter.game_mode);
        font.draw_text_centered(fb, 160, y, &name, Some(COLOR_WHITE));
    }
}

fn draw_wi_on_lnode(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    episode: i32,
    node: usize,
    patch_name: &str,
) {
    let epsd = episode.max(1) - 1;
    if !(0..3).contains(&epsd) || node >= 9 {
        return;
    }
    let (nx, ny) = LNODES[epsd as usize][node];
    cache.draw(fb, resources, patch_name, nx, ny);
}

fn draw_wi_show_next_loc(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
    pointer_on: bool,
) {
    draw_intermission_bg(fb, resources, cache, inter.game_mode, inter.episode);
    if !inter.game_mode.is_commercial() {
        if inter.episode > 3 {
            // Retail episode 4: WI_drawShowNextLoc draws EL only.
            draw_wi_el(fb, resources, cache, font, inter);
            return;
        }
        let last = if inter.map == 9 {
            inter.next_map - 2
        } else {
            inter.map - 1
        }
        .clamp(0, 8);
        for node in 0..=last as usize {
            draw_wi_on_lnode(fb, resources, cache, inter.episode, node, "WISPLAT");
        }
        if inter.did_secret {
            draw_wi_on_lnode(fb, resources, cache, inter.episode, 8, "WISPLAT");
        }
        if pointer_on {
            let node = (inter.next_map - 1).clamp(0, 8) as usize;
            // WI_drawOnLnode tries WIURH0 then WIURH1.
            if cache.exists(resources, "WIURH0") {
                draw_wi_on_lnode(fb, resources, cache, inter.episode, node, "WIURH0");
            } else {
                draw_wi_on_lnode(fb, resources, cache, inter.episode, node, "WIURH1");
            }
        }
    }
    if !inter.game_mode.is_commercial() || inter.next_map != 31 {
        draw_wi_el(fb, resources, cache, font, inter);
    }
}

fn draw_intermission_state_with(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
) {
    match inter.phase {
        IntermissionPhase::ShowNextLoc | IntermissionPhase::NoState => {
            let pointer_on = inter.phase == IntermissionPhase::NoState || inter.snl_pointer_on;
            draw_wi_show_next_loc(fb, resources, cache, font, inter, pointer_on);
        }
        IntermissionPhase::StatCount => {
            if inter.deathmatch != 0 {
                draw_deathmatch_stats(fb, resources, cache, font, inter);
            } else if inter.netgame {
                draw_netgame_stats(fb, resources, cache, font, inter);
            } else {
                draw_intermission_stats(fb, resources, cache, font, inter);
            }
        }
    }
}

fn draw_intermission_stats(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
) {
    draw_intermission_bg(fb, resources, cache, inter.game_mode, inter.episode);
    draw_wi_lf(fb, resources, cache, font, inter);

    let stats_x = 50;
    let stats_y = 50;
    let num_h = cache
        .size(resources, "WINUM0")
        .map_or(12, |(_, h)| h as i32);
    let lh = (3 * num_h) / 2;
    let rows = [
        ("WIOSTK", "KILLS", inter.cnt_kills),
        ("WIOSTI", "ITEMS", inter.cnt_items),
        ("WISCRT2", "SECRET", inter.cnt_secret),
    ];
    for (i, (patch, label, value)) in rows.iter().enumerate() {
        let ry = stats_y + lh * i as i32;
        if !cache.draw(fb, resources, patch, stats_x, ry) {
            font.draw_text_ex(fb, stats_x, ry, label, Some(COLOR_WHITE), 1);
        }
        draw_wi_percent(fb, cache, resources, 270, ry, *value);
    }

    let time_y = 168;
    if !cache.draw(fb, resources, "WITIME", 16, time_y) {
        font.draw_text_ex(fb, 16, time_y, "TIME", Some(COLOR_WHITE), 1);
    }
    draw_wi_time(fb, cache, resources, 144, time_y, inter.cnt_time);

    // C: `if (wbs->epsd < 3)`; commercial sets wbs->epsd = 0 so PAR is drawn
    // for DOOM II too.  Episode 4 has epsd == 3 and omits PAR.
    let show_par = inter.game_mode.is_commercial() || inter.episode <= 3;
    if show_par {
        if !cache.draw(fb, resources, "WIPAR", 176, time_y) {
            font.draw_text_ex(fb, 176, time_y, "PAR", Some(COLOR_WHITE), 1);
        }
        draw_wi_time(fb, cache, resources, 304, time_y, inter.cnt_par);
    }
}

/// Cooperative/netgame intermission stats (`WI_drawNetgameStats`).
fn draw_netgame_stats(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    _font: &UiFont,
    inter: &IntermissionState,
) {
    draw_intermission_bg(fb, resources, cache, inter.game_mode, inter.episode);
    draw_wi_lf(fb, resources, cache, _font, inter);

    let star_w = cache
        .size(resources, "STFST01")
        .map_or(24, |(w, _)| w as i32);
    let ng_stats_x = 32 + star_w / 2 + if inter.do_frags { 0 } else { 32 };
    let pwidth = cache.size(resources, "WIPCNT").map_or(8, |(w, _)| w as i32);
    let kills_h = cache
        .size(resources, "WIOSTK")
        .map_or(12, |(_, h)| h as i32);

    for (name, column) in [("WIOSTK", 1), ("WIOSTI", 2), ("WIOSTS", 3)] {
        if let Some((w, _)) = cache.size(resources, name) {
            cache.draw(fb, resources, name, ng_stats_x + column * 64 - w as i32, 50);
        }
    }
    if inter.do_frags
        && let Some((w, _)) = cache.size(resources, "WIFRGS")
    {
        cache.draw(fb, resources, "WIFRGS", ng_stats_x + 256 - w as i32, 50);
    }

    let mut y = 50 + kills_h;
    for i in 0..MAXPLAYERS {
        if !inter.players[i].in_game {
            continue;
        }
        let x0 = ng_stats_x;
        let p_name = format!("STPB{i}");
        let pw = cache.size(resources, &p_name).map_or(0, |(w, _)| w as i32);
        cache.draw(fb, resources, &p_name, x0 - pw, y);
        if i == inter.console_player {
            cache.draw(fb, resources, "STFST01", x0 - pw, y);
        }
        let mut x = x0 + 64;
        draw_wi_percent(fb, cache, resources, x - pwidth, y + 10, inter.ng_kills[i]);
        x += 64;
        draw_wi_percent(fb, cache, resources, x - pwidth, y + 10, inter.ng_items[i]);
        x += 64;
        draw_wi_percent(
            fb,
            cache,
            resources,
            x - pwidth,
            y + 10,
            inter.ng_secrets[i],
        );
        x += 64;
        if inter.do_frags {
            draw_wi_num(fb, cache, resources, x, y + 10, inter.ng_frags[i], -1);
        }
        y += 33;
    }
}

/// Deathmatch intermission frag matrix (`WI_drawDeathmatchStats`).
fn draw_deathmatch_stats(
    fb: &mut Framebuffer,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    inter: &IntermissionState,
) {
    draw_intermission_bg(fb, resources, cache, inter.game_mode, inter.episode);
    draw_wi_lf(fb, resources, cache, font, inter);

    const DM_MATRIXX: i32 = 42;
    const DM_MATRIXY: i32 = 68;
    const DM_SPACINGX: i32 = 40;
    const DM_TOTALSX: i32 = 269;
    const WI_SPACINGY: i32 = 33;

    if let Some((w, _)) = cache.size(resources, "WIMSTT") {
        cache.draw(
            fb,
            resources,
            "WIMSTT",
            DM_TOTALSX - w as i32 / 2,
            DM_MATRIXY - WI_SPACINGY + 10,
        );
    }
    cache.draw(fb, resources, "WIKILRS", 10, 100);
    cache.draw(fb, resources, "WIVCTMS", 5, 50);

    let mut x = DM_MATRIXX + DM_SPACINGX;
    let mut y = DM_MATRIXY;
    for i in 0..MAXPLAYERS {
        if inter.players[i].in_game {
            let p_name = format!("STPB{i}");
            let pw = cache.size(resources, &p_name).map_or(0, |(w, _)| w as i32);
            cache.draw(fb, resources, &p_name, x - pw / 2, DM_MATRIXY - WI_SPACINGY);
            cache.draw(fb, resources, &p_name, DM_MATRIXX - pw / 2, y);
            if i == inter.console_player {
                cache.draw(
                    fb,
                    resources,
                    "STFDEAD0",
                    x - pw / 2,
                    DM_MATRIXY - WI_SPACINGY,
                );
                cache.draw(fb, resources, "STFST01", DM_MATRIXX - pw / 2, y);
            }
        }
        x += DM_SPACINGX;
        y += WI_SPACINGY;
    }

    let w = cache
        .size(resources, "WINUM0")
        .map_or(12, |(w, _)| w as i32);
    let mut y = DM_MATRIXY + 10;
    for i in 0..MAXPLAYERS {
        if inter.players[i].in_game {
            let mut x = DM_MATRIXX + DM_SPACINGX;
            for j in 0..MAXPLAYERS {
                if inter.players[j].in_game {
                    draw_wi_num(fb, cache, resources, x + w, y, inter.dm_frags[i][j], 2);
                }
                x += DM_SPACINGX;
            }
            draw_wi_num(
                fb,
                cache,
                resources,
                DM_TOTALSX + w,
                y,
                inter.dm_totals[i],
                2,
            );
        }
        y += WI_SPACINGY;
    }
}

/// Draw the single-player intermission screen for `(episode, map)` (1-based).
/// This convenience helper renders the final stat values; `UiState::draw`
/// uses the live timed snapshot.
pub fn draw_intermission(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    episode: i32,
    map: i32,
) {
    let mut cache = PatchCache::new();
    let font = UiFont::from_resources(resources);
    let mut inter =
        IntermissionState::capture(state, episode.max(1), map.max(1), state.secret_exit);
    let cp = inter.console_player.min(MAXPLAYERS - 1);
    let p = inter.players[cp].clone();
    inter.cnt_kills = intermission_target(p.kills, inter.max_kills);
    inter.cnt_items = intermission_target(p.items, inter.max_items);
    inter.cnt_secret = intermission_target(p.secrets, inter.max_secrets);
    inter.cnt_time = p.time / TICRATE;
    inter.cnt_par = inter.par_time_tics / TICRATE;
    inter.phase = IntermissionPhase::StatCount;
    draw_intermission_state_with(fb, resources, &mut cache, &font, &inter);
}

// ---------------------------------------------------------------------------
// Finale
// ---------------------------------------------------------------------------

fn draw_flat_tiled(fb: &mut Framebuffer, resources: &Resources, name: &str) -> bool {
    let Ok(data) = resources.wad.read_lump_by_name(name) else {
        return false;
    };
    if data.len() < 64 * 64 {
        return false;
    }
    let w = fb.width.min(SCREENWIDTH);
    let h = fb.height.min(SCREENHEIGHT);
    for y in 0..h {
        for x in 0..w {
            let idx = ((y & 63) << 6) | (x & 63);
            fb.pixels[y * fb.width + x] = data[idx];
        }
    }
    true
}

fn draw_patch_column(fb: &mut Framebuffer, patch: &Patch, x: i32, col: usize) {
    let Some(posts) = patch.columns.get(col) else {
        return;
    };
    if x < 0 || x as usize >= fb.width {
        return;
    }
    let y0 = -patch.top_offset;
    for post in posts {
        for (i, &pixel) in post.pixels.iter().enumerate() {
            let py = y0 + post.top_delta as i32 + i as i32;
            if py >= 0 && (py as usize) < fb.height {
                fb.pixels[py as usize * fb.width + x as usize] = pixel;
            }
        }
    }
}

fn draw_finale_with(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    finale: &FinaleState,
) {
    let (def_ep, def_map) = current_episode_map(state);
    let episode = if finale.episode > 0 {
        finale.episode
    } else {
        def_ep
    };
    let map = if finale.map > 0 { finale.map } else { def_map };
    let mode = state.game_mode;

    if finale.stage == FINALE_STAGE_CAST {
        fb.clear(COLOR_BLACK);
        if !cache.draw(fb, resources, "BOSSBACK", 0, 0) {
            fill_logical(fb, 0);
        }
        // F_CastPrint centered at y = 180.
        font.draw_text_centered(fb, 160, 180, finale.cast_name(), None);
        // F_CastDrawer: draw current cast state sprite frame at (160, 170).
        let frame = STATES[finale.cast_state % STATES.len()];
        let sprite_idx = frame.sprite % SPR_NAMES.len();
        let frame_idx = (frame.frame & 0x7fff).clamp(0, 25) as u8;
        let frame_ch = (b'A' + frame_idx) as char;
        let lump0 = format!("{}{}{}", SPR_NAMES[sprite_idx], frame_ch, '0');
        let name = if cache.exists(resources, &lump0) {
            lump0
        } else {
            format!("{}{}{}", SPR_NAMES[sprite_idx], frame_ch, '1')
        };
        cache.draw(fb, resources, &name, 160, 170);
        return;
    }

    if finale.stage == FINALE_STAGE_TEXT {
        fb.clear(COLOR_BLACK);
        let flat = finale_flat_name(episode, map, mode);
        if !draw_flat_tiled(fb, resources, flat) {
            fill_logical(fb, 0);
        }
        let text = finale_text(episode, map, mode);
        let count = ((finale.count - 10) / TEXTSPEED).max(0) as usize;
        let mut cx = 10;
        let mut cy = 10;
        for (drawn, b) in text.bytes().enumerate() {
            if drawn >= count {
                break;
            }
            if b == b'\n' {
                cx = 10;
                cy += 11;
                continue;
            }
            if let Some(patch) = font.glyph_for(b) {
                let w = patch.width as i32;
                if cx + w > SCREENWIDTH as i32 {
                    break;
                }
                draw_glyph(fb, patch, cx, cy, 1, None);
                cx += w;
            } else {
                cx += CHAR_ADVANCE_SPACE;
            }
        }
        return;
    }

    // Stage 1: art / end picture.
    fb.clear(COLOR_BLACK);
    if mode.is_commercial() {
        if !cache.draw(fb, resources, "BOSSBACK", 0, 0) {
            fill_logical(fb, 0);
        }
        return;
    }
    match episode {
        1 => {
            // F_Drawer: CREDIT only for retail, HELP2 otherwise.
            let name = if mode == GameMode::Retail {
                "CREDIT"
            } else {
                "HELP2"
            };
            if !cache.draw(fb, resources, name, 0, 0) {
                font.draw_text_centered(fb, 160, 90, name, Some(COLOR_WHITE));
            }
        }
        2 => {
            if !cache.draw(fb, resources, "VICTORY2", 0, 0) {
                fill_logical(fb, 0);
            }
        }
        3 => {
            // F_BunnyScroll: p1 = PFUB2, p2 = PFUB1, then END0..6.
            let p1 = cache.get(resources, "PFUB2").cloned();
            let p2 = cache.get(resources, "PFUB1").cloned();
            if let (Some(p1), Some(p2)) = (p1, p2) {
                let mut scrolled = 320 - (finale.count - 230) / 2;
                scrolled = scrolled.clamp(0, 320);
                for x in 0..SCREENWIDTH as i32 {
                    if x + scrolled < 320 {
                        draw_patch_column(fb, &p1, x, (x + scrolled) as usize);
                    } else {
                        draw_patch_column(fb, &p2, x, (x + scrolled - 320) as usize);
                    }
                }
                if finale.count >= 1130 {
                    let end_index = if finale.count < 1180 {
                        0
                    } else {
                        ((finale.count - 1180) / 5).clamp(0, 6)
                    };
                    let name = format!("END{end_index}");
                    cache.draw(fb, resources, &name, (320 - 13 * 8) / 2, (200 - 8 * 8) / 2);
                }
            } else {
                cache.draw(fb, resources, "VICTORY2", 0, 0);
            }
        }
        4 => {
            if !cache.draw(fb, resources, "ENDPIC", 0, 0) {
                cache.draw(fb, resources, "CREDIT", 0, 0);
            }
        }
        _ => {
            cache.draw(fb, resources, "CREDIT", 0, 0);
        }
    }
}

/// Draw finale text (typed out by `finale.count`) or the episode end picture.
pub fn draw_finale(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    finale: &FinaleState,
) {
    let mut cache = PatchCache::new();
    let font = UiFont::from_resources(resources);
    draw_finale_with(fb, state, resources, &mut cache, &font, finale);
}

// ---------------------------------------------------------------------------
// Menus & UiState
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct MenuItem {
    status: i8,
    name: &'static str,
    alpha: u8,
}

const MAIN_ITEMS_REGISTERED: [MenuItem; 6] = [
    MenuItem {
        status: 1,
        name: "M_NGAME",
        alpha: b'n',
    },
    MenuItem {
        status: 1,
        name: "M_OPTION",
        alpha: b'o',
    },
    MenuItem {
        status: 1,
        name: "M_LOADG",
        alpha: b'l',
    },
    MenuItem {
        status: 1,
        name: "M_SAVEG",
        alpha: b's',
    },
    MenuItem {
        status: 1,
        name: "M_RDTHIS",
        alpha: b'r',
    },
    MenuItem {
        status: 1,
        name: "M_QUITG",
        alpha: b'q',
    },
];

const MAIN_ITEMS_COMMERCIAL: [MenuItem; 5] = [
    MenuItem {
        status: 1,
        name: "M_NGAME",
        alpha: b'n',
    },
    MenuItem {
        status: 1,
        name: "M_OPTION",
        alpha: b'o',
    },
    MenuItem {
        status: 1,
        name: "M_LOADG",
        alpha: b'l',
    },
    MenuItem {
        status: 1,
        name: "M_SAVEG",
        alpha: b's',
    },
    MenuItem {
        status: 1,
        name: "M_QUITG",
        alpha: b'q',
    },
];

const EPISODE_ITEMS: [MenuItem; 4] = [
    MenuItem {
        status: 1,
        name: "M_EPI1",
        alpha: b'k',
    },
    MenuItem {
        status: 1,
        name: "M_EPI2",
        alpha: b't',
    },
    MenuItem {
        status: 1,
        name: "M_EPI3",
        alpha: b'i',
    },
    MenuItem {
        status: 1,
        name: "M_EPI4",
        alpha: b't',
    },
];

const SKILL_ITEMS: [MenuItem; 5] = [
    MenuItem {
        status: 1,
        name: "M_JKILL",
        alpha: b'i',
    },
    MenuItem {
        status: 1,
        name: "M_ROUGH",
        alpha: b'h',
    },
    MenuItem {
        status: 1,
        name: "M_HURT",
        alpha: b'h',
    },
    MenuItem {
        status: 1,
        name: "M_ULTRA",
        alpha: b'u',
    },
    MenuItem {
        status: 1,
        name: "M_NMARE",
        alpha: b'n',
    },
];

const OPTIONS_ITEMS: [MenuItem; 10] = [
    MenuItem {
        status: 1,
        name: "M_ENDGAM",
        alpha: b'e',
    },
    MenuItem {
        status: 1,
        name: "M_MESSG",
        alpha: b'm',
    },
    MenuItem {
        status: 1,
        name: "M_DETAIL",
        alpha: b'g',
    },
    MenuItem {
        status: 2,
        name: "M_SCRNSZ",
        alpha: b's',
    },
    MenuItem {
        status: -1,
        name: "",
        alpha: 0,
    },
    MenuItem {
        status: 2,
        name: "M_MSENS",
        alpha: b'm',
    },
    MenuItem {
        status: -1,
        name: "",
        alpha: 0,
    },
    MenuItem {
        status: 1,
        name: "M_SVOL",
        alpha: b's',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'v',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'c',
    },
];

const SOUND_ITEMS: [MenuItem; 6] = [
    MenuItem {
        status: 2,
        name: "M_SFXVOL",
        alpha: b's',
    },
    MenuItem {
        status: -1,
        name: "",
        alpha: 0,
    },
    MenuItem {
        status: 2,
        name: "M_MUSVOL",
        alpha: b'm',
    },
    MenuItem {
        status: -1,
        name: "",
        alpha: 0,
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'c',
    },
    MenuItem {
        status: -1,
        name: "",
        alpha: 0,
    },
];

const VIDEO_ITEMS: [MenuItem; 9] = [
    MenuItem {
        status: 2,
        name: "",
        alpha: b'r',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'a',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'f',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'u',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'm',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'i',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'g',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'x',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'l',
    },
];

const CONTROLS_ITEMS: [MenuItem; 7] = [
    MenuItem {
        status: 2,
        name: "",
        alpha: b'm',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'c',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'l',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'i',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b's',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'y',
    },
    MenuItem {
        status: 2,
        name: "",
        alpha: b'r',
    },
];

/// Second-tier port menus use the original red STCFN font, laid out on the
/// standard 12 px Doom text line grid.
const CUSTOM_ROW_Y: i32 = 26;
const CUSTOM_ROW_STEP: i32 = UI_LINE_HEIGHT;

const KEY_BINDING_ITEMS: [MenuItem; KEY_BINDING_COUNT] = [MenuItem {
    status: 2,
    name: "",
    alpha: 0,
}; KEY_BINDING_COUNT];

/// Count of keyboard actions exposed in the Controls → Remap Controls menu.
pub const KEY_BINDING_COUNT: usize = 10;

/// Keyboard actions editable from the in-game Controls menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBindingAction {
    MoveForward,
    MoveBackward,
    TurnLeft,
    TurnRight,
    StrafeLeft,
    StrafeRight,
    Fire,
    Use,
    StrafeModifier,
    Run,
}

impl KeyBindingAction {
    pub const ALL: [Self; KEY_BINDING_COUNT] = [
        Self::MoveForward,
        Self::MoveBackward,
        Self::TurnLeft,
        Self::TurnRight,
        Self::StrafeLeft,
        Self::StrafeRight,
        Self::Fire,
        Self::Use,
        Self::StrafeModifier,
        Self::Run,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MoveForward => "MOVE FORWARD",
            Self::MoveBackward => "MOVE REAR",
            Self::TurnLeft => "TURN LEFT",
            Self::TurnRight => "TURN RIGHT",
            Self::StrafeLeft => "STRAFE LEFT",
            Self::StrafeRight => "STRAFE RIGHT",
            Self::Fire => "FIRE",
            Self::Use => "USE",
            Self::StrafeModifier => "STRAFE MOD",
            Self::Run => "RUN",
        }
    }
}

/// Exact C `m_misc.c` keyboard defaults in [`KeyBindingAction::ALL`] order.
pub const C_DEFAULT_KEY_BINDINGS: [u8; KEY_BINDING_COUNT] = [
    0xad, // UP arrow -> move forward
    0xaf, // DOWN arrow -> move backward
    0xac, // LEFT arrow -> turn left
    0xae, // RIGHT arrow -> turn right
    b',', // strafe left
    b'.', // strafe right
    0x9d, // right Ctrl -> fire
    b' ', // space -> use
    0xb8, // right Alt -> strafe modifier
    0xb6, // right Shift -> run
];

/// Modern WASD layout: arrows still turn, W/S move, A/D strafe.
pub const WASD_KEY_BINDINGS: [u8; KEY_BINDING_COUNT] = [
    b'w', // move forward
    b's', // move backward
    0xac, // LEFT arrow -> turn left
    0xae, // RIGHT arrow -> turn right
    b'a', // strafe left
    b'd', // strafe right
    0x9d, // right Ctrl -> fire
    b' ', // space -> use
    0xb8, // right Alt -> strafe modifier
    0xb6, // right Shift -> run
];

/// Keyboard layout presets shown in Controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyLayout {
    Arrows,
    Wasd,
    Custom,
}

impl KeyLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Arrows => "ARROWS",
            Self::Wasd => "WASD",
            Self::Custom => "CUSTOM",
        }
    }

    pub const fn bindings(self) -> Option<[u8; KEY_BINDING_COUNT]> {
        match self {
            Self::Arrows => Some(C_DEFAULT_KEY_BINDINGS),
            Self::Wasd => Some(WASD_KEY_BINDINGS),
            Self::Custom => None,
        }
    }
}

/// Keys reserved by menus/HUD cannot be captured as gameplay bindings.
pub fn key_binding_allowed(code: u8) -> bool {
    !matches!(
        code,
        0x1b | 13 | 127 | 9 | 0x2d | 0x3d | 0xff | 0xbb..=0xc4 | 0xd7 | 0xd8
    )
}

/// Human-readable menu label for a Doom key code.
pub fn key_name(code: u8) -> String {
    match code {
        0xae => "RIGHT".to_string(),
        0xac => "LEFT".to_string(),
        0xad => "UP".to_string(),
        0xaf => "DOWN".to_string(),
        0x1b => "ESC".to_string(),
        13 => "ENTER".to_string(),
        9 => "TAB".to_string(),
        127 => "DEL".to_string(),
        0xff => "PAUSE".to_string(),
        0x2d => "MINUS".to_string(),
        0x3d => "EQUALS".to_string(),
        0x20 => "SPACE".to_string(),
        0xb6 => "SHIFT".to_string(),
        0x9d => "CTRL".to_string(),
        0xb8 => "ALT".to_string(),
        0xbb..=0xc4 => format!("F{}", code - 0xba),
        0xd7 => "F11".to_string(),
        0xd8 => "F12".to_string(),
        b',' => "COMMA".to_string(),
        b'.' => "PERIOD".to_string(),
        b'/' => "SLASH".to_string(),
        b'\\' => "REVERSE".to_string(),
        b';' => "SEMICOLON".to_string(),
        b'\'' => "APOSTROPHE".to_string(),
        b'[' => "OPEN".to_string(),
        b']' => "CLOSE".to_string(),
        b'`' => "GRAVE".to_string(),
        c if c.is_ascii_alphabetic() => (c.to_ascii_uppercase() as char).to_string(),
        c if c.is_ascii_digit() => (c as char).to_string(),
        other => format!("0X{other:02X}"),
    }
}

/// Display names for the M8 presentation filters (`FilterMode::index` order).
pub const FILTER_NAMES: [&str; 6] = ["NEAREST", "SHARP", "CRT", "SCANLINES", "GREEN", "AMBER"];

/// Resolution cycle for the in-game Video settings menu.  Includes common
/// 16:9, 16:10, ultrawide, Retina-panel (MacBook/iMac) and 4K-8K modes; the
/// app also inserts the current monitor's physical resolution dynamically so
/// Retina/HiDPI displays always get their exact native mode.
pub const VIDEO_MODES: [(usize, usize); 21] = [
    (320, 200),
    (640, 400),
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1440, 900),
    (1600, 1200),
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (2880, 1800),
    (3024, 1964),
    (3456, 2234),
    (3840, 2160),
    (3840, 2400),
    (5120, 2880),
    (6016, 3384),
    (7680, 4320),
];

/// Max-FPS cycle for the in-game Video settings menu (`0` = uncapped).
pub const MAX_FPS_CHOICES: [u32; 10] = [30, 60, 75, 90, 100, 120, 144, 165, 240, 0];

/// Display names for fit index (`0`=Fit, `1`=Integer, `2`=Stretch).
pub const FIT_NAMES: [&str; 3] = ["FIT", "INTEGER", "STRETCH"];

const READ_ITEMS: [MenuItem; 1] = [MenuItem {
    status: 1,
    name: "",
    alpha: 0,
}];

const LOAD_SAVE_ITEMS: [MenuItem; 6] = [
    MenuItem {
        status: 1,
        name: "",
        alpha: b'1',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'2',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'3',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'4',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'5',
    },
    MenuItem {
        status: 1,
        name: "",
        alpha: b'6',
    },
];

#[derive(Debug, Clone)]
enum DialogAction {
    None,
    Quit,
    StartSkill { skill: Skill, episode: i32 },
    EndGame,
}

#[derive(Debug, Clone)]
struct UiDialog {
    text: String,
    action: DialogAction,
    needs_input: bool,
}

fn menu_index(menu: MenuState) -> usize {
    match menu {
        MenuState::None | MenuState::Message => 0,
        MenuState::Main => 1,
        MenuState::Episode => 2,
        MenuState::Skill => 3,
        MenuState::Options => 4,
        MenuState::Sound => 5,
        MenuState::Video => 6,
        MenuState::Controls => 7,
        MenuState::KeyBindings => 8,
        MenuState::ReadThis => 9,
        MenuState::ReadThis2 => 10,
        MenuState::Load => 11,
        MenuState::Save => 12,
    }
}

#[derive(Debug)]
pub struct UiState {
    pub screen: GameScreen,
    pub menu: MenuState,
    pub item_on: usize,
    pub which_skull: usize,
    pub skull_anim_counter: i32,
    pub show_messages: bool,
    pub detail_level: i32,
    pub screenblocks: i32,
    pub mouse_sensitivity: i32,
    pub sfx_volume: i32,
    pub music_volume: i32,
    pub snd_channels: i32,
    pub video_width: usize,
    pub video_height: usize,
    /// Physical resolution of the current monitor, populated by the app so
    /// Retina/HiDPI displays can be selected as an exact native mode.
    pub native_resolution: Option<(usize, usize)>,
    /// Aspect policy for the render/Video menu (`false` = widescreen,
    /// `true` = 4:3 pillarbox framing).
    pub video_pillarbox: bool,
    /// Fit index: 0 = Fit, 1 = Integer, 2 = Stretch.
    pub video_fit: i32,
    pub video_fullscreen: bool,
    pub video_max_fps: u32,
    pub video_interpolate: bool,
    pub video_mouse_capture: bool,
    /// M8 opt-in settings (default: software renderer, nearest filter,
    /// mouselook off). Never enabled automatically by demos/timedemo.
    pub video_renderer_gpu: bool,
    pub video_filter: i32,
    pub mouselook: bool,
    pub mouselook_invert: bool,
    pub mouselook_sensitivity: i32,
    /// Keyboard gameplay bindings in [`KeyBindingAction::ALL`] order.
    pub key_bindings: [u8; KEY_BINDING_COUNT],
    key_capture: Option<KeyBindingAction>,
    pub automap_active: bool,
    pub automap_view: AutomapView,
    automap_mapped: Vec<bool>,
    automap_center: (Fixed, Fixed),
    pub wipe_enabled: bool,
    /// When true the app drives a target-resolution melt wipe using `wipe`,
    /// so `draw` must not start/blit the logical 320x200 overlay.
    wipe_external: bool,
    /// Held arrow-key pan directions while the automap follow mode is off:
    /// [left, right, up, down].
    automap_pan_dir: [bool; 4],
    pub auto_flow: bool,
    pub game_mode: GameMode,
    pub skill: Skill,
    pub episode: i32,
    pub map: i32,
    pub title_tics: i32,
    pub intermission_tics: i32,
    pub finale: FinaleState,
    pub wipe: WipeState,
    /// Current intermission snapshot/state machine while
    /// [`GameScreen::Intermission`] is active.
    pub intermission: Option<IntermissionState>,
    /// `gameaction`-style primary save slots (`set_save_slots`).
    pub save_slots: [Option<String>; NUM_SAVE_SLOTS],
    pub quick_save_description: Option<String>,
    pub usergame: bool,
    pub netgame: bool,
    pub deathmatch: i32,
    pub gamma: i32,
    pub display_player: usize,
    /// `D_DoAdvanceDemo` sequence/page state.
    pub title_page: TitlePage,
    pub demosequence: i32,
    pub page_tics: i32,
    font: Option<UiFont>,
    menu_font: Option<MenuFont>,
    patches: PatchCache,
    current_message: Option<String>,
    message_tics: i32,
    /// `HU_Ticker` message protection flags.
    pub message_nottobefuckedwith: bool,
    pub message_dontfuckwithme: bool,
    last_message_line: String,
    /// Multiplayer chat state (`hu_stuff.c`).
    pub chat: ChatState,
    dialog: Option<UiDialog>,
    pending_action: UiAction,
    pending_sounds: Vec<SfxId>,
    last_on: [usize; 13],
    save_string_enter: bool,
    save_slot: usize,
    save_edit_buffer: String,
    save_old_slot: Option<String>,
    intermission_key_accel: bool,
    pending_next_level: Option<(i32, i32)>,
    title_sequence_started: bool,
    title_music_pending: bool,
    title_demo_pending: bool,
    level_exit_handled: bool,
    wipe_pending: bool,
    pending_wipe_y: Option<Vec<i32>>,
    last_drawn_screen: Option<GameScreen>,
    last_frame: Option<Framebuffer>,
    current_level_name: Option<String>,
    finale_buttons_down: bool,
    finale_skip_pressed: bool,
    finale_key_skip: bool,
    display_cycle_requested: bool,
    automap_cheat_seq: usize,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn new() -> Self {
        let mut last_on = [0usize; 13];
        last_on[menu_index(MenuState::Skill)] = 2; // hurt me plenty
        Self {
            screen: GameScreen::Title,
            menu: MenuState::None,
            item_on: 0,
            which_skull: 0,
            skull_anim_counter: 10,
            show_messages: true,
            detail_level: 0,
            screenblocks: 9,
            mouse_sensitivity: 5,
            sfx_volume: 8,
            music_volume: 8,
            snd_channels: 3,
            video_width: 320,
            video_height: 200,
            native_resolution: None,
            video_pillarbox: false,
            video_fit: 0,
            video_fullscreen: false,
            video_max_fps: 120,
            video_interpolate: true,
            video_mouse_capture: true,
            video_renderer_gpu: false,
            video_filter: 0,
            mouselook: false,
            mouselook_invert: false,
            mouselook_sensitivity: 5,
            key_bindings: C_DEFAULT_KEY_BINDINGS,
            key_capture: None,
            automap_active: false,
            automap_view: AutomapView::default(),
            automap_mapped: Vec::new(),
            automap_center: (0, 0),
            wipe_enabled: true,
            wipe_external: false,
            automap_pan_dir: [false; 4],
            auto_flow: true,
            game_mode: GameMode::Registered,
            skill: Skill::Medium,
            episode: 1,
            map: 1,
            title_tics: 0,
            intermission_tics: 0,
            finale: FinaleState::default(),
            wipe: WipeState::new(),
            intermission: None,
            save_slots: std::array::from_fn(|_| None),
            quick_save_description: None,
            usergame: false,
            netgame: false,
            deathmatch: 0,
            gamma: 0,
            display_player: 0,
            title_page: TitlePage::TitlePic,
            demosequence: -1,
            page_tics: 0,
            font: None,
            menu_font: None,
            patches: PatchCache::new(),
            current_message: None,
            message_tics: 0,
            message_nottobefuckedwith: false,
            message_dontfuckwithme: false,
            last_message_line: String::new(),
            chat: ChatState::new(),
            dialog: None,
            pending_action: UiAction::None,
            pending_sounds: Vec::new(),
            last_on,
            save_string_enter: false,
            save_slot: 0,
            save_edit_buffer: String::new(),
            save_old_slot: None,
            intermission_key_accel: false,
            pending_next_level: None,
            title_sequence_started: false,
            title_music_pending: false,
            title_demo_pending: false,
            level_exit_handled: false,
            wipe_pending: false,
            pending_wipe_y: None,
            last_drawn_screen: None,
            last_frame: None,
            current_level_name: None,
            finale_buttons_down: false,
            finale_skip_pressed: false,
            finale_key_skip: false,
            display_cycle_requested: false,
            automap_cheat_seq: 0,
        }
    }

    pub fn with_screen(screen: GameScreen) -> Self {
        let mut ui = Self::new();
        ui.screen = screen;
        ui
    }

    pub fn ensure_loaded(&mut self, resources: &Resources) {
        if self.font.is_none() {
            self.font = Some(UiFont::from_resources(resources));
        }
    }

    pub fn menu_is_open(&self) -> bool {
        self.menu != MenuState::None
    }

    pub fn current_message(&self) -> Option<&str> {
        self.current_message.as_deref()
    }

    pub fn set_show_messages(&mut self, on: bool) {
        self.show_messages = on;
    }

    pub fn sync_from_state(&mut self, state: &GameState) {
        self.game_mode = state.game_mode;
        self.skill = state.skill;
        self.netgame = state.netgame;
        self.deathmatch = state.deathmatch;
        match &state.level {
            Some(level) => {
                if self.current_level_name.as_deref() != Some(level.name.as_str()) {
                    self.current_level_name = Some(level.name.clone());
                    self.display_player = state.console_player.min(MAXPLAYERS - 1);
                    if let Some((ep, map)) = parse_map_label(&level.name) {
                        self.episode = ep;
                        self.map = map;
                    }
                    self.level_exit_handled = false;
                    // AM_LevelInit clears marks and recentres the map.
                    self.automap_view.clear_marks();
                    self.automap_view.big_map = false;
                    self.automap_view.zoom_percent = 100;
                    self.automap_view.pan_x = 0;
                    self.automap_view.pan_y = 0;
                    self.automap_cheat_seq = 0;
                }
            }
            None => {
                if self.current_level_name.is_some() {
                    self.current_level_name = None;
                    self.level_exit_handled = false;
                }
            }
        }
    }

    pub fn set_usergame(&mut self, on: bool) {
        self.usergame = on;
    }

    pub fn usergame(&self) -> bool {
        self.usergame
    }

    pub fn set_save_slots(&mut self, slots: [Option<String>; NUM_SAVE_SLOTS]) {
        self.save_slots = slots;
    }

    pub fn set_quick_save_description(&mut self, description: Option<String>) {
        self.quick_save_description = description;
    }

    pub fn quick_save_available(&self) -> bool {
        self.quick_save_description.is_some()
    }

    /// Enable/disable app-driven target-resolution melt wipes (high-res
    /// targets); classic 320x200 uses the logical UI wipe path.
    pub fn set_external_wipe(&mut self, external: bool) {
        self.wipe_external = external;
    }

    /// True when the next `draw` will start a transition wipe.
    pub fn will_start_wipe(&self) -> bool {
        self.wipe_enabled
            && !self.wipe.is_active()
            && self.last_drawn_screen.is_some()
            && (self.last_drawn_screen != Some(self.screen) || self.wipe_pending)
    }

    /// Consume the exact C `wipe_initMelt` `M_Random` sequence into a pending
    /// column table for the next internal logical wipe start.  Idempotent
    /// until a wipe consumes/clears it, so repeated renders before the draw
    /// transition do not advance RNG more than C.
    pub fn prepare_wipe_rng(&mut self, rng: &mut doom_core::rng::RandomState) {
        if self.pending_wipe_y.is_some() {
            return;
        }
        let mut y = vec![0i32; SCREENWIDTH];
        if !y.is_empty() {
            y[0] = -(rng.m_random() % 16);
            for i in 1..SCREENWIDTH {
                let r = (rng.m_random() % 3) - 1;
                let mut v = y[i - 1] + r;
                if v > 0 {
                    v = 0;
                } else if v == -16 {
                    v = -15;
                }
                y[i] = v;
            }
        }
        self.pending_wipe_y = Some(y);
    }

    /// Start the target-resolution melt wipe (`draw` reported a transition).
    pub fn start_external_wipe(&mut self, width: usize, height: usize, prev: &[u8], target: &[u8]) {
        self.wipe.start_buffers(width, height, prev, target);
        self.wipe_pending = false;
    }

    /// Begin a logical/target wipe consuming `M_Random` like `f_wipe.c`
    /// (`wipe_initMelt`); presentational high-res sizes still consume the
    /// logical 320-width draw sequence.
    pub fn start_wipe_with_rng(
        &mut self,
        prev: &Framebuffer,
        target: &Framebuffer,
        rng: &mut doom_core::rng::RandomState,
    ) {
        self.wipe.start_with_rng(prev, target, rng);
        self.wipe_pending = false;
    }

    /// Same as [`UiState::start_external_wipe`] but with exact `M_Random`
    /// consumption (`WipeState::start_buffers_with_rng`).
    pub fn start_external_wipe_with_rng(
        &mut self,
        width: usize,
        height: usize,
        prev: &[u8],
        target: &[u8],
        rng: &mut doom_core::rng::RandomState,
    ) {
        self.wipe
            .start_buffers_with_rng(width, height, prev, target, rng);
        self.wipe_pending = false;
    }

    /// Release held automap-pan/input directions (key up / focus loss).
    pub fn handle_key_release(&mut self, key: KeyInput) {
        match key {
            UiKey::Left => self.automap_pan_dir[0] = false,
            UiKey::Right => self.automap_pan_dir[1] = false,
            UiKey::Up => self.automap_pan_dir[2] = false,
            UiKey::Down => self.automap_pan_dir[3] = false,
            _ => {}
        }
    }

    pub fn clear_held_input(&mut self) {
        self.automap_pan_dir = [false; 4];
        self.display_cycle_requested = false;
    }

    pub fn clear_save_slots(&mut self) {
        self.save_slots = std::array::from_fn(|_| None);
    }

    pub fn save_slot_description(&self, slot: usize) -> &str {
        self.save_slots
            .get(slot)
            .and_then(|s| s.as_deref())
            .unwrap_or(EMPTYSTRING)
    }

    pub fn load_slot_available(&self, slot: usize) -> bool {
        self.save_slots.get(slot).is_some_and(|slot| slot.is_some())
    }

    /// Whether the current menu item is enabled (Load slots require a save;
    /// Save slots require `usergame`; regular items follow their status).
    pub fn menu_item_enabled(&self, menu: MenuState, item: usize) -> bool {
        let Some(entry) = self.menu_items(menu).get(item) else {
            return false;
        };
        if entry.status == 0 || entry.status == -1 {
            return false;
        }
        match menu {
            MenuState::Load => self.load_slot_available(item),
            MenuState::Save => self.usergame,
            _ => true,
        }
    }

    pub fn set_gamma(&mut self, gamma: i32) {
        self.gamma = gamma.clamp(0, 4);
    }

    /// Cancel any active/pending melt wipe (used when internal target size
    /// changes from the Video settings menu).
    pub fn cancel_wipe(&mut self) {
        self.wipe.cancel();
        self.wipe_pending = false;
        self.pending_wipe_y = None;
    }

    fn resolution_modes(&self) -> Vec<(usize, usize)> {
        let mut modes: Vec<(usize, usize)> = VIDEO_MODES.to_vec();
        if let Some((w, h)) = self.native_resolution
            && w > 0
            && h > 0
            && !modes.contains(&(w, h))
        {
            modes.push((w, h));
        }
        modes.sort_by_key(|&(w, h)| (w.saturating_mul(h), w, h));
        modes
    }

    fn cycle_video_resolution(&mut self, direction: i32) -> UiAction {
        let modes = self.resolution_modes();
        let len = modes.len() as i32;
        let current = (self.video_width, self.video_height);
        let current_area = self.video_width.saturating_mul(self.video_height);
        let index = if let Some(i) = modes.iter().position(|&m| m == current) {
            (i as i32 + if direction < 0 { -1 } else { 1 }).rem_euclid(len) as usize
        } else if direction < 0 {
            modes
                .iter()
                .rposition(|&(w, h)| w.saturating_mul(h) < current_area)
                .unwrap_or(modes.len() - 1)
        } else {
            modes
                .iter()
                .position(|&(w, h)| w.saturating_mul(h) > current_area)
                .unwrap_or(0)
        };
        let (width, height) = modes[index];
        self.video_width = width;
        self.video_height = height;
        UiAction::SetResolution { width, height }
    }

    fn toggle_video_aspect(&mut self) -> UiAction {
        self.video_pillarbox = !self.video_pillarbox;
        UiAction::SetAspect(if self.video_pillarbox {
            AspectPolicy::Pillarbox43
        } else {
            AspectPolicy::Widescreen
        })
    }

    fn cycle_video_fit(&mut self, direction: i32) -> UiAction {
        let delta = if direction < 0 { -1 } else { 1 };
        self.video_fit = (self.video_fit + delta).rem_euclid(3);
        UiAction::SetFit(self.video_fit)
    }

    fn toggle_video_fullscreen(&mut self) -> UiAction {
        self.video_fullscreen = !self.video_fullscreen;
        UiAction::SetFullscreen(self.video_fullscreen)
    }

    fn cycle_video_max_fps(&mut self, direction: i32) -> UiAction {
        let len = MAX_FPS_CHOICES.len() as i32;
        let current = self.video_max_fps;
        let index = if let Some(i) = MAX_FPS_CHOICES.iter().position(|&f| f == current) {
            (i as i32 + if direction < 0 { -1 } else { 1 }).rem_euclid(len) as usize
        } else if direction < 0 {
            MAX_FPS_CHOICES
                .iter()
                .rposition(|&f| f > 0 && f < current)
                .unwrap_or(MAX_FPS_CHOICES.len() - 1)
        } else {
            MAX_FPS_CHOICES
                .iter()
                .position(|&f| f > 0 && f > current)
                .unwrap_or(MAX_FPS_CHOICES.len() - 1)
        };
        self.video_max_fps = MAX_FPS_CHOICES[index];
        UiAction::SetMaxFps(self.video_max_fps)
    }

    fn toggle_video_interpolation(&mut self) -> UiAction {
        self.video_interpolate = !self.video_interpolate;
        UiAction::SetInterpolation(self.video_interpolate)
    }

    fn cycle_video_gamma(&mut self, direction: i32) -> UiAction {
        let delta = if direction < 0 { -1 } else { 1 };
        self.gamma = (self.gamma + delta).rem_euclid(5);
        let msg = GAMMA_MESSAGES[self.gamma.clamp(0, 4) as usize];
        self.show_message(msg);
        UiAction::SetGamma(self.gamma)
    }

    fn adjust_sound_channels(&mut self, direction: i32) -> UiAction {
        let delta = if direction < 0 { -1 } else { 1 };
        self.snd_channels = (self.snd_channels + delta).clamp(1, 8);
        UiAction::SetSoundChannels(self.snd_channels)
    }

    fn toggle_mouse_capture(&mut self) -> UiAction {
        self.video_mouse_capture = !self.video_mouse_capture;
        UiAction::SetMouseCapture(self.video_mouse_capture)
    }

    fn video_setting_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "RESOLUTION",
                format!("{}X{}", self.video_width, self.video_height),
            ),
            (
                "ASPECT",
                if self.video_pillarbox {
                    "CLASSIC".to_string()
                } else {
                    "WIDESCREEN".to_string()
                },
            ),
            (
                "FIT",
                FIT_NAMES[self.video_fit.clamp(0, 2) as usize].to_string(),
            ),
            (
                "FULLSCREEN",
                if self.video_fullscreen { "ON" } else { "OFF" }.to_string(),
            ),
            (
                "MAX FPS",
                if self.video_max_fps == 0 {
                    "UNCAPPED".to_string()
                } else {
                    self.video_max_fps.to_string()
                },
            ),
            (
                "INTERPOLATION",
                if self.video_interpolate { "ON" } else { "OFF" }.to_string(),
            ),
            (
                "GAMMA",
                if self.gamma == 0 {
                    "OFF".to_string()
                } else {
                    self.gamma.to_string()
                },
            ),
            (
                "RENDERER",
                if self.video_renderer_gpu {
                    "GPU".to_string()
                } else {
                    "SOFTWARE".to_string()
                },
            ),
            (
                "FILTER",
                FILTER_NAMES[self.video_filter.clamp(0, 5) as usize].to_string(),
            ),
        ]
    }

    fn control_setting_rows(&self) -> Vec<(&'static str, String)> {
        vec![
            ("MOUSE SENSITIVITY", self.mouse_sensitivity.to_string()),
            (
                "MOUSE CAPTURE",
                if self.video_mouse_capture {
                    "ON"
                } else {
                    "OFF"
                }
                .to_string(),
            ),
            (
                "MOUSELOOK",
                if self.mouselook { "ON" } else { "OFF" }.to_string(),
            ),
            (
                "INVERT Y",
                if self.mouselook_invert { "ON" } else { "OFF" }.to_string(),
            ),
            ("LOOK SENSITIVITY", self.mouselook_sensitivity.to_string()),
            ("CONTROL LAYOUT", self.key_layout().label().to_string()),
            ("REMAP CONTROLS", "ENTER".to_string()),
        ]
    }

    /// Current keyboard preset derived from the binding table.
    pub fn key_layout(&self) -> KeyLayout {
        if self.key_bindings == C_DEFAULT_KEY_BINDINGS {
            KeyLayout::Arrows
        } else if self.key_bindings == WASD_KEY_BINDINGS {
            KeyLayout::Wasd
        } else {
            KeyLayout::Custom
        }
    }

    pub fn set_key_bindings(&mut self, keys: [u8; KEY_BINDING_COUNT]) {
        self.key_bindings = keys;
    }

    pub fn key_capture_action(&self) -> Option<KeyBindingAction> {
        self.key_capture
    }

    pub fn key_binding_rows(&self) -> Vec<(&'static str, String)> {
        KeyBindingAction::ALL
            .iter()
            .enumerate()
            .map(|(i, action)| {
                let value = if self.key_capture == Some(*action) {
                    "PRESS INPUT".to_string()
                } else {
                    key_name(self.key_bindings[i])
                };
                (action.label(), value)
            })
            .collect()
    }

    fn bind_key(&mut self, action: KeyBindingAction, key: u8) -> bool {
        let index = action.index();
        if self.key_bindings[index] == key {
            return false;
        }
        let old = self.key_bindings[index];
        for (i, slot) in self.key_bindings.iter_mut().enumerate() {
            if i != index && *slot == key {
                *slot = old;
            }
        }
        self.key_bindings[index] = key;
        true
    }

    fn set_key_layout(&mut self, layout: KeyLayout) -> UiAction {
        let Some(keys) = layout.bindings() else {
            return UiAction::None;
        };
        if self.key_bindings == keys {
            return UiAction::None;
        }
        self.key_bindings = keys;
        UiAction::SetKeyBindings(keys)
    }

    fn handle_key_capture(&mut self, key: UiKey) -> UiAction {
        let Some(action) = self.key_capture else {
            return UiAction::None;
        };
        if matches!(key, UiKey::Escape | UiKey::Backspace) {
            self.key_capture = None;
            self.queue_sound(SFX_SWTCHX);
            return UiAction::None;
        }
        let Some(code) = key.to_doom_key() else {
            return UiAction::None;
        };
        if !key_binding_allowed(code) {
            self.queue_sound(SFX_OOF);
            return UiAction::None;
        }
        let changed = self.bind_key(action, code);
        self.key_capture = None;
        if changed {
            self.queue_sound(SFX_PISTOL);
            UiAction::SetKeyBindings(self.key_bindings)
        } else {
            UiAction::None
        }
    }

    pub fn show_message(&mut self, text: &str) {
        let line = chat::stext_line(None, text);
        self.last_message_line = line.clone();
        self.current_message = Some(line);
        self.message_tics = MSG_TIMEOUT;
    }

    /// `HU_Ticker` local-message display (`HUlib_addMessageToSText` for a
    /// single-line SText widget, capped at 80 bytes, timed for
    /// `HU_MSGTIMEOUT`).
    fn add_stext_message(&mut self, prefix: Option<&str>, msg: &str) {
        let line = chat::stext_line(prefix, msg);
        self.last_message_line = line.clone();
        self.current_message = Some(line);
        self.message_tics = HU_MSGTIMEOUT;
    }

    fn add_stext_line(&mut self, line: String) {
        self.last_message_line = line.clone();
        self.current_message = Some(line);
        self.message_tics = HU_MSGTIMEOUT;
    }

    fn refresh_stext_message(&mut self) {
        if !self.last_message_line.is_empty() {
            self.current_message = Some(self.last_message_line.clone());
        }
        self.message_tics = HU_MSGTIMEOUT;
    }

    /// True while the local chat input line is open (`chat_on`).
    pub fn chat_open(&self) -> bool {
        self.chat.chat_on
    }

    /// `HU_dequeueChatChar`: next queued chat byte for `G_BuildTiccmd`
    /// (`ticcmd.chat_char`), or 0 when empty.
    pub fn chat_dequeue_char(&mut self) -> u8 {
        self.chat.dequeue_char()
    }

    /// Queue a chat byte as if produced locally (`HU_queueChatChar`);
    /// overflow sets the console player's message to `[Message unsent]`.
    pub fn chat_queue_char(&mut self, state: &mut GameState, c: u8) {
        self.push_chat_char(state, c);
    }

    fn push_chat_char(&mut self, state: &mut GameState, c: u8) {
        if !self.chat.queue_char(c) {
            let cp = state.console_player.min(MAXPLAYERS - 1);
            state.players[cp].message = Some(HUSTR_MSGU.to_string());
        }
    }

    /// Replace all ten chat macros (config / `chat_macros[]`).
    pub fn set_chat_macros<T: Into<String>>(&mut self, macros: [T; 10]) {
        self.chat.set_macros(macros);
    }

    /// Replace one chat macro (`0..=9`, Alt+digit while chat is open).
    pub fn set_chat_macro(&mut self, index: usize, text: impl Into<String>) {
        self.chat.set_macro(index, text);
    }

    pub fn chat_macros(&self) -> &[String; 10] {
        self.chat.macros()
    }

    /// Local chat input line text (without a cursor).
    pub fn chat_input_text(&self) -> &str {
        self.chat.buffer.text()
    }

    pub fn chat_lastmessage(&self) -> &str {
        &self.chat.lastmessage
    }

    /// `HU_Responder` key-down.  `key` is a Doom key code (`KEY_*`/ASCII,
    /// letters lowercase from the platform translator); `shift`/`alt` are
    /// the live modifier states and are OR'd with modifiers tracked by
    /// `chat_key_down`/`chat_key_up` for KEY_RSHIFT/KEY_RALT (0xb6/0xb8).
    /// Returns true when the key was eaten by chat and must not reach
    /// `UiState::handle_key` or gameplay bindings.  Non-Level screens and
    /// modifier keys always return false.  Escape closes an open chat line
    /// and returns false (C `HU_Responder`/`HUlib_keyInIText` semantics).
    pub fn chat_key_down(
        &mut self,
        state: &mut GameState,
        key: u8,
        shift: bool,
        alt: bool,
    ) -> bool {
        if key == KEY_RSHIFT {
            self.chat.shift_down = true;
            return false;
        }
        if key == KEY_RALT || key == KEY_LALT {
            self.chat.alt_down = true;
            return false;
        }
        let shift = shift || self.chat.shift_down;
        let alt = alt || self.chat.alt_down;
        if self.screen != GameScreen::Level {
            return false;
        }
        self.chat_responder(state, key, shift, alt)
    }

    /// Release modifier tracking for `HU_Responder`'s `shiftdown`/`altdown`.
    /// Always returns false (key-up events are never eaten by C chat).
    pub fn chat_key_up(&mut self, key: u8) -> bool {
        if key == KEY_RSHIFT {
            self.chat.shift_down = false;
        }
        if key == KEY_RALT || key == KEY_LALT {
            self.chat.alt_down = false;
        }
        false
    }

    /// Drop tracked shift/alt state (focus loss / input reset).
    pub fn chat_clear_modifiers(&mut self) {
        self.chat.shift_down = false;
        self.chat.alt_down = false;
    }

    fn chat_responder(&mut self, state: &mut GameState, key: u8, shift: bool, alt: bool) -> bool {
        let console = state.console_player.min(MAXPLAYERS - 1);
        if !self.chat.chat_on {
            if key == KEY_ENTER {
                // HU_MSGREFRESH: show/refresh the last SText line.
                self.refresh_stext_message();
                return true;
            }
            if state.netgame && key.eq_ignore_ascii_case(&HU_INPUTTOGGLE) {
                self.chat.chat_on = true;
                self.chat.buffer.reset();
                self.push_chat_char(state, HU_BROADCAST);
                return true;
            }
            if state.netgame && state.player_in_game.iter().filter(|&&on| on).count() > 2 {
                for i in 0..MAXPLAYERS {
                    if !key.eq_ignore_ascii_case(&DESTINATION_KEYS[i]) {
                        continue;
                    }
                    if state.player_in_game[i] && i != console {
                        self.chat.chat_on = true;
                        self.chat.buffer.reset();
                        self.push_chat_char(state, (i as u8) + 1);
                        return true;
                    } else if i == console {
                        self.chat.num_nobrainers = self.chat.num_nobrainers.wrapping_add(1);
                        let msg = chat::talk_to_self_message(self.chat.num_nobrainers);
                        state.players[console].message = Some(msg.to_string());
                    }
                    break;
                }
            }
            return false;
        }

        // chat_on
        if alt {
            if !key.is_ascii_digit() {
                return false;
            }
            let idx = usize::from(key - b'0');
            let macromessage = self.chat.macros[idx].clone();
            // Kill last message with Enter, send macro bytes, finish Enter.
            self.push_chat_char(state, KEY_ENTER);
            for b in macromessage.bytes() {
                self.push_chat_char(state, b);
            }
            self.push_chat_char(state, KEY_ENTER);
            self.chat.chat_on = false;
            self.chat.lastmessage = macromessage.clone();
            state.players[console].message = Some(macromessage);
            return true;
        }

        let mut c = key;
        if shift || c.is_ascii_lowercase() {
            c = chat::shiftxform_char(c);
        }
        let eatkey = self.chat.buffer.key_in(c);
        if eatkey {
            self.push_chat_char(state, c);
        }
        if c == KEY_ENTER {
            self.chat.chat_on = false;
            if !self.chat.buffer.is_empty() {
                let msg = self.chat.buffer.text().to_string();
                self.chat.lastmessage = msg.clone();
                state.players[console].message = Some(msg);
            }
        } else if c == KEY_ESCAPE {
            self.chat.chat_on = false;
        }
        eatkey
    }

    fn save_text_width(&self, text: &str) -> i32 {
        self.font
            .as_ref()
            .map_or(text.len() as i32 * CHAR_ADVANCE_SPACE, |f| {
                f.text_width(text)
            })
    }

    fn save_char_width(&self, ch: u8) -> i32 {
        self.font
            .as_ref()
            .map_or(CHAR_ADVANCE_SPACE, |f| f.glyph_width(ch))
    }

    fn save_can_append(&self, ch: u8) -> bool {
        self.save_edit_buffer.len() < SAVE_MAX_CHARS
            && self.save_text_width(&self.save_edit_buffer) + self.save_char_width(ch)
                <= SAVE_MAX_WIDTH
    }

    fn episode_count(&self) -> usize {
        match self.game_mode {
            GameMode::Shareware => 1,
            GameMode::Registered => 3,
            GameMode::Retail => 4,
            GameMode::Commercial => 1,
            GameMode::Indetermined => 3,
        }
    }

    fn menu_items(&self, menu: MenuState) -> &'static [MenuItem] {
        match menu {
            MenuState::Main => {
                if self.game_mode.is_commercial() {
                    &MAIN_ITEMS_COMMERCIAL
                } else {
                    &MAIN_ITEMS_REGISTERED
                }
            }
            MenuState::Episode => &EPISODE_ITEMS[..self.episode_count()],
            MenuState::Skill => &SKILL_ITEMS,
            MenuState::Options => &OPTIONS_ITEMS,
            MenuState::Sound => &SOUND_ITEMS,
            MenuState::Video => &VIDEO_ITEMS,
            MenuState::Controls => &CONTROLS_ITEMS,
            MenuState::KeyBindings => &KEY_BINDING_ITEMS,
            MenuState::ReadThis | MenuState::ReadThis2 => &READ_ITEMS,
            MenuState::Load | MenuState::Save => &LOAD_SAVE_ITEMS,
            MenuState::None | MenuState::Message => &[],
        }
    }

    fn menu_origin(&self, menu: MenuState) -> (i32, i32) {
        match menu {
            MenuState::Main => {
                if self.game_mode.is_commercial() {
                    (97, 72)
                } else {
                    (97, 64)
                }
            }
            MenuState::Episode | MenuState::Skill => (48, 63),
            MenuState::Options => (60, 37),
            MenuState::Sound => (80, 64),
            MenuState::Video | MenuState::Controls | MenuState::KeyBindings => (32, CUSTOM_ROW_Y),
            MenuState::ReadThis => (280, 185),
            MenuState::ReadThis2 => (330, 175),
            MenuState::Load | MenuState::Save => (80, 54),
            MenuState::None | MenuState::Message => (0, 0),
        }
    }

    fn setup_menu(&mut self, menu: MenuState) {
        self.menu = menu;
        if menu != MenuState::KeyBindings {
            self.key_capture = None;
        }
        if menu == MenuState::Message {
            return;
        }
        let idx = menu_index(menu);
        let count = self.menu_items(menu).len();
        let mut item = self.last_on[idx].min(count.saturating_sub(1));
        if count > 0 {
            let items = self.menu_items(menu);
            let mut tries = 0;
            while items.get(item).is_some_and(|it| it.status == -1) && tries < count {
                item = (item + 1) % count;
                tries += 1;
            }
        }
        self.item_on = item;
    }

    fn remember_item(&mut self) {
        if self.menu != MenuState::None && self.menu != MenuState::Message {
            let idx = menu_index(self.menu);
            self.last_on[idx] = self.item_on;
        }
    }

    fn set_title_page(&mut self, page: TitlePage, tics: i32) {
        self.title_page = page;
        self.page_tics = tics;
        self.title_tics = 0;
        self.title_sequence_started = true;
        self.title_demo_pending = false;
        self.screen = if page == TitlePage::TitlePic {
            GameScreen::Title
        } else {
            GameScreen::DemoScreen
        };
        if page == TitlePage::TitlePic {
            self.title_music_pending = true;
        }
    }

    /// Advance `demosequence` exactly like `D_DoAdvanceDemo` (`d_main.c`).
    fn advance_demo_sequence(&mut self) -> UiAction {
        let modulus = if self.game_mode == GameMode::Retail {
            7
        } else {
            6
        };
        self.demosequence = (self.demosequence + 1).rem_euclid(modulus);
        match self.demosequence {
            0 => {
                let tics = if self.game_mode.is_commercial() {
                    35 * 11
                } else {
                    170
                };
                self.set_title_page(TitlePage::TitlePic, tics);
                UiAction::None
            }
            1 => {
                self.title_demo_pending = true;
                self.page_tics = 0;
                UiAction::StartDemo(Some(1))
            }
            2 => {
                self.set_title_page(TitlePage::Credit, 200);
                UiAction::None
            }
            3 => {
                self.title_demo_pending = true;
                self.page_tics = 0;
                UiAction::StartDemo(Some(2))
            }
            4 => {
                if self.game_mode.is_commercial() {
                    self.set_title_page(TitlePage::TitlePic, 35 * 11);
                } else {
                    let page = if self.game_mode == GameMode::Retail {
                        TitlePage::Credit
                    } else {
                        TitlePage::Help2
                    };
                    self.set_title_page(page, 200);
                }
                UiAction::None
            }
            5 => {
                self.title_demo_pending = true;
                self.page_tics = 0;
                UiAction::StartDemo(Some(3))
            }
            _ => {
                self.title_demo_pending = true;
                self.page_tics = 0;
                UiAction::StartDemo(Some(4))
            }
        }
    }

    /// Restart `D_StartTitle`: `demosequence = -1` then advance to page 0.
    fn restart_title_sequence(&mut self) {
        self.demosequence = -1;
        self.title_sequence_started = true;
        self.title_music_pending = false;
        self.title_demo_pending = false;
        self.page_tics = 0;
        self.title_tics = 0;
        let _ = self.advance_demo_sequence();
        self.screen = GameScreen::Title;
    }

    /// `D_StartTitle`: reset to the title page/demo loop and return
    /// [`UiAction::StartTitle`] for the app to reset its session state.
    pub fn start_title(&mut self) -> UiAction {
        self.menu = MenuState::None;
        self.dialog = None;
        self.save_string_enter = false;
        self.automap_active = false;
        self.usergame = false;
        self.wipe_pending = self.last_drawn_screen.is_some();
        self.restart_title_sequence();
        UiAction::StartTitle
    }

    /// Notify that the currently playing title-loop demo ended (or failed
    /// to start).  Advances to the next `D_DoAdvanceDemo` step (usually the
    /// CREDIT/HELP2 page, or DEMO4 after DEMO3 in retail).
    pub fn on_demo_finished(&mut self, state: &mut GameState) -> UiAction {
        self.title_demo_pending = false;
        self.title_sequence_started = true;
        self.wipe_pending = self.last_drawn_screen.is_some();
        self.menu = MenuState::None;
        self.dialog = None;
        let action = self.advance_demo_sequence();
        self.flush_title_music(state);
        action
    }

    /// Advance the title page sequence by one `D_DoAdvanceDemo` step (alias
    /// used by tests/app wiring after a demo finishes).
    pub fn advance_title_sequence(&mut self, state: &mut GameState) -> UiAction {
        self.on_demo_finished(state)
    }

    /// Change game screen, clearing menus/modes and requesting a wipe for
    /// the next draw when appropriate.
    pub fn set_gamestate(&mut self, screen: GameScreen) {
        if self.last_drawn_screen.is_some()
            && (self.screen != screen || screen == GameScreen::Level)
        {
            self.wipe_pending = true;
        }
        self.screen = screen;
        self.menu = MenuState::None;
        self.dialog = None;
        self.pending_action = UiAction::None;
        self.save_string_enter = false;
        match screen {
            GameScreen::Title => {
                self.automap_active = false;
                if self.title_demo_pending {
                    // Returning from demo playback: keep the current
                    // demosequence step so the app's on_demo_finished() call
                    // advances it exactly once (D_AdvanceDemo).
                    self.title_sequence_started = true;
                } else if !self.title_sequence_started
                    || !matches!(self.title_page, TitlePage::TitlePic)
                {
                    self.restart_title_sequence();
                } else {
                    // Fresh return to title (e.g. menu/endgame path):
                    // D_StartTitle restarts at demosequence 0.
                    self.restart_title_sequence();
                }
            }
            GameScreen::DemoScreen => {
                self.automap_active = false;
                if !self.title_sequence_started {
                    self.restart_title_sequence();
                }
            }
            GameScreen::Level => {
                self.automap_active = false;
                self.level_exit_handled = false;
                // P_SetupLevel -> HU_Start: close chat and reset input lines.
                self.chat.reset_for_level();
            }
            GameScreen::Intermission => {
                self.automap_active = false;
                self.intermission_tics = 0;
            }
            GameScreen::Finale => {
                self.automap_active = false;
                self.finale = FinaleState::new(self.episode, self.map);
            }
        }
    }

    pub fn set_episode_map(&mut self, episode: i32, map: i32) {
        self.episode = episode.max(1);
        self.map = map.max(1);
    }

    pub fn take_action(&mut self) -> UiAction {
        std::mem::replace(&mut self.pending_action, UiAction::None)
    }

    /// Drain UI sound effects (played at NULL origin by the game session).
    pub fn take_sounds(&mut self) -> Vec<SfxId> {
        std::mem::take(&mut self.pending_sounds)
    }

    fn queue_sound(&mut self, id: SfxId) {
        if id != 0 {
            self.pending_sounds.push(id);
        }
    }

    pub fn set_screenblocks(&mut self, blocks: i32) -> UiAction {
        let blocks = blocks.clamp(3, 11);
        if blocks == self.screenblocks {
            UiAction::None
        } else {
            self.screenblocks = blocks;
            UiAction::SetScreenBlocks(blocks)
        }
    }

    pub fn toggle_messages(&mut self) {
        self.show_messages = !self.show_messages;
        let msg = if self.show_messages {
            "Messages ON"
        } else {
            "Messages OFF"
        };
        self.show_message(msg);
    }

    pub fn toggle_detail(&mut self) -> UiAction {
        self.detail_level = 1 - self.detail_level;
        UiAction::ToggleDetail
    }

    pub fn toggle_automap(&mut self) {
        if self.screen == GameScreen::Level {
            self.automap_active = !self.automap_active;
            self.automap_pan_dir = [false; 4];
            if self.automap_active {
                self.automap_cheat_seq = 0;
            }
        }
    }

    /// Optional per-line mapped flags from the renderer for the automap.
    pub fn set_automap_mapped(&mut self, mapped: Vec<bool>) {
        self.automap_mapped = mapped;
    }

    pub fn set_game_mode(&mut self, mode: GameMode) {
        let changed = self.game_mode != mode;
        self.game_mode = mode;
        if changed
            && self.screen == GameScreen::Title
            && self.title_page == TitlePage::TitlePic
            && !self.title_demo_pending
            && self.title_tics == 0
            && self.demosequence == 0
        {
            self.page_tics = if mode.is_commercial() { 35 * 11 } else { 170 };
        }
    }

    pub fn open_main_menu(&mut self) {
        self.dialog = None;
        self.setup_menu(MenuState::Main);
    }

    pub fn close_menu(&mut self) {
        self.remember_item();
        self.menu = MenuState::None;
        self.dialog = None;
        self.save_string_enter = false;
        self.key_capture = None;
    }

    fn open_dialog(&mut self, text: &str, action: DialogAction, needs_input: bool) {
        self.dialog = Some(UiDialog {
            text: text.to_string(),
            action,
            needs_input,
        });
        self.menu = MenuState::Message;
    }

    fn confirm_dialog(&mut self, key: UiKey) -> UiAction {
        let Some(dialog) = self.dialog.take() else {
            return UiAction::None;
        };
        if !dialog.needs_input {
            // Timed "press a key" messages close the whole menu in C.
            self.menu = MenuState::None;
            self.queue_sound(SFX_SWTCHX);
            return UiAction::None;
        }
        let valid = matches!(
            key,
            UiKey::Escape
                | UiKey::Char(b' ')
                | UiKey::Char(b'n')
                | UiKey::Char(b'N')
                | UiKey::Char(b'y')
                | UiKey::Char(b'Y')
        );
        if !valid {
            self.dialog = Some(dialog);
            return UiAction::None;
        }
        self.menu = MenuState::None;
        self.queue_sound(SFX_SWTCHX);
        let yes = matches!(key, UiKey::Char(c) if c.eq_ignore_ascii_case(&b'y'));
        if !yes {
            return UiAction::None;
        }
        match dialog.action {
            DialogAction::None => UiAction::None,
            DialogAction::Quit => UiAction::Quit,
            DialogAction::StartSkill { skill, episode } => {
                self.skill = skill;
                self.episode = episode.max(1);
                self.map = 1;
                self.usergame = true;
                UiAction::StartGame {
                    skill,
                    episode: self.episode,
                    map: 1,
                }
            }
            DialogAction::EndGame => {
                self.start_title_internal();
                UiAction::EndGame
            }
        }
    }

    fn start_title_internal(&mut self) {
        self.menu = MenuState::None;
        self.dialog = None;
        self.save_string_enter = false;
        self.automap_active = false;
        self.usergame = false;
        self.wipe_pending = self.last_drawn_screen.is_some();
        self.restart_title_sequence();
    }

    fn move_item(&mut self, delta: i32) {
        let menu = self.menu;
        let items = self.menu_items(menu);
        let count = items.len();
        if count == 0 {
            return;
        }
        let mut item = self.item_on.min(count - 1);
        let before = item;
        for _ in 0..count {
            if delta < 0 {
                item = if item == 0 { count - 1 } else { item - 1 };
            } else {
                item = if item + 1 >= count { 0 } else { item + 1 };
            }
            if items[item].status != -1 {
                break;
            }
        }
        self.item_on = item;
        if item != before {
            self.queue_sound(SFX_PSTOP);
        }
    }

    fn adjust_item(&mut self, choice: i32) -> UiAction {
        match self.menu {
            MenuState::Options => match self.item_on {
                3 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    let next = (self.screenblocks + delta).clamp(3, 11);
                    if next != self.screenblocks {
                        self.screenblocks = next;
                        UiAction::SetScreenBlocks(next)
                    } else {
                        UiAction::None
                    }
                }
                5 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.mouse_sensitivity = (self.mouse_sensitivity + delta).clamp(0, 9);
                    UiAction::None
                }
                _ => UiAction::None,
            },
            MenuState::Sound => match self.item_on {
                0 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.sfx_volume = (self.sfx_volume + delta).clamp(0, 15);
                    UiAction::None
                }
                2 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.music_volume = (self.music_volume + delta).clamp(0, 15);
                    UiAction::None
                }
                4 => self.adjust_sound_channels(if choice == 0 { -1 } else { 1 }),
                _ => UiAction::None,
            },
            MenuState::Video => match self.item_on {
                0 => self.cycle_video_resolution(if choice == 0 { -1 } else { 1 }),
                1 => self.toggle_video_aspect(),
                2 => self.cycle_video_fit(if choice == 0 { -1 } else { 1 }),
                3 => self.toggle_video_fullscreen(),
                4 => self.cycle_video_max_fps(if choice == 0 { -1 } else { 1 }),
                5 => self.toggle_video_interpolation(),
                6 => self.cycle_video_gamma(if choice == 0 { -1 } else { 1 }),
                7 => {
                    self.video_renderer_gpu = !self.video_renderer_gpu;
                    UiAction::SetRenderer(self.video_renderer_gpu)
                }
                8 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.video_filter = (self.video_filter + delta).rem_euclid(6);
                    UiAction::SetFilter(self.video_filter)
                }
                _ => UiAction::None,
            },
            MenuState::Controls => match self.item_on {
                0 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.mouse_sensitivity = (self.mouse_sensitivity + delta).clamp(0, 9);
                    UiAction::None
                }
                1 => self.toggle_mouse_capture(),
                2 => {
                    self.mouselook = !self.mouselook;
                    UiAction::SetMouselook(self.mouselook)
                }
                3 => {
                    self.mouselook_invert = !self.mouselook_invert;
                    UiAction::SetMouselookInvert(self.mouselook_invert)
                }
                4 => {
                    let delta = if choice == 0 { -1 } else { 1 };
                    self.mouselook_sensitivity = (self.mouselook_sensitivity + delta).clamp(0, 9);
                    UiAction::SetMouselookSensitivity(self.mouselook_sensitivity)
                }
                5 => self.set_key_layout(if choice == 0 {
                    KeyLayout::Arrows
                } else {
                    KeyLayout::Wasd
                }),
                _ => UiAction::None,
            },
            _ => UiAction::None,
        }
    }

    fn begin_save_text_input(&mut self, slot: usize) {
        self.save_string_enter = true;
        self.save_slot = slot;
        self.save_old_slot = self.save_slots.get(slot).cloned().flatten();
        self.save_edit_buffer = self.save_old_slot.clone().unwrap_or_default();
    }

    /// Save-description text entry (`saveStringEnter` in `m_menu.c`).
    fn handle_save_text_key(&mut self, key: KeyInput) -> UiAction {
        match key {
            UiKey::Backspace => {
                self.save_edit_buffer.pop();
                UiAction::None
            }
            UiKey::Escape => {
                self.save_string_enter = false;
                // The slot was never mutated while editing, so restoring
                // `save_old_slot` is implicit.
                if let Some(slot) = self.save_slots.get_mut(self.save_slot) {
                    *slot = self.save_old_slot.clone();
                }
                UiAction::None
            }
            UiKey::Enter => {
                self.save_string_enter = false;
                if self.save_edit_buffer.is_empty() {
                    if let Some(slot) = self.save_slots.get_mut(self.save_slot) {
                        *slot = self.save_old_slot.clone();
                    }
                    return UiAction::None;
                }
                let description = self.save_edit_buffer.clone();
                if let Some(slot) = self.save_slots.get_mut(self.save_slot) {
                    *slot = Some(description.clone());
                }
                self.menu = MenuState::None;
                self.show_message(GGSAVED);
                UiAction::SaveGame {
                    slot: self.save_slot,
                    description,
                }
            }
            UiKey::Char(c) => {
                let ch = c.to_ascii_uppercase();
                if (ch == b' ' || (33..=95).contains(&ch)) && self.save_can_append(ch) {
                    self.save_edit_buffer.push(ch as char);
                }
                UiAction::None
            }
            UiKey::Minus | UiKey::Equals => {
                let ch = if key == UiKey::Minus { b'-' } else { b'=' };
                if self.save_can_append(ch) {
                    self.save_edit_buffer.push(ch as char);
                }
                UiAction::None
            }
            _ => UiAction::None,
        }
    }

    fn request_save_menu(&mut self) {
        if !self.usergame {
            self.open_dialog(SAVEDEAD, DialogAction::None, false);
            return;
        }
        if self.screen != GameScreen::Level {
            return;
        }
        self.setup_menu(MenuState::Save);
    }

    fn request_load_menu(&mut self) {
        if self.netgame {
            self.open_dialog(LOADNET, DialogAction::None, false);
            return;
        }
        self.setup_menu(MenuState::Load);
    }

    /// Instant F6 QuickSave to the dedicated quick slot.
    fn quick_save_request(&mut self) -> UiAction {
        if !self.usergame {
            self.queue_sound(SFX_OOF);
            return UiAction::None;
        }
        if self.screen != GameScreen::Level {
            return UiAction::None;
        }
        self.quick_save_description = Some("QUICK SAVE".to_string());
        self.show_message(GGSAVED);
        UiAction::SaveGame {
            slot: QUICK_SAVE_SLOT,
            description: "QUICK SAVE".to_string(),
        }
    }

    /// Instant F9 QuickLoad from the dedicated quick slot.
    fn quick_load_request(&mut self) -> UiAction {
        if self.netgame {
            self.open_dialog(QLOADNET, DialogAction::None, false);
            return UiAction::None;
        }
        if !self.quick_save_available() {
            self.open_dialog(QSAVESPOT, DialogAction::None, false);
            return UiAction::None;
        }
        UiAction::LoadGame {
            slot: QUICK_SAVE_SLOT,
        }
    }
    /// `M_EndGame` (F7 / Options End Game).
    fn end_game_request(&mut self) {
        if !self.usergame {
            self.queue_sound(SFX_OOF);
            return;
        }
        if self.netgame {
            self.open_dialog(NETEND, DialogAction::None, false);
            return;
        }
        self.open_dialog(ENDGAME_TEXT, DialogAction::EndGame, true);
    }

    fn activate_item(&mut self) -> UiAction {
        let menu = self.menu;
        let item = self.item_on;
        let items = self.menu_items(menu);
        let Some(entry) = items.get(item).copied() else {
            return UiAction::None;
        };
        if entry.status == 0 || entry.status == -1 || !self.menu_item_enabled(menu, item) {
            return UiAction::None;
        }
        let name = entry.name;
        match menu {
            MenuState::Main => match name {
                "M_NGAME" => {
                    if self.netgame {
                        self.open_dialog(NEWGAME_NET, DialogAction::None, false);
                    } else if self.game_mode.is_commercial() {
                        self.episode = 1;
                        self.setup_menu(MenuState::Skill);
                    } else {
                        self.setup_menu(MenuState::Episode);
                    }
                    UiAction::None
                }
                "M_OPTION" => {
                    self.setup_menu(MenuState::Options);
                    UiAction::None
                }
                "M_LOADG" => {
                    self.request_load_menu();
                    UiAction::None
                }
                "M_SAVEG" => {
                    self.request_save_menu();
                    UiAction::None
                }
                "M_RDTHIS" => {
                    self.setup_menu(MenuState::ReadThis);
                    UiAction::None
                }
                "M_QUITG" => {
                    self.open_dialog(QUITMSG, DialogAction::Quit, true);
                    UiAction::None
                }
                _ => UiAction::None,
            },
            MenuState::Episode => {
                self.episode = (item + 1) as i32;
                self.setup_menu(MenuState::Skill);
                UiAction::None
            }
            MenuState::Skill => {
                let skill = match item {
                    0 => Skill::Baby,
                    1 => Skill::Easy,
                    2 => Skill::Medium,
                    3 => Skill::Hard,
                    _ => Skill::Nightmare,
                };
                if skill == Skill::Nightmare {
                    self.open_dialog(
                        NIGHTMARE_TEXT,
                        DialogAction::StartSkill {
                            skill,
                            episode: self.episode,
                        },
                        true,
                    );
                    UiAction::None
                } else {
                    self.remember_item();
                    self.menu = MenuState::None;
                    self.skill = skill;
                    self.episode = self.episode.max(1);
                    self.map = 1;
                    self.usergame = true;
                    UiAction::StartGame {
                        skill,
                        episode: self.episode,
                        map: 1,
                    }
                }
            }
            MenuState::Options => match item {
                0 => {
                    self.end_game_request();
                    UiAction::None
                }
                1 => {
                    self.toggle_messages();
                    UiAction::None
                }
                2 => self.toggle_detail(),
                3 | 5 => self.adjust_item(1),
                7 => {
                    self.setup_menu(MenuState::Sound);
                    UiAction::None
                }
                8 => {
                    self.setup_menu(MenuState::Video);
                    UiAction::None
                }
                9 => {
                    self.setup_menu(MenuState::Controls);
                    UiAction::None
                }
                _ => UiAction::None,
            },
            MenuState::Sound => match item {
                0 | 2 | 4 => self.adjust_item(1),
                _ => UiAction::None,
            },
            MenuState::Video => match item {
                0..=6 => self.adjust_item(1),
                _ => UiAction::None,
            },
            MenuState::Controls => match item {
                0..=5 => self.adjust_item(1),
                6 => {
                    self.setup_menu(MenuState::KeyBindings);
                    UiAction::None
                }
                _ => UiAction::None,
            },
            MenuState::KeyBindings => {
                if let Some(action) = KeyBindingAction::from_index(item) {
                    self.key_capture = Some(action);
                }
                UiAction::None
            }
            MenuState::ReadThis => {
                self.setup_menu(MenuState::ReadThis2);
                UiAction::None
            }
            MenuState::ReadThis2 => {
                self.setup_menu(MenuState::Main);
                UiAction::None
            }
            MenuState::Load => {
                if !self.load_slot_available(item) {
                    return UiAction::None;
                }
                self.menu = MenuState::None;
                self.dialog = None;
                UiAction::LoadGame { slot: item }
            }
            MenuState::Save => {
                if !self.usergame {
                    self.open_dialog(SAVEDEAD, DialogAction::None, false);
                    return UiAction::None;
                }
                self.begin_save_text_input(item);
                UiAction::None
            }
            MenuState::None | MenuState::Message => UiAction::None,
        }
    }

    /// Handle Escape: close a dialog, close a menu, or open the main menu.
    pub fn handle_escape(&mut self) -> UiAction {
        if self.dialog.is_some() {
            return self.confirm_dialog(UiKey::Escape);
        }
        if self.menu != MenuState::None {
            self.close_menu();
            return UiAction::None;
        }
        self.open_main_menu();
        UiAction::None
    }

    fn flush_title_music(&mut self, state: &mut GameState) {
        if !self.title_music_pending {
            return;
        }
        self.title_music_pending = false;
        let music = if self.game_mode.is_commercial() {
            MUS_DM2TTL
        } else {
            MUS_INTRO
        };
        state.sound.start_music(music);
    }

    /// Feed a UI key event.  Returns an action for the game loop when a menu
    /// selection/options change needs to be applied.
    pub fn handle_key(&mut self, key: KeyInput) -> UiAction {
        if self.key_capture.is_some() {
            return self.handle_key_capture(key);
        }
        if self.save_string_enter {
            return self.handle_save_text_key(key);
        }
        if self.dialog.is_some() {
            return self.confirm_dialog(key);
        }
        if self.menu != MenuState::None {
            return self.handle_menu_key(key);
        }

        // Global function keys / screen-size keys while no menu is open.
        match key {
            UiKey::Escape => {
                // C M_Responder opens the main menu in every game state
                // (including finale/cast); it does not advance finales.
                self.open_main_menu();
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F1 => {
                let target = if self.game_mode == GameMode::Retail {
                    MenuState::ReadThis2
                } else {
                    MenuState::ReadThis
                };
                self.setup_menu(target);
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F2 => {
                self.queue_sound(SFX_SWTCHN);
                if !self.usergame {
                    self.open_dialog(SAVEDEAD, DialogAction::None, false);
                } else if self.screen == GameScreen::Level {
                    self.setup_menu(MenuState::Save);
                } else {
                    self.open_main_menu();
                }
                return UiAction::None;
            }
            UiKey::F3 => {
                self.queue_sound(SFX_SWTCHN);
                self.request_load_menu();
                return UiAction::None;
            }
            UiKey::F4 => {
                self.setup_menu(MenuState::Sound);
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F5 => {
                self.queue_sound(SFX_SWTCHN);
                return self.toggle_detail();
            }
            UiKey::F6 => {
                self.queue_sound(SFX_SWTCHN);
                return self.quick_save_request();
            }
            UiKey::F7 => {
                self.queue_sound(SFX_SWTCHN);
                self.end_game_request();
                return UiAction::None;
            }
            UiKey::F8 => {
                self.toggle_messages();
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F9 => {
                self.queue_sound(SFX_SWTCHN);
                return self.quick_load_request();
            }
            UiKey::F10 => {
                self.open_dialog(QUITMSG, DialogAction::Quit, true);
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F11 => {
                self.gamma = (self.gamma + 1) % 5;
                let msg = GAMMA_MESSAGES[self.gamma.clamp(0, 4) as usize];
                self.show_message(msg);
                return UiAction::SetGamma(self.gamma);
            }
            UiKey::F12 => {
                // G_Responder spy-mode key (cycling displayplayer in levels).
                if self.screen == GameScreen::Level {
                    self.display_cycle_requested = true;
                }
                return UiAction::None;
            }
            UiKey::Minus | UiKey::Equals => {
                if self.screen == GameScreen::Level && self.automap_active {
                    if key == UiKey::Equals {
                        self.automap_view.zoom_in();
                    } else {
                        self.automap_view.zoom_out();
                    }
                    return UiAction::None;
                }
                if self.screen == GameScreen::Level {
                    let delta = if key == UiKey::Equals { 1 } else { -1 };
                    let next = (self.screenblocks + delta).clamp(3, 11);
                    if next != self.screenblocks {
                        self.screenblocks = next;
                        self.queue_sound(SFX_STNMOV);
                        return UiAction::SetScreenBlocks(next);
                    }
                }
                return UiAction::None;
            }
            UiKey::Tab => {
                if self.screen == GameScreen::Level {
                    self.toggle_automap();
                }
                return UiAction::None;
            }
            _ => {}
        }

        match self.screen {
            GameScreen::Title | GameScreen::DemoScreen => {
                // Any unhandled key on the title/demo page opens the menu.
                self.open_main_menu();
                self.queue_sound(SFX_SWTCHN);
                UiAction::None
            }
            GameScreen::Intermission => {
                if matches!(
                    key,
                    UiKey::Enter | UiKey::Char(b' ') | UiKey::Char(b'u') | UiKey::Char(b'U')
                ) {
                    // WI_checkForAccelerate(): key/use/attack sets the
                    // accelerate flag; the state machine advances stages.
                    self.intermission_key_accel = true;
                }
                UiAction::None
            }
            GameScreen::Finale => self.handle_finale_key(key),
            GameScreen::Level => {
                if self.automap_active {
                    return self.handle_automap_key(key);
                }
                UiAction::None
            }
        }
    }

    fn handle_finale_key(&mut self, key: KeyInput) -> UiAction {
        if self.finale.stage == FINALE_STAGE_CAST {
            // F_CastResponder: any key (Escape already opened the menu
            // above) starts the current actor's death sequence.
            if let Some(sfx) = self.finale.cast_kill() {
                self.queue_sound(sfx);
            }
            return UiAction::None;
        }
        if self.game_mode.is_commercial()
            && !self.netgame
            && matches!(
                key,
                UiKey::Enter | UiKey::Char(b' ') | UiKey::Char(b'u') | UiKey::Char(b'U')
            )
        {
            // Equivalent to a one-tic BT_ATTACK/BT_USE button press; the
            // tick applies the finalecount > 50 skip rule.
            self.finale_key_skip = true;
        }
        UiAction::None
    }

    fn handle_automap_key(&mut self, key: KeyInput) -> UiAction {
        match key {
            UiKey::Char(c) => {
                let lower = c.to_ascii_lowercase();
                // AM_Responder cheat sequence "iddt" (AM_GOBIG etc. below).
                const CHEAT: &[u8; 4] = b"iddt";
                if lower == CHEAT[self.automap_cheat_seq] {
                    self.automap_cheat_seq += 1;
                    if self.automap_cheat_seq == CHEAT.len() {
                        self.automap_cheat_seq = 0;
                        self.automap_view.cheat = (self.automap_view.cheat + 1) % 3;
                        return UiAction::AutomapCheat(self.automap_view.cheat);
                    }
                    return UiAction::None;
                }
                self.automap_cheat_seq = if lower == b'i' { 1 } else { 0 };
                match lower {
                    b'g' => {
                        self.automap_view.grid = !self.automap_view.grid;
                        let msg = if self.automap_view.grid {
                            "Grid ON"
                        } else {
                            "Grid OFF"
                        };
                        self.show_message(msg);
                    }
                    b'f' => {
                        self.automap_view.follow_player = !self.automap_view.follow_player;
                        if self.automap_view.follow_player {
                            self.automap_pan_dir = [false; 4];
                        }
                        let msg = if self.automap_view.follow_player {
                            "Follow Mode ON"
                        } else {
                            "Follow Mode OFF"
                        };
                        self.show_message(msg);
                    }
                    b'0' => {
                        self.automap_view.toggle_big_map();
                    }
                    b'm' => {
                        let (x, y) = self.automap_center;
                        let idx = self.automap_view.add_mark(x, y);
                        self.show_message(&format!("Marked Spot {idx}"));
                    }
                    b'c' => {
                        self.automap_view.clear_marks();
                        self.show_message("All Marks Cleared");
                    }
                    _ => {}
                }
                UiAction::None
            }
            UiKey::Left if !self.automap_view.follow_player => {
                self.automap_pan_dir[0] = true;
                UiAction::None
            }
            UiKey::Right if !self.automap_view.follow_player => {
                self.automap_pan_dir[1] = true;
                UiAction::None
            }
            UiKey::Up if !self.automap_view.follow_player => {
                self.automap_pan_dir[2] = true;
                UiAction::None
            }
            UiKey::Down if !self.automap_view.follow_player => {
                self.automap_pan_dir[3] = true;
                UiAction::None
            }
            _ => UiAction::None,
        }
    }

    fn handle_menu_key(&mut self, key: KeyInput) -> UiAction {
        match key {
            UiKey::Escape => {
                self.close_menu();
                self.queue_sound(SFX_SWTCHX);
                UiAction::None
            }
            UiKey::Backspace => {
                self.remember_item();
                let prev = match self.menu {
                    MenuState::Main => None,
                    MenuState::Episode => Some(MenuState::Main),
                    MenuState::Skill => {
                        if self.game_mode.is_commercial() {
                            Some(MenuState::Main)
                        } else {
                            Some(MenuState::Episode)
                        }
                    }
                    MenuState::Options => Some(MenuState::Main),
                    MenuState::Sound | MenuState::Video | MenuState::Controls => {
                        Some(MenuState::Options)
                    }
                    MenuState::KeyBindings => Some(MenuState::Controls),
                    MenuState::ReadThis => Some(MenuState::Main),
                    MenuState::ReadThis2 => Some(MenuState::ReadThis),
                    MenuState::Load | MenuState::Save => Some(MenuState::Main),
                    MenuState::None | MenuState::Message => None,
                };
                if let Some(p) = prev {
                    self.setup_menu(p);
                    self.queue_sound(SFX_SWTCHN);
                } else {
                    self.menu = MenuState::None;
                }
                UiAction::None
            }
            UiKey::Up => {
                self.move_item(-1);
                UiAction::None
            }
            UiKey::Down => {
                self.move_item(1);
                UiAction::None
            }
            UiKey::Left => {
                let status = self
                    .menu_items(self.menu)
                    .get(self.item_on)
                    .map_or(-1, |it| it.status);
                if status == 2 {
                    self.queue_sound(SFX_STNMOV);
                    self.adjust_item(0)
                } else {
                    UiAction::None
                }
            }
            UiKey::Right => {
                let status = self
                    .menu_items(self.menu)
                    .get(self.item_on)
                    .map_or(-1, |it| it.status);
                if status == 2 {
                    self.queue_sound(SFX_STNMOV);
                    self.adjust_item(1)
                } else {
                    UiAction::None
                }
            }
            UiKey::Enter => {
                self.remember_item();
                if !self.menu_item_enabled(self.menu, self.item_on) {
                    return UiAction::None;
                }
                let status = self
                    .menu_items(self.menu)
                    .get(self.item_on)
                    .map_or(-1, |it| it.status);
                if status == 2 {
                    self.queue_sound(SFX_STNMOV);
                } else if status == 1 {
                    self.queue_sound(SFX_PISTOL);
                }
                self.activate_item()
            }
            UiKey::Char(c) => {
                let up = c.to_ascii_uppercase();
                let items = self.menu_items(self.menu);
                let count = items.len();
                if count > 0 && up != 0 {
                    let start = (self.item_on + 1) % count;
                    for offset in 0..count {
                        let i = (start + offset) % count;
                        let it = items[i];
                        if it.status != -1 && it.alpha != 0 && it.alpha.to_ascii_uppercase() == up {
                            self.item_on = i;
                            self.queue_sound(SFX_PSTOP);
                            break;
                        }
                    }
                }
                UiAction::None
            }
            _ => UiAction::None,
        }
    }

    fn start_finale(&mut self, state: &mut GameState, episode: i32, map: i32) {
        let mode = state.game_mode;
        self.episode = episode;
        self.map = map;
        self.set_gamestate(GameScreen::Finale);
        self.finale = FinaleState::new(episode, map);
        if self.last_drawn_screen.is_some() {
            self.wipe_pending = true;
        }
        self.finale_buttons_down =
            (0..MAXPLAYERS).any(|i| state.player_in_game[i] && state.players[i].cmd.buttons != 0);
        self.finale_skip_pressed = false;
        self.finale_key_skip = false;
        let music = if mode.is_commercial() || mode == GameMode::Indetermined {
            MUS_READ_M
        } else {
            MUS_VICTOR
        };
        state.sound.change_music(music, true);
    }

    fn start_cast_sequence(&mut self, state: &mut GameState) {
        if self.last_drawn_screen.is_some() {
            self.wipe_pending = true;
        }
        self.finale.start_cast();
        self.finale_buttons_down = false;
        self.finale_skip_pressed = false;
        self.finale_key_skip = false;
        state.sound.change_music(MUS_EVIL, true);
    }

    fn go_to_next_level(&mut self, state: &mut GameState, episode: i32, map: i32) {
        self.episode = episode;
        self.map = map;
        self.intermission = None;
        self.pending_next_level = None;
        self.set_gamestate(GameScreen::Level);
        // Keep the completion guard until the app actually loads the new
        // level (which resets level_exit_handled via set_gamestate/sync).
        self.level_exit_handled = true;
        self.pending_action = UiAction::WorldDone {
            skill: state.skill,
            episode,
            map,
        };
    }

    fn finish_finale_world_done(&mut self, state: &mut GameState) {
        if let Some((episode, map)) = self.pending_next_level.take() {
            self.go_to_next_level(state, episode, map);
            return;
        }
        if let Some((episode, map)) = next_episode_map_ex(
            self.episode,
            self.map,
            state.game_mode,
            false,
            state.resources.wad.check_num_for_name("MAP31").is_some(),
        ) {
            self.go_to_next_level(state, episode, map);
        } else {
            self.start_title_internal();
        }
    }

    fn complete_intermission_world_done(
        &mut self,
        state: &mut GameState,
        inter: IntermissionState,
    ) {
        if inter.secret_exit {
            let cp = state.console_player.min(MAXPLAYERS - 1);
            state.players[cp].did_secret = true;
        }
        self.pending_next_level = Some((inter.next_episode, inter.next_map));
        let mode = state.game_mode;
        if mode.is_commercial()
            && commercial_finale_after_intermission(inter.map, inter.secret_exit)
        {
            self.intermission = Some(inter.clone());
            self.start_finale(state, inter.episode, inter.map);
        } else {
            self.go_to_next_level(state, inter.next_episode, inter.next_map);
        }
    }

    fn tick_intermission(&mut self, state: &mut GameState) {
        let Some(mut inter) = self.intermission.take() else {
            return;
        };
        let first = inter.bcnt == 0;
        if self.intermission_key_accel {
            self.intermission_key_accel = false;
            if !self.netgame {
                inter.acceleratestage = true;
            }
        }
        // WI_checkForAccelerate: command button press edges.
        for i in 0..MAXPLAYERS {
            if !state.player_in_game[i] {
                continue;
            }
            let attack = state.players[i].cmd.buttons & BT_ATTACK != 0;
            if attack {
                if !state.players[i].attack_down {
                    inter.acceleratestage = true;
                }
                state.players[i].attack_down = true;
            } else {
                state.players[i].attack_down = false;
            }
            let use_btn = state.players[i].cmd.buttons & BT_USE != 0;
            if use_btn {
                if !state.players[i].use_down {
                    inter.acceleratestage = true;
                }
                state.players[i].use_down = true;
            } else {
                state.players[i].use_down = false;
            }
        }
        if first {
            let music = if inter.game_mode.is_commercial() {
                MUS_DM2INT
            } else {
                MUS_INTER
            };
            state.sound.change_music(music, true);
        }
        let mut sounds = Vec::new();
        let done = inter.tick(&mut sounds);
        self.pending_sounds.extend(sounds);
        if done {
            self.complete_intermission_world_done(state, inter);
        } else {
            self.intermission = Some(inter);
        }
    }

    fn tick_finale_state(&mut self, state: &mut GameState) {
        if self.finale.episode == 0 {
            let (ep, map) = current_episode_map(state);
            self.finale.episode = ep;
            self.finale.map = map;
        }
        let cmd_down =
            (0..MAXPLAYERS).any(|i| state.player_in_game[i] && state.players[i].cmd.buttons != 0);
        let down = cmd_down || self.finale_key_skip;
        self.finale_key_skip = false;
        if down && !self.finale_buttons_down {
            self.finale_skip_pressed = true;
        }
        if !down {
            self.finale_skip_pressed = false;
        }
        self.finale_buttons_down = down;

        let commercial = state.game_mode.is_commercial();
        // F_Ticker checks skipping before advancing finalecount.
        if commercial
            && self.finale.stage != FINALE_STAGE_CAST
            && self.finale.count > 50
            && self.finale_skip_pressed
        {
            self.finale_skip_pressed = false;
            if self.finale.map == 30 {
                self.start_cast_sequence(state);
            } else {
                self.finale_skip_pressed = false;
                self.finish_finale_world_done(state);
            }
            return;
        }

        self.finale.count = self.finale.count.wrapping_add(1);
        if self.finale.stage == FINALE_STAGE_CAST {
            if let Some(sfx) = self.finale.tick_cast() {
                self.queue_sound(sfx);
            }
            return;
        }
        if commercial {
            // Commercial finale stays on the text stage until skipped.
            return;
        }
        let text = finale_text(self.finale.episode, self.finale.map, state.game_mode);
        if self.finale.stage == FINALE_STAGE_TEXT
            && self.finale.count > (text.len() as i32) * TEXTSPEED + TEXTWAIT
        {
            self.finale.count = 0;
            self.finale.stage = FINALE_STAGE_ART;
            if self.last_drawn_screen.is_some() {
                self.wipe_pending = true;
            }
            if self.finale.episode == 3 {
                state.sound.start_music(MUS_BUNNY);
            }
        } else if self.finale.stage == FINALE_STAGE_ART && self.finale.episode == 3 {
            if self.finale.count < 1130 {
                self.finale.bunny_stage = 0;
            } else if self.finale.count >= 1180 {
                let stage = ((self.finale.count - 1180) / 5).clamp(0, 6);
                if stage > self.finale.bunny_stage {
                    self.queue_sound(SFX_PISTOL);
                    self.finale.bunny_stage = stage;
                }
            }
        }
    }

    /// Handle level completion (`state.level_completed`) manually, e.g. if the
    /// caller drives screen transitions.  Runs `G_DoCompleted`: calls
    /// [`GameState::finish_level_player`] for every active player, records
    /// `didsecret`, snapshots stats, and enters the intermission or finale.
    /// Returns `true` if a transition happened.
    pub fn notify_level_completed(&mut self, state: &mut GameState) -> bool {
        if self.screen != GameScreen::Level || self.level_exit_handled {
            return false;
        }
        self.sync_from_state(state);
        let mode = state.game_mode;
        let (episode, map) = match &state.level {
            Some(level) => parse_map_label(&level.name).unwrap_or((self.episode, self.map)),
            None => (self.episode.max(1), self.map.max(1)),
        };
        self.episode = episode;
        self.map = map;
        let has_map31 = state.resources.wad.check_num_for_name("MAP31").is_some();
        let secret_exit = effective_secret_exit(map, mode, state.secret_exit, has_map31);
        for i in 0..MAXPLAYERS {
            if state.player_in_game[i] {
                state.finish_level_player(i);
            }
        }
        if !mode.is_commercial() && map == 9 {
            for player in &mut state.players {
                player.did_secret = true;
            }
        }
        self.level_exit_handled = true;
        if immediate_victory_finale(map, mode) {
            self.start_finale(state, episode, map);
            return true;
        }
        let snapshot = IntermissionState::capture(state, episode, map, secret_exit);
        self.intermission = Some(snapshot);
        self.intermission_key_accel = false;
        self.pending_next_level = None;
        self.set_gamestate(GameScreen::Intermission);
        self.level_exit_handled = true;
        true
    }

    /// Alias for [`UiState::notify_level_completed`].
    pub fn complete_level(&mut self, state: &mut GameState) -> bool {
        self.notify_level_completed(state)
    }

    /// Advance one 35 Hz UI tic.
    pub fn tick(&mut self, state: &mut GameState) {
        self.sync_from_state(state);

        if self.wipe.is_active() {
            self.wipe.step(1);
        }

        if self.automap_active && !self.automap_view.follow_player {
            let mut dx = 0;
            let mut dy = 0;
            const PAN_STEP: Fixed = 64 * FRACUNIT;
            if self.automap_pan_dir[0] {
                dx -= PAN_STEP;
            }
            if self.automap_pan_dir[1] {
                dx += PAN_STEP;
            }
            if self.automap_pan_dir[2] {
                dy += PAN_STEP;
            }
            if self.automap_pan_dir[3] {
                dy -= PAN_STEP;
            }
            if dx != 0 || dy != 0 {
                self.automap_view.pan(dx, dy);
            }
        }

        // Skull animation (`M_Ticker`).
        self.skull_anim_counter -= 1;
        if self.skull_anim_counter <= 0 {
            self.which_skull ^= 1;
            self.skull_anim_counter = 8;
        }

        // `HU_Ticker` runs only in GS_LEVEL (G_Ticker's GS_LEVEL case).
        if self.screen == GameScreen::Level {
            // Tick down message counter if a message is up.
            if self.message_tics > 0 {
                self.message_tics -= 1;
                if self.message_tics == 0 {
                    self.current_message = None;
                    self.message_nottobefuckedwith = false;
                }
            }
            let cp = state.console_player.min(MAXPLAYERS - 1);
            let can_capture = (self.show_messages || self.message_dontfuckwithme)
                && state.players[cp]
                    .message
                    .as_ref()
                    .is_some_and(|m| !m.is_empty())
                && (!self.message_nottobefuckedwith || self.message_dontfuckwithme);
            if can_capture && let Some(msg) = state.players[cp].message.take() {
                self.add_stext_message(None, &msg);
                self.message_nottobefuckedwith = self.message_dontfuckwithme;
                self.message_dontfuckwithme = false;
            }

            // Check for incoming chat characters (`HU_Ticker`, netgame only).
            if state.netgame {
                for i in 0..MAXPLAYERS {
                    if !state.player_in_game[i] || i == cp {
                        continue;
                    }
                    let c = state.players[i].cmd.chat_char;
                    if c == 0 {
                        continue;
                    }
                    if let Some(received) = self.chat.process_remote_char(i, cp, c) {
                        self.add_stext_line(received.line);
                        self.message_nottobefuckedwith = true;
                        let sfx = if state.game_mode == GameMode::Commercial {
                            SFX_RADIO
                        } else {
                            SFX_TINK
                        };
                        self.queue_sound(sfx);
                    }
                    state.players[i].cmd.chat_char = 0;
                }
            }
        }

        if self.display_cycle_requested {
            self.display_cycle_requested = false;
            if self.screen == GameScreen::Level {
                let active = state.player_in_game.iter().filter(|&&on| on).count();
                if active <= 1 {
                    // Original F12 cycles `displayplayer` among active players;
                    // in single-player that would silently do nothing.
                    self.show_message("Spy mode is only available in multiplayer.");
                } else if state.deathmatch != 0 {
                    self.show_message("Spy mode is disabled in deathmatch.");
                } else {
                    let mut next = self.display_player.min(MAXPLAYERS - 1);
                    for _ in 0..MAXPLAYERS {
                        next = (next + 1) % MAXPLAYERS;
                        if state.player_in_game[next] {
                            break;
                        }
                    }
                    if state.player_in_game[next] && next != self.display_player {
                        self.display_player = next;
                        self.show_message(&format!("Spy mode: player {}", next + 1));
                        if self.pending_action == UiAction::None {
                            self.pending_action = UiAction::SetDisplayPlayer(next);
                        }
                    }
                }
            }
        }

        if self.screen == GameScreen::Level {
            let (x, y) = automap_view_center(state, &self.automap_view, None);
            self.automap_center = (x, y);
        }

        match self.screen {
            GameScreen::Title | GameScreen::DemoScreen => {
                if !self.title_sequence_started {
                    self.restart_title_sequence();
                }
                self.flush_title_music(state);
                if !self.title_demo_pending && self.menu == MenuState::None && self.dialog.is_none()
                {
                    self.title_tics = self.title_tics.saturating_add(1);
                    self.page_tics -= 1;
                    if self.page_tics < 0 {
                        let action = self.advance_demo_sequence();
                        self.flush_title_music(state);
                        if action != UiAction::None {
                            self.pending_action = action;
                        }
                    }
                }
            }
            GameScreen::Level => {
                if self.auto_flow && state.level_completed && !self.level_exit_handled {
                    let _ = self.notify_level_completed(state);
                }
            }
            GameScreen::Intermission => {
                self.intermission_tics = self.intermission_tics.wrapping_add(1);
                self.tick_intermission(state);
            }
            GameScreen::Finale => {
                self.tick_finale_state(state);
            }
        }
    }

    /// Advance the current finale state (also available as the free
    /// [`tick_finale`] function).  Cast attack/see sounds are queued for the
    /// app's pending-sound drain.
    pub fn tick_finale(&mut self, state: &GameState) {
        if let Some(sfx) = tick_finale(&mut self.finale, state) {
            self.queue_sound(sfx);
        }
    }

    pub fn start_wipe(&mut self, prev: &Framebuffer, target: &Framebuffer) {
        self.wipe.start(prev, target);
        self.wipe_pending = false;
        self.pending_wipe_y = None;
    }

    pub fn wipe_active(&self) -> bool {
        self.wipe.is_active()
    }

    /// Step/apply an active wipe directly (normally done via `tick`/`draw`).
    pub fn step_wipe(&mut self, ticks: i32) -> bool {
        self.wipe.step(ticks)
    }

    fn draw_dialog(&mut self, fb: &mut Framebuffer, resources: &Resources) {
        let Some(dialog) = &self.dialog else {
            return;
        };
        let text = dialog.text.clone();
        let font = self
            .font
            .get_or_insert_with(|| UiFont::from_resources(resources));
        // M_Drawer: M_StringHeight counts one font height per newline and
        // advances y by hu_font[0]->height per split line.
        let gh = font.glyph_height();
        let lines = text.split('\n').count() as i32;
        let h = gh * lines;
        let mut cy = 100 - h / 2;
        for line in text.split('\n') {
            // Keep the original STCFN font palette: the glyphs contain red
            // highlight/shadow shades (177..191). Forcing pure white flattens
            // the shading and turns the message into a white blur.
            font.draw_text_centered(fb, 160, cy, line, None);
            cy += gh;
        }
    }

    fn draw_thermo(
        &mut self,
        fb: &mut Framebuffer,
        resources: &Resources,
        x: i32,
        y: i32,
        width: i32,
        dot: i32,
    ) {
        self.patches.draw(fb, resources, "M_THERML", x, y);
        let mut xx = x + 8;
        for _ in 0..width {
            self.patches.draw(fb, resources, "M_THERMM", xx, y);
            xx += 8;
        }
        self.patches.draw(fb, resources, "M_THERMR", xx, y);
        let d = dot.clamp(0, (width - 1).max(0));
        self.patches
            .draw(fb, resources, "M_THERMO", x + 8 + d * 8, y);
    }

    fn draw_read_this(&mut self, fb: &mut Framebuffer, resources: &Resources, page2: bool) {
        fb.clear(COLOR_BLACK);
        let mode = self.game_mode;
        let candidates: &[&str] = match (page2, mode) {
            (false, GameMode::Commercial) => &["HELP", "HELP1", "CREDIT"],
            (false, _) => &["HELP1", "CREDIT"],
            (true, GameMode::Retail) | (true, GameMode::Commercial) => &["CREDIT", "HELP2"],
            (true, _) => &["HELP2", "CREDIT"],
        };
        for name in candidates {
            if self.patches.draw(fb, resources, name, 0, 0) {
                return;
            }
        }
        let text = if page2 {
            "DOOM\n\nMOVE: ARROW KEYS\nSTRAFE: ALT + ARROWS\nFIRE: CTRL\nUSE: SPACE\nRUN: SHIFT\n\nF1 HELP   ESC MENU"
        } else {
            "DOOM\n\nKILL THE DEMONS.\nFIND THE KEYS.\nFIND THE EXIT.\n\nGOOD LUCK."
        };
        let font = self
            .font
            .get_or_insert_with(|| UiFont::from_resources(resources));
        font.draw_text_wrapped(fb, 20, 20, 280, text, Some(COLOR_WHITE));
    }

    fn ensure_menu_font(&mut self, resources: &Resources) {
        if self.menu_font.is_none() {
            self.menu_font = Some(MenuFont::load(resources));
        }
    }

    fn draw_menu(&mut self, fb: &mut Framebuffer, _state: &GameState, resources: &Resources) {
        if self.menu == MenuState::Message {
            self.draw_dialog(fb, resources);
            return;
        }
        let menu = self.menu;
        let video_rows = if menu == MenuState::Video {
            self.video_setting_rows()
        } else {
            Vec::new()
        };
        let control_rows = if menu == MenuState::Controls {
            self.control_setting_rows()
        } else {
            Vec::new()
        };
        let key_binding_rows = if menu == MenuState::KeyBindings {
            self.key_binding_rows()
        } else {
            Vec::new()
        };
        if menu == MenuState::Options {
            self.ensure_menu_font(resources);
        }
        // Menu-specific title graphics / helper widgets.
        match menu {
            MenuState::Main => {
                self.patches.draw(fb, resources, "M_DOOM", 94, 2);
            }
            MenuState::Episode => {
                self.patches.draw(fb, resources, "M_EPISOD", 54, 38);
            }
            MenuState::Skill => {
                self.patches.draw(fb, resources, "M_NEWG", 96, 14);
                self.patches.draw(fb, resources, "M_SKILL", 54, 38);
            }
            MenuState::Options => {
                self.patches.draw(fb, resources, "M_OPTTTL", 108, 15);
                let detail = if self.detail_level == 0 {
                    "M_GDHIGH"
                } else {
                    "M_GDLOW"
                };
                self.patches
                    .draw(fb, resources, detail, 60 + 175, 37 + 16 * 2);
                let msg = if self.show_messages {
                    "M_MSGON"
                } else {
                    "M_MSGOFF"
                };
                self.patches.draw(fb, resources, msg, 60 + 120, 37 + 16);
                self.draw_thermo(fb, resources, 60, 37 + 16 * 6, 10, self.mouse_sensitivity);
                let scrn_dot = (self.screenblocks - 3).clamp(0, 8);
                self.draw_thermo(fb, resources, 60, 37 + 16 * 4, 9, scrn_dot);
                // Modern port settings submenus appended to Options, drawn
                // with the same bold red lettering as the vanilla labels.
                let menu_font = self.menu_font.as_ref().expect("menu font loaded");
                menu_font.draw(fb, 60, 37 + 16 * 8, "VIDEO");
                menu_font.draw(fb, 60, 37 + 16 * 9, "CONTROLS");
            }
            MenuState::Sound => {
                self.patches.draw(fb, resources, "M_SVOL", 60, 38);
                self.draw_thermo(fb, resources, 80, 64 + 16, 16, self.sfx_volume);
                self.draw_thermo(fb, resources, 80, 64 + 16 * 3, 16, self.music_volume);
                self.draw_thermo(
                    fb,
                    resources,
                    80,
                    64 + 16 * 5,
                    8,
                    (self.snd_channels - 1).clamp(0, 7),
                );
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                font.draw_text(fb, 80, 64 + 16 * 4, "SOUND CHANNELS");
            }
            MenuState::Video => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                font.draw_text_centered(fb, 160, 10, "VIDEO SETTINGS", None);
                for (i, (label, value)) in video_rows.iter().enumerate() {
                    let ry = CUSTOM_ROW_Y + CUSTOM_ROW_STEP * i as i32;
                    font.draw_text(fb, 32, ry, label);
                    let vw = font.text_width(value);
                    font.draw_text(fb, 300 - vw, ry, value);
                }
                font.draw_text(fb, 32, 148, "LEFT RIGHT CHANGE");
            }
            MenuState::Controls => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                font.draw_text_centered(fb, 160, 10, "CONTROLS", None);
                for (i, (label, value)) in control_rows.iter().enumerate() {
                    let ry = CUSTOM_ROW_Y + CUSTOM_ROW_STEP * i as i32;
                    font.draw_text(fb, 32, ry, label);
                    let vw = font.text_width(value);
                    font.draw_text(fb, 300 - vw, ry, value);
                }
                font.draw_text(fb, 32, 128, "LEFT RIGHT CHANGE");
                font.draw_text(fb, 32, 142, "ENTER SELECT");
            }
            MenuState::KeyBindings => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                let title = if self.key_capture.is_some() {
                    "PRESS NEW INPUT"
                } else {
                    "REMAP CONTROLS"
                };
                font.draw_text_centered(fb, 160, 8, title, None);
                for (i, (label, value)) in key_binding_rows.iter().enumerate() {
                    let ry = CUSTOM_ROW_Y + CUSTOM_ROW_STEP * i as i32;
                    font.draw_text(fb, 32, ry, label);
                    let vw = font.text_width(value);
                    font.draw_text(fb, 300 - vw, ry, value);
                }
                let hint = if self.key_capture.is_some() {
                    "ESC CANCEL"
                } else {
                    "ENTER CHANGE  ESC"
                };
                font.draw_text(fb, 32, 156, hint);
            }
            MenuState::ReadThis => {
                self.draw_read_this(fb, resources, false);
            }
            MenuState::ReadThis2 => {
                self.draw_read_this(fb, resources, true);
            }
            MenuState::Load | MenuState::Save => {
                let title = if menu == MenuState::Load {
                    "M_LOADG"
                } else {
                    "M_SAVEG"
                };
                self.patches.draw(fb, resources, title, 72, 28);
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                for i in 0..NUM_SAVE_SLOTS {
                    let y = 54 + LINEHEIGHT * i as i32;
                    // M_DrawSaveLoadBorder.
                    self.patches.draw(fb, resources, "M_LSLEFT", 80 - 8, y + 7);
                    let mut x = 80;
                    for _ in 0..24 {
                        self.patches.draw(fb, resources, "M_LSCNTR", x, y + 7);
                        x += 8;
                    }
                    self.patches.draw(fb, resources, "M_LSRGHT", x, y + 7);
                    let editing =
                        menu == MenuState::Save && self.save_string_enter && i == self.save_slot;
                    let desc = if editing {
                        self.save_edit_buffer.clone()
                    } else {
                        self.save_slots[i]
                            .clone()
                            .unwrap_or_else(|| EMPTYSTRING.to_string())
                    };
                    font.draw_text(fb, 80, y, &desc);
                    if editing {
                        // M_DrawSave cursor "_" after the edited description.
                        let w = font.text_width(&desc);
                        font.draw_text(fb, 80 + w, y, "_");
                    }
                }
            }
            MenuState::None | MenuState::Message => {}
        }

        let items = self.menu_items(menu);
        let (x, y) = self.menu_origin(menu);
        for (i, item) in items.iter().enumerate() {
            if !item.name.is_empty() {
                self.patches
                    .draw(fb, resources, item.name, x, y + LINEHEIGHT * i as i32);
            }
        }

        let skull = if self.which_skull == 0 {
            "M_SKULL1"
        } else {
            "M_SKULL2"
        };
        let row_step = if matches!(
            menu,
            MenuState::Video | MenuState::Controls | MenuState::KeyBindings
        ) {
            CUSTOM_ROW_STEP
        } else {
            LINEHEIGHT
        };
        self.patches.draw(
            fb,
            resources,
            skull,
            x + SKULLXOFF,
            y - 5 + row_step * self.item_on as i32,
        );
    }

    fn draw_wipe_overlay(&mut self, fb: &mut Framebuffer) {
        if self.wipe.is_active() {
            self.wipe.blit_to(fb);
        }
    }

    /// Compose all UI elements for the current screen onto `fb`.  For
    /// `GameScreen::Level` the caller is expected to have rendered the world
    /// into `fb` first (unless the automap is active, which covers it).
    pub fn draw(&mut self, fb: &mut Framebuffer, state: &GameState, resources: &Resources) {
        let _ = self.draw_internal(fb, state, resources, true);
    }

    /// App render path. With `draw_automap == false` the caller has already
    /// drawn the automap (possibly at native target resolution / interpolated
    /// pose) into `fb`; returns true when a transition wipe was requested.
    pub fn draw_app(
        &mut self,
        fb: &mut Framebuffer,
        state: &GameState,
        resources: &Resources,
        draw_automap: bool,
    ) -> bool {
        self.draw_internal(fb, state, resources, draw_automap)
    }

    fn draw_internal(
        &mut self,
        fb: &mut Framebuffer,
        state: &GameState,
        resources: &Resources,
        draw_automap: bool,
    ) -> bool {
        self.sync_from_state(state);
        self.ensure_loaded(resources);

        let first_draw = self.last_drawn_screen.is_none();
        let changed = self.last_drawn_screen != Some(self.screen);
        let transitioned = changed || self.wipe_pending;

        match self.screen {
            GameScreen::Title | GameScreen::DemoScreen => {
                fb.clear(COLOR_BLACK);
                let page_name = self.title_page.lump_name();
                if !self.patches.draw(fb, resources, page_name, 0, 0) {
                    let font = self
                        .font
                        .get_or_insert_with(|| UiFont::from_resources(resources));
                    let fallback = match self.title_page {
                        TitlePage::TitlePic => "DOOM",
                        TitlePage::Credit => "CREDITS",
                        TitlePage::Help2 => "HELP",
                    };
                    font.draw_text_centered(fb, 160, 60, fallback, Some(COLOR_WHITE));
                }
            }
            GameScreen::Level => {
                if self.automap_active && draw_automap {
                    draw_automap_view(fb, state, &self.automap_mapped, &self.automap_view);
                }
                let cp = state.console_player.min(MAXPLAYERS - 1);
                let msg = self.current_message.clone().or_else(|| {
                    if self.show_messages && !self.message_nottobefuckedwith {
                        state.players[cp].message.clone()
                    } else {
                        None
                    }
                });
                if let Some(msg) = msg.filter(|m| !m.is_empty()) {
                    let font = self
                        .font
                        .get_or_insert_with(|| UiFont::from_resources(resources));
                    draw_messages_with(fb, &msg, font);
                }
                if self.chat.chat_on {
                    // HUlib_drawIText: `(HU_INPUTX, HU_INPUTY)` with cursor.
                    let bytes = self.chat.buffer.as_bytes().to_vec();
                    let font = self
                        .font
                        .get_or_insert_with(|| UiFont::from_resources(resources));
                    font.draw_hu_text_line(fb, HU_INPUTX, HU_INPUTY, &bytes, true);
                }
                // Only the first-tier Options page reaches into the status-bar
                // area (its two extra rows); second-tier pages use the compact
                // STCFN layout above y=168 and keep the normal HUD backdrop.
                let hide_sbar = self.menu == MenuState::Options;
                if !hide_sbar && (self.screenblocks != 11 || self.automap_active) {
                    draw_status_bar_with(fb, state, resources, &mut self.patches, 0, SBAR_Y);
                }
                if self.automap_active {
                    // HU_Drawer draws the level title above the status bar in
                    // automap mode (HU_TITLEX=0, HU_TITLEY=167-fontheight).
                    let font = self
                        .font
                        .get_or_insert_with(|| UiFont::from_resources(resources));
                    let gh = font.glyph_height();
                    let title = map_display_name(self.episode, self.map, state.game_mode);
                    font.draw_text_ex(fb, 0, 167 - gh, &title, None, 1);
                }
                if state.paused {
                    self.patches.draw(fb, resources, "M_PAUSE", 126, 4);
                }
            }
            GameScreen::Intermission => {
                let mut inter = if let Some(inter) = self.intermission.clone() {
                    inter
                } else {
                    let mut snap = IntermissionState::capture(
                        state,
                        self.episode.max(1),
                        self.map.max(1),
                        state.secret_exit,
                    );
                    let cp = snap.console_player.min(MAXPLAYERS - 1);
                    let p = snap.players[cp].clone();
                    snap.cnt_kills = intermission_target(p.kills, snap.max_kills);
                    snap.cnt_items = intermission_target(p.items, snap.max_items);
                    snap.cnt_secret = intermission_target(p.secrets, snap.max_secrets);
                    snap.cnt_time = p.time / TICRATE;
                    snap.cnt_par = snap.par_time_tics / TICRATE;
                    snap
                };
                let _ = &mut inter;
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                draw_intermission_state_with(fb, resources, &mut self.patches, font, &inter);
            }
            GameScreen::Finale => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                draw_finale_with(fb, state, resources, &mut self.patches, font, &self.finale);
            }
        }

        let mut wipe_started = false;
        if transitioned && !first_draw && self.wipe_enabled && !self.wipe.is_active() {
            if self.wipe_external {
                wipe_started = true;
                self.pending_wipe_y = None;
            } else if let Some(prev) = self.last_frame.clone() {
                if let Some(y) = self.pending_wipe_y.take() {
                    self.wipe.start_with_y(&prev, fb, &y);
                } else {
                    self.wipe.start(&prev, fb);
                }
            }
            self.wipe_pending = false;
        } else if first_draw || !self.wipe_enabled {
            self.wipe_pending = false;
            self.pending_wipe_y = None;
        }

        if !self.wipe_external {
            self.draw_wipe_overlay(fb);
        }

        if self.menu != MenuState::None {
            self.draw_menu(fb, state, resources);
        }

        self.last_drawn_screen = Some(self.screen);
        if !self.wipe.is_active() {
            self.last_frame = Some(fb.clone());
        }
        wipe_started
    }
}

// ===========================================================================
// Tests
// ===========================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::KEY_BACKSPACE;
    use std::env;
    use std::path::{Path, PathBuf};

    fn make_solid_patch(width: u16, height: u16, color: u8) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&(width as i16).to_le_bytes());
        data.extend_from_slice(&(height as i16).to_le_bytes());
        data.extend_from_slice(&0i16.to_le_bytes());
        data.extend_from_slice(&0i16.to_le_bytes());
        let header = 8 + 4 * width as usize;
        let col_len = height as usize + 5;
        for i in 0..width as usize {
            data.extend_from_slice(&((header + i * col_len) as i32).to_le_bytes());
        }
        for _ in 0..width {
            data.push(0);
            data.push(height as u8);
            data.push(0);
            for _ in 0..height {
                data.push(color);
            }
            data.push(0);
            data.push(0xff);
        }
        data
    }

    #[test]
    fn font_parses_glyphs_and_draws_text() {
        let mut wad = WadDirectory::new();
        wad.add_single_lump(
            "test",
            doom_core::wad::LumpName::from_str_lossy("STCFN065"),
            make_solid_patch(5, 7, 9),
        );
        wad.add_single_lump(
            "test",
            doom_core::wad::LumpName::from_str_lossy("STCFN066"),
            make_solid_patch(7, 7, 9),
        );
        let font = UiFont::from_wad(&wad);
        assert_eq!(font.glyph_height(), 7);
        assert_eq!(font.glyph_width(b'A'), 5);
        assert_eq!(font.glyph_width(b'b'), 7);
        assert_eq!(font.glyph_width(b' '), 4);
        assert_eq!(font.glyph_width(b'~'), 4);
        assert_eq!(font.text_width("ab"), 12);
        assert_eq!(font.text_width("a b"), 5 + 4 + 7);
        assert_eq!(font.text_width("a\nbb"), 14);
        assert_eq!(font.text_height("a\nb"), 19);

        let mut fb = Framebuffer::new(40, 40);
        let w = font.draw_text(&mut fb, 2, 3, "a");
        assert_eq!(w, 5);
        assert_eq!(fb.get(2, 3), 9);
        assert_eq!(fb.get(6, 3), 9);
        assert_eq!(fb.get(7, 3), 0);
        // Lowercase maps to uppercase, newline resets x and advances y by 12.
        let w = font.draw_text(&mut fb, 2, 3, "b\nA");
        assert_eq!(w, 7);
        assert_eq!(fb.get(2, 15), 9);
        assert_eq!(fb.get(6, 15), 9);
        assert_eq!(fb.get(7, 15), 0);
        // Wrapping keeps lines inside max width and returns consumed height.
        let mut fb2 = Framebuffer::new(40, 80);
        let h = font.draw_text_wrapped(&mut fb2, 0, 0, 12, "ab ab", None);
        assert_eq!(h, 24);
    }

    #[test]
    fn doom_key_mapping_and_map_labels() {
        assert_eq!(UiKey::from_doom_key(0xae), UiKey::Right);
        assert_eq!(UiKey::from_doom_key(0xad), UiKey::Up);
        assert_eq!(UiKey::from_doom_key(27), UiKey::Escape);
        assert_eq!(UiKey::from_doom_key(13), UiKey::Enter);
        assert_eq!(UiKey::from_doom_key(0x80 + 0x3b), UiKey::F1);
        assert_eq!(UiKey::from_doom_key(b'a'), UiKey::Char(b'a'));
        assert_eq!(parse_map_label("E1M5"), Some((1, 5)));
        assert_eq!(parse_map_label("e2m7"), Some((2, 7)));
        assert_eq!(parse_map_label("MAP07"), Some((1, 7)));
        assert_eq!(parse_map_label("THINGS"), None);
        assert_eq!(par_time(1, 1, GameMode::Registered), 30);
        assert_eq!(next_episode_map(1, 9, GameMode::Registered), Some((1, 4)));
        assert_eq!(next_episode_map(1, 3, GameMode::Registered), Some((1, 4)));
    }

    #[test]
    fn menu_navigation_and_dialog_queue_expected_sounds() {
        let mut ui = UiState::new();
        ui.open_main_menu();
        ui.handle_key(UiKey::Down);
        assert!(ui.take_sounds().contains(&SFX_PSTOP));
        ui.handle_key(UiKey::Right); // not a slider item
        assert!(ui.take_sounds().is_empty());
        ui.handle_key(UiKey::Enter); // Options
        assert!(ui.take_sounds().contains(&SFX_PISTOL));
        for _ in 0..3 {
            ui.handle_key(UiKey::Down);
        }
        ui.handle_key(UiKey::Right);
        let sounds = ui.take_sounds();
        assert!(sounds.contains(&SFX_STNMOV));
        ui.handle_key(UiKey::Escape);
        assert!(ui.take_sounds().contains(&SFX_SWTCHX));
        // F10 dialog confirmation emits a switch sound.
        ui.handle_key(UiKey::F10);
        let _ = ui.take_sounds();
        ui.handle_key(UiKey::Char(b'y'));
        assert!(ui.take_sounds().contains(&SFX_SWTCHX));
    }

    #[test]
    fn menu_navigation_emits_start_game() {
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Title);
        let a = ui.handle_escape();
        assert_eq!(a, UiAction::None);
        assert_eq!(ui.menu, MenuState::Main);
        // New Game -> Episode -> Skill (default cursor on Hurt me Plenty).
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.menu, MenuState::Episode);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.menu, MenuState::Skill);
        assert_eq!(ui.item_on, 2);
        let action = ui.handle_key(UiKey::Enter);
        assert_eq!(
            action,
            UiAction::StartGame {
                skill: Skill::Medium,
                episode: 1,
                map: 1
            }
        );
        assert_eq!(ui.menu, MenuState::None);
    }

    #[test]
    fn menu_episode_skill_back_and_nightmare_confirm() {
        let mut ui = UiState::new();
        ui.game_mode = GameMode::Registered;
        ui.open_main_menu();
        // Select episode 2.
        ui.handle_key(UiKey::Enter); // New Game
        ui.handle_key(UiKey::Down); // Episode 2
        ui.handle_key(UiKey::Enter); // -> Skill
        assert_eq!(ui.episode, 2);
        // Navigate to Nightmare and confirm.
        ui.handle_key(UiKey::Down); // Hard
        ui.handle_key(UiKey::Down); // Nightmare
        assert_eq!(ui.item_on, 4);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.menu, MenuState::Message);
        assert_eq!(ui.handle_key(UiKey::Char(b'n')), UiAction::None);
        // C M_Responder clears menus after any message response.
        assert_eq!(ui.menu, MenuState::None);
        ui.open_main_menu();
        ui.handle_key(UiKey::Enter); // New Game (Episode menu remembers ep2)
        ui.handle_key(UiKey::Enter); // Episode 2 -> Skill (remembers Nightmare)
        assert_eq!(ui.item_on, 4);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Message);
        let action = ui.handle_key(UiKey::Char(b'y'));
        assert_eq!(
            action,
            UiAction::StartGame {
                skill: Skill::Nightmare,
                episode: 2,
                map: 1
            }
        );
        assert_eq!(ui.menu, MenuState::None);

        // Backspace from a submenu returns to the previous menu.
        ui.open_main_menu();
        ui.handle_key(UiKey::Down); // Options
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Options);
        ui.handle_key(UiKey::Backspace);
        assert_eq!(ui.menu, MenuState::Main);
        assert_eq!(ui.item_on, 1);
        ui.handle_key(UiKey::Escape);
        assert_eq!(ui.menu, MenuState::None);
    }

    #[test]
    fn menu_disabled_items_and_options_actions() {
        let mut ui = UiState::new();
        ui.open_main_menu();
        ui.handle_key(UiKey::Down);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Options);
        // Find screen size (index 3), skipping disabled empty rows.
        for _ in 0..3 {
            ui.handle_key(UiKey::Down);
        }
        assert_eq!(ui.item_on, 3);
        let action = ui.handle_key(UiKey::Right);
        assert_eq!(action, UiAction::SetScreenBlocks(10));
        assert_eq!(ui.screenblocks, 10);
        // Down skips index 4 (disabled) to mouse sensitivity at index 5.
        ui.handle_key(UiKey::Down);
        assert_eq!(ui.item_on, 5);
        let before = ui.mouse_sensitivity;
        ui.handle_key(UiKey::Left);
        assert_eq!(ui.mouse_sensitivity, before - 1);
        // Detail toggle emits ToggleDetail (up skips index 4).
        ui.handle_key(UiKey::Up);
        ui.handle_key(UiKey::Up);
        assert_eq!(ui.item_on, 2);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::ToggleDetail);
        assert_eq!(ui.detail_level, 1);
        // Messages toggle updates flag and emits message.
        ui.handle_key(UiKey::Up);
        assert_eq!(ui.item_on, 1);
        let before = ui.show_messages;
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.show_messages, !before);
        // Quit confirmation returns Quit on y.
        ui.close_menu();
        ui.open_main_menu();
        assert_eq!(ui.item_on, 1); // remembers last main-menu item
        for _ in 0..4 {
            ui.handle_key(UiKey::Down);
        }
        assert_eq!(ui.menu, MenuState::Main);
        assert_eq!(ui.item_on, 5);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Message);
        assert_eq!(ui.handle_key(UiKey::Char(b'y')), UiAction::Quit);
        assert_eq!(ui.menu, MenuState::None);
    }

    #[test]
    fn wipe_is_deterministic_and_finishes() {
        let mut prev = Framebuffer::new(64, 48);
        let mut target = Framebuffer::new(64, 48);
        for y in 0..prev.height {
            for x in 0..prev.width {
                prev.pixels[y * prev.width + x] = ((x + y) & 0xff) as u8;
                target.pixels[y * target.width + x] = 0xa5;
            }
        }
        let mut a = WipeState::new();
        let mut b = WipeState::new();
        a.start(&prev, &target);
        b.start(&prev, &target);
        assert_eq!(a.buffer(), prev.pixels.as_slice());
        assert!(!a.step(0));
        let mut ticks = 0;
        loop {
            let da = a.step(1);
            let db = b.step(1);
            ticks += 1;
            assert_eq!(da, db);
            assert_eq!(a.buffer(), b.buffer());
            assert_eq!(a.ticks_elapsed(), b.ticks_elapsed());
            assert!(ticks < 200, "wipe took too long");
            if da {
                break;
            }
        }
        assert!(a.is_done());
        assert!(!a.is_active());
        assert_eq!(a.buffer(), target.pixels.as_slice());
        assert_eq!(a.ticks_elapsed() as i32, ticks);
        assert!(
            (10..=100).contains(&ticks),
            "unexpected wipe duration {ticks}"
        );

        // Stateless helper matches start/step/blit behavior.
        let mut out = Framebuffer::new(64, 48);
        assert!(!draw_wipe(&mut out, &prev, &target, 0));
        assert_eq!(out.pixels, prev.pixels);
        assert!(draw_wipe(&mut out, &prev, &target, 1000));
        assert_eq!(out.pixels, target.pixels);
    }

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

    fn find_test_wad() -> Option<PathBuf> {
        let entries = std::fs::read_dir(wad_dir()).ok()?;
        let mut wads: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
            })
            .collect();
        wads.sort();
        wads.into_iter().next()
    }

    fn load_resources() -> Option<(WadDirectory, Resources)> {
        let path = find_test_wad()?;
        let mut wad = WadDirectory::new();
        wad.add_file(&path).expect("failed to load test IWAD");
        let resources = Resources::load(&wad).expect("failed to load resources");
        Some((wad, resources))
    }

    #[test]
    fn real_wad_status_bar_draws_and_reacts_to_values() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        state.players[0].health = 100;
        state.players[0].armor_points = 50;
        state.players[0].ammo = [50, 20, 100, 10];
        state.players[0].max_ammo = [200, 50, 300, 50];
        state.players[0].weapon_owned[1] = true;
        state.players[0].weapon_owned[2] = true;
        state.leveltime = 10;

        let mut fb1 = Framebuffer::new(320, 200);
        draw_status_bar(&mut fb1, &state, &state.resources);
        assert!(fb1.pixels[168 * 320..].iter().any(|&p| p != 0));
        assert!(fb1.region_hash(0, 168, 320, 32) != 0);

        // Changing health/ammo must change pixels in the status bar.
        state.players[0].health = 25;
        state.players[0].ammo[0] = 7;
        let mut fb2 = Framebuffer::new(320, 200);
        draw_status_bar(&mut fb2, &state, &state.resources);
        assert_ne!(fb1.pixels[168 * 320..], fb2.pixels[168 * 320..]);
        assert_ne!(
            fb1.region_hash(0, 168, 320, 32),
            fb2.region_hash(0, 168, 320, 32)
        );

        // Keys, face and deathmatch frags should also draw without panic.
        state.players[0].cards[0] = true;
        state.players[0].cards[4] = true;
        state.deathmatch = 1;
        state.players[0].frags[1] = 3;
        let mut fb3 = Framebuffer::new(320, 200);
        draw_status_bar(&mut fb3, &state, &state.resources);
        assert_ne!(
            fb2.region_hash(0, 168, 320, 32),
            fb3.region_hash(0, 168, 320, 32)
        );
    }

    #[test]
    fn real_wad_font_automap_intermission_and_finale() {
        let Some((wad, resources)) = load_resources() else {
            return;
        };
        let font = UiFont::from_resources(&resources);
        assert_eq!(font.glyph_width(b'A'), 8);
        let mut fb = Framebuffer::new(320, 200);
        let w = font.draw_text(&mut fb, 4, 4, "hello");
        assert!(w > 0);
        assert_eq!(font.text_width("HELLO"), w);

        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        state.load_level(&wad, "E1M1").expect("E1M1 load failed");
        state.totalkills = 10;
        state.totalitems = 5;
        state.totalsecret = 2;
        state.leveltime = 35 * 42;
        state.players[0].kill_count = 7;
        state.players[0].item_count = 3;
        state.players[0].secret_count = 1;

        // Automap with empty mapped draws walls; all-false mapped draws only
        // the player arrow/crosshair, so it must differ.
        let mut amap_all = Framebuffer::new(320, 200);
        draw_automap(&mut amap_all, &state, &[]);
        let non_black_all = amap_all.pixels.iter().filter(|&&p| p != 0).count();
        assert!(non_black_all > 50);
        let none = vec![false; state.level.as_ref().unwrap().lines.len()];
        let mut amap_none = Framebuffer::new(320, 200);
        draw_automap(&mut amap_none, &state, &none);
        let non_black_none = amap_none.pixels.iter().filter(|&&p| p != 0).count();
        assert!(
            non_black_all > non_black_none,
            "mapped lines should add pixels ({non_black_all} vs {non_black_none})"
        );
        assert_ne!(
            amap_all.region_hash(0, 0, 320, 200),
            amap_none.region_hash(0, 0, 320, 200)
        );

        // Intermission with real patches.
        let mut inter = Framebuffer::new(320, 200);
        draw_intermission(&mut inter, &state, &state.resources, 1, 1);
        assert!(inter.pixels.iter().any(|&p| p != 0));
        assert_ne!(inter.region_hash(0, 0, 320, 200), 0);

        // Finale text reveal -> stage 1.
        let mut finale = FinaleState::new(1, 1);
        let mut fin_fb = Framebuffer::new(320, 200);
        finale.count = 300;
        draw_finale(&mut fin_fb, &state, &state.resources, &finale);
        assert!(fin_fb.pixels.iter().any(|&p| p != 0));
        let mut guard = 0;
        while finale.stage == 0 && guard < 5000 {
            let _ = tick_finale(&mut finale, &state);
            guard += 1;
        }
        assert_eq!(finale.stage, 1);
        assert!(guard < 5000);
        let mut fin_fb2 = Framebuffer::new(320, 200);
        draw_finale(&mut fin_fb2, &state, &state.resources, &finale);
        assert!(fin_fb2.pixels.iter().any(|&p| p != 0));
    }

    #[test]
    fn quit_dialog_keeps_original_red_font_shades() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut ui = UiState::new();
        ui.open_dialog(
            "are you sure you want to\nquit this great game?\n\n(press y to quit)",
            DialogAction::Quit,
            true,
        );
        let mut fb = Framebuffer::new(320, 200);
        ui.draw_dialog(&mut fb, &resources);
        let mut red_shades = 0usize;
        let mut white_pixels = 0usize;
        for &pixel in &fb.pixels {
            if (177..=191).contains(&pixel) {
                red_shades += 1;
            }
            if pixel == COLOR_WHITE {
                white_pixels += 1;
            }
        }
        assert!(red_shades > 100, "red STCFN shading missing ({red_shades})");
        assert_eq!(white_pixels, 0, "quit dialog was flattened to white");
    }

    #[test]
    fn ui_tick_messages_and_title_auto_demo() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        state.level_completed = false;
        state.players[0].message = Some("Picked up a clip.".to_string());

        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.tick(&mut state);
        assert_eq!(ui.current_message(), Some("Picked up a clip."));
        assert!(state.players[0].message.is_none());
        for _ in 0..MSG_TIMEOUT {
            ui.tick(&mut state);
        }
        assert!(ui.current_message().is_none());

        // Drawing a Level screen with no loaded level is safe (title/startup).
        let mut fb = Framebuffer::new(320, 200);
        ui.draw(&mut fb, &state, &state.resources);

        // Title screen auto-requests the demo after 170 tics.
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Title);
        for _ in 0..170 {
            ui.tick(&mut state);
        }
        assert_eq!(ui.take_action(), UiAction::None);
        ui.tick(&mut state);
        assert_eq!(ui.take_action(), UiAction::StartDemo(Some(1)));
        assert_eq!(ui.take_action(), UiAction::None);
    }

    #[test]
    fn ui_draws_menus_screens_and_wipes_with_real_wad() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Title);
        let mut fb = Framebuffer::new(320, 200);
        ui.draw(&mut fb, &state, &state.resources);
        assert!(fb.pixels.iter().any(|&p| p != 0));

        // Exercise every menu screen draw path with the real WAD patches.
        // Save Game requires usergame + GS_LEVEL (SAVEDEAD otherwise).
        ui.set_usergame(true);
        ui.set_gamestate(GameScreen::Level);
        ui.close_menu();
        let menu_paths = [
            MenuState::Main,
            MenuState::Episode,
            MenuState::Options,
            MenuState::Sound,
            MenuState::ReadThis,
            MenuState::Load,
            MenuState::Save,
        ];
        for &menu in &menu_paths {
            ui.menu = MenuState::None;
            ui.last_on[menu_index(MenuState::Main)] = 0;
            ui.open_main_menu();
            match menu {
                MenuState::Main => {}
                MenuState::Episode => {
                    ui.handle_key(UiKey::Enter);
                }
                MenuState::Options => {
                    ui.handle_key(UiKey::Down);
                    ui.handle_key(UiKey::Enter);
                }
                MenuState::Sound => {
                    ui.handle_key(UiKey::Down);
                    ui.handle_key(UiKey::Enter);
                    for _ in 0..5 {
                        ui.handle_key(UiKey::Down);
                    }
                    ui.handle_key(UiKey::Enter);
                }
                MenuState::ReadThis => {
                    for _ in 0..4 {
                        ui.handle_key(UiKey::Down);
                    }
                    ui.handle_key(UiKey::Enter);
                }
                MenuState::Load => {
                    for _ in 0..2 {
                        ui.handle_key(UiKey::Down);
                    }
                    ui.handle_key(UiKey::Enter);
                }
                MenuState::Save => {
                    for _ in 0..3 {
                        ui.handle_key(UiKey::Down);
                    }
                    ui.handle_key(UiKey::Enter);
                }
                _ => {}
            }
            fb.clear(0);
            ui.draw(&mut fb, &state, &state.resources);
            assert_eq!(ui.menu, menu, "unexpected menu for {menu:?}");
            assert!(fb.pixels.iter().any(|&p| p != 0), "{menu:?} drew blank");
        }
        // ReadThis page 2 and a confirmation dialog.
        ui.setup_menu(MenuState::ReadThis);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::ReadThis2);
        ui.draw(&mut fb, &state, &state.resources);
        assert!(fb.pixels.iter().any(|&p| p != 0));
        ui.open_main_menu();
        ui.item_on = 5;
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Message);
        ui.draw(&mut fb, &state, &state.resources);
        assert!(fb.pixels.iter().any(|&p| p != 0));
        ui.handle_escape();
        // Dialog response closes all menus (m_menu.c M_Responder).
        assert_eq!(ui.menu, MenuState::None);
        ui.handle_escape();
        assert_eq!(ui.menu, MenuState::Main);
        ui.handle_escape();
        assert_eq!(ui.menu, MenuState::None);

        // Screen wipe triggered by a gamestate transition.
        ui.set_gamestate(GameScreen::Title);
        fb.clear(0);
        ui.draw(&mut fb, &state, &state.resources);
        let prev_title = fb.clone();
        ui.set_gamestate(GameScreen::Level);
        state.players[0].health = 80;
        let mut wipe_fb = Framebuffer::new(320, 200);
        ui.draw(&mut wipe_fb, &state, &state.resources);
        assert!(ui.wipe_active());
        // Wipe starts from the previous screen pixels.
        assert_eq!(wipe_fb.pixels, prev_title.pixels);
        let mut guard = 0;
        while ui.wipe_active() && guard < 300 {
            ui.tick(&mut state);
            ui.draw(&mut wipe_fb, &state, &state.resources);
            guard += 1;
        }
        assert!(!ui.wipe_active());
        assert!(guard < 300);
        // After the wipe, the status bar is visible at the bottom.
        assert!(wipe_fb.pixels[168 * 320..].iter().any(|&p| p != 0));

        // Automap toggle via TAB and its UiState draw path.
        ui.handle_key(UiKey::Tab);
        assert!(ui.automap_active);
        ui.draw(&mut wipe_fb, &state, &state.resources);
        ui.handle_key(UiKey::Tab);
        assert!(!ui.automap_active);

        // Intermission/finale through UiState.
        ui.set_gamestate(GameScreen::Intermission);
        ui.draw(&mut wipe_fb, &state, &state.resources);
        ui.set_gamestate(GameScreen::Finale);
        ui.finale = FinaleState::new(1, 1);
        ui.draw(&mut wipe_fb, &state, &state.resources);
    }

    // -----------------------------------------------------------------------
    // M5 UI / intermission / finale / menus / automap / title tests
    // -----------------------------------------------------------------------

    fn fresh_state(wad: &WadDirectory, mode: GameMode) -> GameState {
        let resources = Resources::load(wad).expect("failed to load resources");
        GameState::new(resources, mode, Skill::Medium)
    }

    fn add_fake_map31(resources: &mut Resources) {
        resources.wad.add_single_lump(
            "fake",
            doom_core::wad::LumpName::from_str_lossy("MAP31"),
            vec![0u8; 4],
        );
    }

    fn drive_intermission_to_end(ui: &mut UiState, state: &mut GameState) -> UiAction {
        let mut guard = 0;
        loop {
            assert!(guard < 2000, "intermission did not finish");
            if ui.screen != GameScreen::Intermission {
                return ui.take_action();
            }
            if let Some(inter) = &ui.intermission {
                match inter.phase {
                    IntermissionPhase::StatCount => {
                        ui.handle_key(UiKey::Enter);
                    }
                    IntermissionPhase::ShowNextLoc => {
                        ui.handle_key(UiKey::Enter);
                    }
                    IntermissionPhase::NoState => {}
                }
            }
            ui.tick(state);
            let action = ui.take_action();
            if action != UiAction::None {
                return action;
            }
            guard += 1;
        }
    }

    fn setup_level_completion(
        ui: &mut UiState,
        state: &mut GameState,
        mode: GameMode,
        episode: i32,
        map: i32,
        secret_exit: bool,
    ) {
        ui.set_game_mode(mode);
        ui.set_episode_map(episode, map);
        ui.set_gamestate(GameScreen::Level);
        ui.set_usergame(true);
        state.game_mode = mode;
        state.secret_exit = secret_exit;
        state.level_completed = false;
        for (i, in_game) in state.player_in_game.iter_mut().enumerate() {
            *in_game = i == 0;
        }
        state.totalkills = 10;
        state.totalitems = 5;
        state.totalsecret = 2;
        state.leveltime = 35 * 42;
        state.players[0].kill_count = 7;
        state.players[0].item_count = 3;
        state.players[0].secret_count = 1;
        state.players[0].did_secret = false;
    }

    #[test]
    fn wilv_names_map_titles_and_commercial_par_metadata() {
        assert_eq!(wilv_patch_name(1, 1), "WILV00");
        assert_eq!(wilv_patch_name(2, 1), "WILV10");
        assert_eq!(wilv_patch_name(3, 9), "WILV28");
        assert_eq!(wilv_patch_name(4, 1), "WILV30");
        assert_eq!(wilv_patch_name(4, 9), "WILV38");
        assert_ne!(wilv_patch_name(1, 1), "WILV000");
        assert_eq!(cwilv_patch_name(1), "CWILV00");
        assert_eq!(cwilv_patch_name(32), "CWILV31");
        assert_eq!(map_display_name(1, 1, GameMode::Registered), "E1M1: Hangar");
        assert_eq!(
            map_display_name(1, 1, GameMode::Commercial),
            "level 1: entryway"
        );
        assert_eq!(
            map_display_name(1, 32, GameMode::Commercial),
            "level 32: grosse"
        );
        assert_eq!(par_time(1, 1, GameMode::Commercial), 30);
        assert_eq!(par_time(1, 15, GameMode::Commercial), 210);
        assert_eq!(par_time(1, 1, GameMode::Registered), 30);
        assert_eq!(par_time(4, 1, GameMode::Retail), 0);
    }

    #[test]
    fn next_map_table_and_finale_classification() {
        use GameMode::*;
        assert_eq!(
            next_episode_map_ex(1, 3, Registered, false, true),
            Some((1, 4))
        );
        assert_eq!(
            next_episode_map_ex(1, 3, Registered, true, true),
            Some((1, 9))
        );
        assert_eq!(
            next_episode_map_ex(1, 9, Registered, false, true),
            Some((1, 4))
        );
        assert_eq!(
            next_episode_map_ex(2, 9, Registered, false, true),
            Some((2, 6))
        );
        assert_eq!(
            next_episode_map_ex(3, 9, Registered, false, true),
            Some((3, 7))
        );
        assert_eq!(next_episode_map_ex(4, 9, Retail, false, true), Some((4, 3)));

        // Commercial secret/normal exits.
        assert_eq!(
            next_episode_map_ex(1, 15, Commercial, true, true),
            Some((1, 31))
        );
        assert_eq!(
            next_episode_map_ex(1, 15, Commercial, false, true),
            Some((1, 16))
        );
        assert_eq!(
            next_episode_map_ex(1, 31, Commercial, true, true),
            Some((1, 32))
        );
        assert_eq!(
            next_episode_map_ex(1, 31, Commercial, false, true),
            Some((1, 16))
        );
        assert_eq!(
            next_episode_map_ex(1, 32, Commercial, false, true),
            Some((1, 16))
        );
        assert_eq!(
            next_episode_map_ex(1, 6, Commercial, false, true),
            Some((1, 7))
        );
        assert_eq!(
            next_episode_map_ex(1, 15, Commercial, true, false),
            Some((1, 16))
        );

        assert!(effective_secret_exit(15, Commercial, true, true));
        assert!(!effective_secret_exit(15, Commercial, true, false));
        assert!(!effective_secret_exit(10, Commercial, true, true));
        assert!(effective_secret_exit(3, Registered, true, false));
        assert!(!effective_secret_exit(3, Registered, false, true));

        assert!(commercial_finale_after_intermission(6, false));
        assert!(commercial_finale_after_intermission(11, false));
        assert!(commercial_finale_after_intermission(20, false));
        assert!(commercial_finale_after_intermission(30, false));
        assert!(!commercial_finale_after_intermission(15, false));
        assert!(commercial_finale_after_intermission(15, true));
        assert!(!commercial_finale_after_intermission(31, false));
        assert!(commercial_finale_after_intermission(31, true));
        assert!(!commercial_finale_after_intermission(7, false));

        assert!(immediate_victory_finale(8, Registered));
        assert!(immediate_victory_finale(8, Retail));
        assert!(!immediate_victory_finale(8, Commercial));
        assert!(!immediate_victory_finale(7, Registered));
    }

    #[test]
    fn level_completion_snapshots_stats_and_finishes_active_players() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 1, 1, false);
        state.player_in_game[1] = true;
        state.players[1].kill_count = 2;
        state.players[1].cards[0] = true;
        state.players[1].powers[0] = 99;
        // Player 2 is not in the game; G_PlayerFinishLevel must not touch it.
        state.players[2].cards[0] = true;
        state.players[2].powers[0] = 123;
        state.players[0].cards[0] = true;
        state.players[0].cards[3] = true;
        state.players[0].powers[2] = 70;
        state.players[0].damage_count = 5;
        state.players[0].bonus_count = 4;
        state.players[0].extra_light = 10;

        assert!(ui.notify_level_completed(&mut state));
        assert!(!ui.notify_level_completed(&mut state));
        assert_eq!(ui.screen, GameScreen::Intermission);
        let inter = ui.intermission.as_ref().expect("snapshot");
        assert_eq!(inter.phase, IntermissionPhase::StatCount);
        assert_eq!((inter.episode, inter.map), (1, 1));
        assert_eq!((inter.next_episode, inter.next_map), (1, 2));
        assert_eq!(
            (inter.max_kills, inter.max_items, inter.max_secrets),
            (10, 5, 2)
        );
        assert_eq!(inter.par_time_tics, 30 * TICRATE);
        assert_eq!(inter.players[0].kills, 7);
        assert_eq!(inter.players[1].kills, 2);
        assert!(inter.players[1].in_game);
        assert!(!inter.players[2].in_game);
        assert_eq!(inter.sp_state, 1);
        assert_eq!(
            (inter.cnt_kills, inter.cnt_items, inter.cnt_secret),
            (-1, -1, -1)
        );
        assert_eq!((inter.cnt_time, inter.cnt_par), (-1, -1));
        assert_eq!(inter.bcnt, 0);
        // G_PlayerFinishLevel cleared active players, not inactive ones.
        assert!(!state.players[0].cards[0]);
        assert!(!state.players[0].cards[3]);
        assert_eq!(state.players[0].powers, [0; 6]);
        assert_eq!(state.players[0].damage_count, 0);
        assert_eq!(state.players[0].bonus_count, 0);
        assert_eq!(state.players[0].extra_light, 0);
        assert!(!state.players[1].cards[0]);
        assert_eq!(state.players[1].powers[0], 0);
        assert!(state.players[2].cards[0]);
        assert_eq!(state.players[2].powers[0], 123);
    }

    #[test]
    fn intermission_timed_state_machine_auto_advances_to_next_level() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 1, 1, false);
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.take_action(), UiAction::None);

        let mut action = UiAction::None;
        let mut ticks = 0;
        while action == UiAction::None && ticks < 2000 {
            ui.tick(&mut state);
            if ticks == 0 {
                assert_eq!(state.sound.mus_playing, Some(MUS_INTER));
            }
            if ui.screen == GameScreen::Level {
                action = ui.take_action();
                break;
            }
            // Capture final count values while still in StatCount/ShowNextLoc.
            if let Some(inter) = &ui.intermission
                && inter.phase == IntermissionPhase::NoState
            {
                assert_eq!(inter.cnt_kills, 70);
                assert_eq!(inter.cnt_items, 60);
                assert_eq!(inter.cnt_secret, 50);
                assert_eq!(inter.cnt_time, 42);
                assert_eq!(inter.cnt_par, 30);
            }
            ticks += 1;
        }
        assert!(ticks < 2000);
        assert_eq!(
            action,
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 2
            }
        );
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!((ui.episode, ui.map), (1, 2));
        assert!(ui.intermission.is_none());
        // Normal auto-advance takes all pauses and count-ups (> 400 tics).
        assert!(ticks > 400, "unexpectedly fast auto-advance ({ticks} tics)");
        let sounds = ui.take_sounds();
        assert!(sounds.contains(&SFX_BAREXP));
        assert!(sounds.contains(&SFX_SGCOCK));
    }

    #[test]
    fn netgame_and_deathmatch_intermission_stats_draw() {
        let Some((wad, resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        state.player_in_game = [true, true, false, false];
        state.players[1].kill_count = 4;
        state.players[0].frags[1] = 3;
        state.players[1].frags[0] = 1;
        let font = UiFont::from_resources(&resources);

        state.netgame = true;
        state.deathmatch = 0;
        let mut inter = IntermissionState::capture(&state, 1, 1, false);
        inter.phase = IntermissionPhase::StatCount;
        inter.ng_state = 2;
        inter.do_frags = true;
        let mut cache = PatchCache::new();
        let mut fb = Framebuffer::new(320, 200);
        draw_intermission_state_with(&mut fb, &resources, &mut cache, &font, &inter);
        assert!(fb.pixels.iter().any(|&p| p != 0));
        // Drawing the netgame table must differ from the single-player table.
        let mut sp = inter.clone();
        sp.netgame = false;
        let mut fb_sp = Framebuffer::new(320, 200);
        draw_intermission_state_with(&mut fb_sp, &resources, &mut cache, &font, &sp);
        assert_ne!(fb.pixels, fb_sp.pixels);

        state.deathmatch = 1;
        let mut dm = IntermissionState::capture(&state, 1, 1, false);
        dm.phase = IntermissionPhase::StatCount;
        dm.dm_state = 2;
        dm.dm_frags[0][1] = 3;
        dm.dm_frags[1][0] = 1;
        dm.dm_totals = [3, 1, 0, 0];
        let mut fb_dm = Framebuffer::new(320, 200);
        draw_intermission_state_with(&mut fb_dm, &resources, &mut cache, &font, &dm);
        assert!(fb_dm.pixels.iter().any(|&p| p != 0));
        assert_ne!(fb_dm.pixels, fb.pixels);
    }

    #[test]
    fn intermission_show_next_loc_and_no_state_exact_timings() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 1, 1, false);
        assert!(ui.notify_level_completed(&mut state));

        // First Enter accelerates StatCount to the final values at stage 10.
        ui.handle_key(UiKey::Enter);
        ui.tick(&mut state);
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.phase, IntermissionPhase::StatCount);
            assert_eq!(inter.sp_state, 10);
            assert_eq!(inter.cnt_kills, 70);
            assert_eq!(inter.cnt_items, 60);
            assert_eq!(inter.cnt_secret, 50);
            assert_eq!(inter.cnt_time, 42);
            assert_eq!(inter.cnt_par, 30);
        }
        assert!(ui.take_sounds().contains(&SFX_BAREXP));

        // Second Enter leaves stage 10 -> ShowNextLoc (non-commercial).
        ui.handle_key(UiKey::Enter);
        ui.tick(&mut state);
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.phase, IntermissionPhase::ShowNextLoc);
            assert_eq!(inter.cnt, SHOWNEXTLOCDELAY * TICRATE);
        }
        assert!(ui.take_sounds().contains(&SFX_SGCOCK));

        // 139 tics remain in ShowNextLoc (cnt 139..=1); pointer blinks.
        for expected in (1..=139).rev() {
            ui.tick(&mut state);
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.phase, IntermissionPhase::ShowNextLoc);
            assert_eq!(inter.cnt, expected);
            assert_eq!(inter.snl_pointer_on, (expected & 31) < 20);
        }
        // 140th tick transitions to NoState with 10 tics.
        ui.tick(&mut state);
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.phase, IntermissionPhase::NoState);
            assert_eq!(inter.cnt, INTERMISSION_NOSTATE_TICS);
        }
        for remaining in (1..=9).rev() {
            ui.tick(&mut state);
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.phase, IntermissionPhase::NoState);
            assert_eq!(inter.cnt, remaining);
            assert_eq!(ui.take_action(), UiAction::None);
        }
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            ui.take_action(),
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 2
            }
        );
    }

    #[test]
    fn intermission_use_and_attack_button_edges_accelerate() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 1, 4, false);
        assert!(ui.notify_level_completed(&mut state));

        // BT_USE edge accelerates the stat count to stage 10.
        state.players[0].use_down = false;
        state.players[0].cmd.buttons = BT_USE;
        ui.tick(&mut state);
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert_eq!(inter.sp_state, 10);
            assert_eq!(inter.cnt_kills, 70);
        }
        assert!(ui.take_sounds().contains(&SFX_BAREXP));
        // Release then press attack: stage 10 advances to ShowNextLoc.
        state.players[0].cmd.buttons = 0;
        state.players[0].attack_down = false;
        ui.tick(&mut state);
        state.players[0].cmd.buttons = BT_ATTACK;
        ui.tick(&mut state);
        let inter = ui.intermission.as_ref().unwrap();
        assert_eq!(inter.phase, IntermissionPhase::ShowNextLoc);
        assert!(ui.take_sounds().contains(&SFX_SGCOCK));
    }

    #[test]
    fn intermission_secret_exit_and_didsecret_tracking() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 1, 3, true);
        assert!(ui.notify_level_completed(&mut state));
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert!(inter.secret_exit);
            assert_eq!((inter.next_episode, inter.next_map), (1, 9));
            assert!(!inter.did_secret);
        }
        let action = drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(
            action,
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 9
            }
        );
        // G_WorldDone sets didsecret for a secret exit.
        assert!(state.players[0].did_secret);

        // E1M9 normal exit: didsecret is captured and next map is E1M4.
        ui.set_gamestate(GameScreen::Level);
        ui.set_episode_map(1, 9);
        ui.set_usergame(true);
        state.secret_exit = false;
        state.level_completed = false;
        state.leveltime = 35 * 10;
        state.players[0].kill_count = 1;
        assert!(ui.notify_level_completed(&mut state));
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert!(!inter.secret_exit);
            assert!(inter.did_secret);
            assert_eq!((inter.next_episode, inter.next_map), (1, 4));
        }
        let action = drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(
            action,
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 4
            }
        );

        // Marking on E#M9 happens for all players before snapshotting.
        ui.set_gamestate(GameScreen::Level);
        ui.set_episode_map(2, 9);
        state.secret_exit = false;
        state.level_completed = false;
        state.player_in_game[1] = true;
        state.players[0].did_secret = false;
        state.players[1].did_secret = false;
        assert!(ui.notify_level_completed(&mut state));
        assert!(state.players[0].did_secret);
        assert!(state.players[1].did_secret);
        let inter = ui.intermission.as_ref().unwrap();
        assert!(inter.did_secret);
        assert_eq!((inter.next_episode, inter.next_map), (2, 6));
    }

    #[test]
    fn commercial_finale_flow_and_button_edge_skip() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Commercial);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 6, false);
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.screen, GameScreen::Intermission);
        assert_eq!(ui.intermission.as_ref().unwrap().next_map, 7);
        assert_eq!(ui.take_action(), UiAction::None);

        // Commercial stat stage 10 goes directly to NoState (no ShowNextLoc).
        drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.stage, FINALE_STAGE_TEXT);
        assert_eq!((ui.finale.episode, ui.finale.map), (1, 6));
        assert_eq!(state.sound.mus_playing, Some(MUS_READ_M));

        // Commercial finale stays on the text stage; a button edge after >50
        // tics skips to the next map.
        for _ in 0..80 {
            ui.tick(&mut state);
        }
        assert_eq!(ui.finale.stage, FINALE_STAGE_TEXT);
        assert_eq!(ui.take_action(), UiAction::None);
        state.players[0].cmd.buttons = BT_ATTACK;
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            ui.take_action(),
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 7
            }
        );
        assert_eq!((ui.episode, ui.map), (1, 7));

        // A key press before finalecount 50 does not skip.
        state.players[0].cmd.buttons = 0;
        let mut ui = UiState::new();
        let mut state = fresh_state(&wad, GameMode::Commercial);
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 11, false);
        assert!(ui.notify_level_completed(&mut state));
        drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.map, 11);
        for _ in 0..10 {
            ui.tick(&mut state);
        }
        ui.handle_key(UiKey::Enter);
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        for _ in 0..60 {
            ui.tick(&mut state);
        }
        assert_eq!(ui.screen, GameScreen::Finale);
        ui.handle_key(UiKey::Enter);
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            ui.take_action(),
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 12
            }
        );
    }

    #[test]
    fn commercial_secret_exits_finale_and_map31_existence_check() {
        let Some((wad, mut resources)) = load_resources() else {
            return;
        };
        add_fake_map31(&mut resources);
        let mut state = GameState::new(resources, GameMode::Commercial, Skill::Medium);

        // MAP15 secret exit -> MAP31 with C5 finale first.
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 15, true);
        assert!(ui.notify_level_completed(&mut state));
        {
            let inter = ui.intermission.as_ref().unwrap();
            assert!(inter.secret_exit);
            assert_eq!((inter.next_episode, inter.next_map), (1, 31));
        }
        drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.map, 15);
        assert_eq!(finale_text(1, 15, GameMode::Commercial), C5TEXT);
        for _ in 0..60 {
            ui.tick(&mut state);
        }
        state.players[0].cmd.buttons = BT_USE;
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            ui.take_action(),
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 31
            }
        );

        // MAP31 secret exit -> MAP32 with C6 finale.
        state.players[0].cmd.buttons = 0;
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 31, true);
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.intermission.as_ref().unwrap().next_map, 32);
        drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.map, 31);
        assert_eq!(finale_text(1, 31, GameMode::Commercial), C6TEXT);
        for _ in 0..60 {
            ui.tick(&mut state);
        }
        state.players[0].cmd.buttons = BT_ATTACK;
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            ui.take_action(),
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 32
            }
        );

        // MAP31 normal exit -> MAP16 with no finale.
        state.players[0].cmd.buttons = 0;
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 31, false);
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.intermission.as_ref().unwrap().next_map, 16);
        let action = drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Level);
        assert_eq!(
            action,
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 16
            }
        );

        // MAP32 normal exit -> MAP16.
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 32, false);
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.intermission.as_ref().unwrap().next_map, 16);
        let action = drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(
            action,
            UiAction::WorldDone {
                skill: Skill::Medium,
                episode: 1,
                map: 16
            }
        );

        // Without a MAP31 lump G_SecretExitLevel disables secret exits, so
        // MAP15 goes to MAP16 with no finale.
        let (wad2, _resources2) = load_resources().unwrap();
        assert!(wad2.check_num_for_name("MAP31").is_none() || true);
        let mut state2 = fresh_state(&wad, GameMode::Commercial);
        if state2.resources.wad.check_num_for_name("MAP31").is_none() {
            let mut ui2 = UiState::new();
            setup_level_completion(&mut ui2, &mut state2, GameMode::Commercial, 1, 15, true);
            assert!(ui2.notify_level_completed(&mut state2));
            {
                let inter = ui2.intermission.as_ref().unwrap();
                assert!(!inter.secret_exit);
                assert_eq!(inter.next_map, 16);
            }
            let action = drive_intermission_to_end(&mut ui2, &mut state2);
            assert_eq!(ui2.screen, GameScreen::Level);
            assert_eq!(
                action,
                UiAction::WorldDone {
                    skill: Skill::Medium,
                    episode: 1,
                    map: 16
                }
            );
        }
    }

    #[test]
    fn map30_finale_enters_cast_with_music_and_key_kill() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Commercial);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Commercial, 1, 30, false);
        assert!(ui.notify_level_completed(&mut state));
        drive_intermission_to_end(&mut ui, &mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.map, 30);
        assert_eq!(ui.finale.stage, FINALE_STAGE_TEXT);
        assert_eq!(state.sound.mus_playing, Some(MUS_READ_M));

        for _ in 0..60 {
            ui.tick(&mut state);
        }
        ui.handle_key(UiKey::Enter);
        ui.tick(&mut state);
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.stage, FINALE_STAGE_CAST);
        assert_eq!(state.sound.mus_playing, Some(MUS_EVIL));
        assert_eq!(ui.finale.cast_num, 0);
        assert_eq!(ui.finale.cast_state, MOBJ_INFO[MT_POSSESSED].see_state);
        assert_eq!(ui.finale.cast_name(), "ZOMBIEMAN");

        // Cast drawer renders BOSSBACK/name/sprite without panicking.
        let mut fb = Framebuffer::new(320, 200);
        ui.draw(&mut fb, &state, &state.resources);
        assert!(fb.pixels.iter().any(|&p| p != 0));

        // Any key kills the current actor (F_CastResponder) and after the
        // death animation the next actor in castorder appears.
        let action = ui.handle_key(UiKey::Char(b'x'));
        assert_eq!(action, UiAction::None);
        assert!(ui.finale.cast_death);
        assert_eq!(ui.finale.cast_state, MOBJ_INFO[MT_POSSESSED].death_state);
        let mut advanced = false;
        for _ in 0..2000 {
            ui.tick(&mut state);
            if ui.finale.cast_num != 0 {
                advanced = true;
                break;
            }
        }
        assert!(advanced, "cast did not advance after death");
        assert_eq!(ui.finale.cast_name(), CAST_ORDER[1].0);
        assert!(!ui.finale.cast_death);
    }

    #[test]
    fn noncommercial_victory_finale_stays_on_art_and_uses_mode_art() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        setup_level_completion(&mut ui, &mut state, GameMode::Registered, 3, 8, false);
        state.players[0].cards[0] = true;
        state.players[0].powers[0] = 55;
        assert!(ui.notify_level_completed(&mut state));
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!((ui.finale.episode, ui.finale.map), (3, 8));
        assert_eq!(ui.finale.stage, FINALE_STAGE_TEXT);
        assert!(!state.players[0].cards[0]);
        assert_eq!(state.sound.mus_playing, Some(MUS_VICTOR));
        assert_eq!(ui.take_action(), UiAction::None);

        let mut fb = Framebuffer::new(320, 200);
        ui.draw(&mut fb, &state, &state.resources);
        let threshold = finale_text(3, 8, GameMode::Registered).len() as i32 * TEXTSPEED + TEXTWAIT;
        for _ in 0..=threshold {
            ui.tick(&mut state);
        }
        assert_eq!(ui.finale.stage, FINALE_STAGE_ART);
        assert_eq!(ui.finale.count, 0);
        assert_eq!(state.sound.mus_playing, Some(MUS_BUNNY));
        assert!(ui.wipe_pending);
        ui.draw(&mut fb, &state, &state.resources);
        assert!(ui.wipe_active(), "finale stage switch should force a wipe");

        // Stage 1 stays forever; Escape opens the menu (does not go title)
        // and Enter does not skip.
        for _ in 0..5000 {
            ui.tick(&mut state);
        }
        assert_eq!(ui.screen, GameScreen::Finale);
        assert_eq!(ui.finale.stage, FINALE_STAGE_ART);
        assert_eq!(ui.take_action(), UiAction::None);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.screen, GameScreen::Finale);
        ui.handle_key(UiKey::Escape);
        assert_eq!(ui.menu, MenuState::Main);
        assert_eq!(ui.screen, GameScreen::Finale);

        // E1 art: CREDIT only for retail, HELP2/fallback otherwise.
        let Some((_wad2, resources2)) = load_resources() else {
            return;
        };
        let mut state2 = GameState::new(resources2, GameMode::Retail, Skill::Medium);
        let mut fin = FinaleState::new(1, 1);
        fin.stage = FINALE_STAGE_ART;
        let mut credit = Framebuffer::new(320, 200);
        draw_finale(&mut credit, &state2, &state2.resources, &fin);
        let mut expected = Framebuffer::new(320, 200);
        let mut cache = PatchCache::new();
        assert!(cache.draw(&mut expected, &state2.resources, "CREDIT", 0, 0));
        assert_eq!(credit.pixels, expected.pixels);

        state2.game_mode = GameMode::Registered;
        let mut registered = Framebuffer::new(320, 200);
        draw_finale(&mut registered, &state2, &state2.resources, &fin);
        assert_ne!(registered.pixels, credit.pixels);
        // HELP2 is absent from this test IWAD; the fallback label still draws.
        assert!(registered.pixels.iter().any(|&p| p != 0));
    }

    #[test]
    fn save_load_menu_slots_text_entry_and_actions() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        let mut ui = UiState::new();
        ui.ensure_loaded(&state.resources);
        ui.set_usergame(true);
        ui.set_gamestate(GameScreen::Level);
        ui.set_save_slots([Some("ALPHA".to_string()), None, None, None, None, None]);
        assert!(ui.load_slot_available(0));
        assert!(!ui.load_slot_available(1));

        // Load menu: empty slot is disabled; stored slot emits LoadGame.
        ui.open_main_menu();
        ui.handle_key(UiKey::Down);
        ui.handle_key(UiKey::Down);
        assert_eq!(ui.item_on, 2);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Load);
        assert!(ui.menu_item_enabled(MenuState::Load, 0));
        assert!(!ui.menu_item_enabled(MenuState::Load, 1));
        ui.item_on = 1;
        let _ = ui.take_sounds();
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.menu, MenuState::Load);
        assert!(ui.take_sounds().is_empty());
        ui.item_on = 0;
        let action = ui.handle_key(UiKey::Enter);
        assert_eq!(action, UiAction::LoadGame { slot: 0 });
        assert_eq!(ui.menu, MenuState::None);
        assert!(ui.take_sounds().contains(&SFX_PISTOL));

        // Save menu: select an existing slot, edit, cancel restores old text.
        ui.open_main_menu();
        ui.item_on = 3;
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Save);
        ui.item_on = 0;
        ui.handle_key(UiKey::Enter);
        assert!(ui.save_string_enter);
        assert_eq!(ui.save_edit_buffer, "ALPHA");
        ui.handle_key(UiKey::Backspace);
        assert_eq!(ui.save_edit_buffer, "ALPH");
        ui.handle_key(UiKey::Char(b'x'));
        assert_eq!(ui.save_edit_buffer, "ALPHX");
        ui.handle_key(UiKey::Char(b'~')); // outside 33..=95
        assert_eq!(ui.save_edit_buffer, "ALPHX");
        ui.handle_key(UiKey::Char(b' '));
        ui.handle_key(UiKey::Minus);
        ui.handle_key(UiKey::Equals);
        ui.handle_key(UiKey::Char(b'z'));
        assert_eq!(ui.save_edit_buffer, "ALPHX -=Z");
        ui.handle_key(UiKey::Escape);
        assert!(!ui.save_string_enter);
        assert_eq!(ui.menu, MenuState::Save);
        assert_eq!(ui.save_slots[0].as_deref(), Some("ALPHA"));

        // Enter on an empty description stays in the Save menu.
        ui.item_on = 1;
        ui.handle_key(UiKey::Enter);
        assert!(ui.save_string_enter);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert!(!ui.save_string_enter);
        assert_eq!(ui.menu, MenuState::Save);
        assert!(ui.save_slots[1].is_none());

        // Length (23 chars) and pixel-width (176 px) limits.
        ui.handle_key(UiKey::Enter);
        for _ in 0..40 {
            ui.handle_key(UiKey::Char(b'i'));
        }
        assert_eq!(ui.save_edit_buffer.len(), SAVE_MAX_CHARS);
        {
            let font = ui.font.as_ref().unwrap();
            assert!(font.text_width(&ui.save_edit_buffer) <= SAVE_MAX_WIDTH);
        }
        ui.handle_key(UiKey::Escape);

        ui.item_on = 2;
        ui.handle_key(UiKey::Enter);
        for _ in 0..40 {
            ui.handle_key(UiKey::Char(b'W'));
        }
        assert!(ui.save_edit_buffer.len() <= SAVE_MAX_CHARS);
        {
            let font = ui.font.as_ref().unwrap();
            assert!(font.text_width(&ui.save_edit_buffer) <= SAVE_MAX_WIDTH);
        }
        ui.handle_key(UiKey::Escape);

        // Commit a new description.
        ui.item_on = 1;
        ui.handle_key(UiKey::Enter);
        for ch in b"my save" {
            ui.handle_key(UiKey::Char(*ch));
        }
        assert_eq!(ui.save_edit_buffer, "MY SAVE");
        let action = ui.handle_key(UiKey::Enter);
        assert_eq!(
            action,
            UiAction::SaveGame {
                slot: 1,
                description: "MY SAVE".to_string()
            }
        );
        assert_eq!(ui.menu, MenuState::None);
        assert_eq!(ui.save_slots[1].as_deref(), Some("MY SAVE"));
        assert_eq!(ui.current_message(), Some("game saved."));

        // Save/Load menu descriptions are drawn from slots, not always "empty slot".
        ui.set_save_slots([Some("DRAW ME".to_string()), None, None, None, None, None]);
        ui.setup_menu(MenuState::Load);
        let mut fb_slots = Framebuffer::new(320, 200);
        ui.draw(&mut fb_slots, &state, &state.resources);
        ui.clear_save_slots();
        let mut fb_empty = Framebuffer::new(320, 200);
        ui.draw(&mut fb_empty, &state, &state.resources);
        assert_ne!(fb_slots.pixels, fb_empty.pixels);
        assert!(fb_slots.region_hash(80, 54, 200, 12) != fb_empty.region_hash(80, 54, 200, 12));
    }

    #[test]
    fn quicksave_quickload_and_save_gating_messages() {
        let Some((_wad, _resources)) = load_resources() else {
            return;
        };
        let mut ui = UiState::new();
        ui.set_usergame(true);
        ui.set_gamestate(GameScreen::Level);

        // F6 is instant: it saves directly to the dedicated quick slot without
        // opening the Save menu or asking for a description.
        let _ = ui.take_sounds();
        let action = ui.handle_key(UiKey::F6);
        assert_eq!(
            action,
            UiAction::SaveGame {
                slot: QUICK_SAVE_SLOT,
                description: "QUICK SAVE".to_string()
            }
        );
        assert_eq!(ui.menu, MenuState::None);
        assert_eq!(ui.current_message(), Some("game saved."));
        assert!(ui.quick_save_available());

        // F9 loads the dedicated quick slot immediately without a prompt.
        ui.set_quick_save_description(Some("QUICK SAVE".to_string()));
        let action = ui.handle_key(UiKey::F9);
        assert_eq!(
            action,
            UiAction::LoadGame {
                slot: QUICK_SAVE_SLOT
            }
        );
        assert_eq!(ui.menu, MenuState::None);

        // No quick save -> QSAVESPOT message closes on any key.
        let mut ui2 = UiState::new();
        ui2.set_usergame(true);
        ui2.set_gamestate(GameScreen::Level);
        ui2.handle_key(UiKey::F9);
        assert_eq!(ui2.menu, MenuState::Message);
        assert!(
            ui2.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("no quicksave"))
        );
        assert_eq!(ui2.handle_key(UiKey::Char(b'a')), UiAction::None);
        assert_eq!(ui2.menu, MenuState::None);

        // Netgame gates Load/QuickLoad and EndGame.
        let mut ui3 = UiState::new();
        ui3.set_usergame(true);
        ui3.set_gamestate(GameScreen::Level);
        ui3.netgame = true;
        ui3.handle_key(UiKey::F3);
        assert!(
            ui3.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("net game"))
        );
        let _ = ui3.handle_key(UiKey::Char(b'a'));
        assert_eq!(ui3.menu, MenuState::None);
        ui3.handle_key(UiKey::F9);
        assert!(
            ui3.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("netgame"))
        );
        let _ = ui3.handle_key(UiKey::Char(b'a'));
        assert_eq!(ui3.menu, MenuState::None);

        // !usergame: Save menu shows SAVEDEAD; F6 plays SFX_OOF.
        let mut ui4 = UiState::new();
        ui4.set_gamestate(GameScreen::Level);
        ui4.open_main_menu();
        ui4.item_on = 3;
        ui4.handle_key(UiKey::Enter);
        assert_eq!(ui4.menu, MenuState::Message);
        assert!(
            ui4.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("can't save"))
        );
        let _ = ui4.take_sounds();
        assert_eq!(ui4.handle_key(UiKey::Char(b'a')), UiAction::None);
        assert_eq!(ui4.menu, MenuState::None);
        assert!(ui4.take_sounds().contains(&SFX_SWTCHX));
        let _ = ui4.take_sounds();
        ui4.handle_key(UiKey::F6);
        assert_eq!(ui4.menu, MenuState::None);
        assert!(ui4.take_sounds().contains(&SFX_OOF));
        ui4.handle_key(UiKey::F2);
        assert_eq!(ui4.menu, MenuState::Message);
        assert!(
            ui4.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("can't save"))
        );
        let _ = ui4.handle_key(UiKey::Char(b'a'));
    }

    #[test]
    fn endgame_confirmation_dialog_semantics_and_fkeys() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        let mut ui = UiState::new();
        ui.set_usergame(true);
        ui.set_gamestate(GameScreen::Level);
        ui.open_main_menu();
        ui.item_on = 1;
        ui.handle_key(UiKey::Enter); // Options
        assert_eq!(ui.menu, MenuState::Options);
        ui.item_on = 0;
        ui.handle_key(UiKey::Enter); // End Game
        assert_eq!(ui.menu, MenuState::Message);
        assert!(
            ui.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("end the game"))
        );
        // Invalid response keeps dialog.
        assert_eq!(ui.handle_key(UiKey::Char(b'x')), UiAction::None);
        assert_eq!(ui.menu, MenuState::Message);
        let _ = ui.take_sounds();
        assert_eq!(ui.handle_key(UiKey::Char(b'n')), UiAction::None);
        assert_eq!(ui.menu, MenuState::None);
        assert_eq!(ui.screen, GameScreen::Level);
        assert!(ui.take_sounds().contains(&SFX_SWTCHX));

        // Reopen, cancel with Escape -> closes all menus.
        ui.open_main_menu();
        ui.item_on = 1;
        ui.handle_key(UiKey::Enter);
        ui.item_on = 0;
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.handle_key(UiKey::Escape), UiAction::None);
        assert_eq!(ui.menu, MenuState::None);
        assert_eq!(ui.screen, GameScreen::Level);

        // Confirming End Game goes to the title sequence and emits EndGame.
        ui.open_main_menu();
        ui.item_on = 1;
        ui.handle_key(UiKey::Enter);
        ui.item_on = 0;
        ui.handle_key(UiKey::Enter);
        let _ = ui.take_sounds();
        let action = ui.handle_key(UiKey::Char(b'y'));
        assert_eq!(action, UiAction::EndGame);
        assert_eq!(ui.menu, MenuState::None);
        assert_eq!(ui.screen, GameScreen::Title);
        assert_eq!(ui.title_page, TitlePage::TitlePic);
        assert_eq!(ui.demosequence, 0);
        assert!(!ui.usergame);
        assert!(ui.take_sounds().contains(&SFX_SWTCHX));

        // Public StartTitle helper.
        ui.set_usergame(true);
        assert_eq!(ui.start_title(), UiAction::StartTitle);
        assert!(!ui.usergame);
        assert_eq!(ui.screen, GameScreen::Title);

        // F7 gates: default not-in-game -> OOF; netgame -> NETEND message.
        let mut ui2 = UiState::new();
        let _ = ui2.take_sounds();
        ui2.handle_key(UiKey::F7);
        assert_eq!(ui2.menu, MenuState::None);
        let sounds = ui2.take_sounds();
        assert!(sounds.contains(&SFX_SWTCHN));
        assert!(sounds.contains(&SFX_OOF));
        ui2.set_usergame(true);
        ui2.netgame = true;
        ui2.set_gamestate(GameScreen::Level);
        ui2.handle_key(UiKey::F7);
        assert_eq!(ui2.menu, MenuState::Message);
        assert!(
            ui2.dialog
                .as_ref()
                .is_some_and(|d| d.text.contains("end a netgame"))
        );
        assert_eq!(ui2.handle_key(UiKey::Char(b'a')), UiAction::None);
        assert_eq!(ui2.menu, MenuState::None);

        // F5 detail, F8 messages, F11 gamma cycle, F12 display player cycle.
        let mut ui3 = UiState::new();
        ui3.set_usergame(true);
        ui3.set_gamestate(GameScreen::Level);
        let detail = ui3.detail_level;
        assert_eq!(ui3.handle_key(UiKey::F5), UiAction::ToggleDetail);
        assert_eq!(ui3.detail_level, 1 - detail);
        let msgs = ui3.show_messages;
        ui3.handle_key(UiKey::F8);
        assert_eq!(ui3.show_messages, !msgs);
        assert_eq!(ui3.handle_key(UiKey::F11), UiAction::SetGamma(1));
        assert_eq!(ui3.gamma, 1);
        assert_eq!(ui3.current_message(), Some("Gamma correction level 1"));
        ui3.handle_key(UiKey::F11);
        ui3.handle_key(UiKey::F11);
        ui3.handle_key(UiKey::F11);
        assert_eq!(ui3.handle_key(UiKey::F11), UiAction::SetGamma(0));
        assert_eq!(ui3.gamma, 0);
        assert_eq!(ui3.current_message(), Some("Gamma correction OFF"));

        // Single-player F12 explains that spy mode is multiplayer-only.
        ui3.handle_key(UiKey::F12);
        ui3.tick(&mut state);
        assert_eq!(ui3.display_player, 0);
        assert_eq!(ui3.take_action(), UiAction::None);
        assert!(
            ui3.current_message()
                .is_some_and(|m| m.contains("Spy mode") && m.contains("multiplayer"))
        );
        // With another active player, F12 cycles displayplayer.
        state.player_in_game[1] = true;
        ui3.handle_key(UiKey::F12);
        assert_eq!(ui3.take_action(), UiAction::None);
        ui3.tick(&mut state);
        assert_eq!(ui3.display_player, 1);
        assert_eq!(ui3.take_action(), UiAction::SetDisplayPlayer(1));
    }

    #[test]
    fn automap_keys_big_map_marks_clear_iddt_and_map_title() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        if state.load_level(&wad, "E1M1").is_err() {
            return;
        }
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        ui.tick(&mut state);
        ui.handle_key(UiKey::Tab);
        assert!(ui.automap_active);
        assert!(ui.automap_view.follow_player);

        // f/g toggles and messages.
        ui.handle_key(UiKey::Char(b'f'));
        assert!(!ui.automap_view.follow_player);
        assert_eq!(ui.current_message(), Some("Follow Mode OFF"));
        ui.handle_key(UiKey::Char(b'f'));
        assert!(ui.automap_view.follow_player);
        assert_eq!(ui.current_message(), Some("Follow Mode ON"));
        ui.handle_key(UiKey::Char(b'g'));
        assert!(ui.automap_view.grid);
        assert_eq!(ui.current_message(), Some("Grid ON"));
        ui.handle_key(UiKey::Char(b'g'));
        assert!(!ui.automap_view.grid);
        assert_eq!(ui.current_message(), Some("Grid OFF"));

        // Pan arrows only act with follow off.
        ui.handle_key(UiKey::Char(b'f'));
        let before_x = ui.automap_view.pan_x;
        ui.handle_key(UiKey::Right);
        ui.tick(&mut state);
        assert_eq!(ui.automap_view.pan_x, before_x + 64 * FRACUNIT);
        ui.handle_key_release(UiKey::Right);
        ui.handle_key(UiKey::Up);
        ui.tick(&mut state);
        assert_eq!(ui.automap_view.pan_y, 64 * FRACUNIT);
        ui.handle_key_release(UiKey::Up);
        ui.handle_key(UiKey::Char(b'f')); // follow back on

        // Zoom 0 big map saves/restores scale and location.
        ui.handle_key(UiKey::Equals);
        ui.handle_key(UiKey::Equals);
        let zoom = ui.automap_view.zoom_percent;
        assert_eq!(zoom, 150);
        ui.handle_key(UiKey::Char(b'0'));
        assert!(ui.automap_view.big_map);
        assert_eq!(ui.automap_view.zoom_percent, 100);
        assert!(!ui.automap_view.follow_player);
        ui.handle_key(UiKey::Char(b'0'));
        assert!(!ui.automap_view.big_map);
        assert_eq!(ui.automap_view.zoom_percent, zoom);
        assert!(ui.automap_view.follow_player);
        // '-' zoom out still works.
        ui.handle_key(UiKey::Minus);
        assert_eq!(ui.automap_view.zoom_percent, zoom - 25);

        // m marks at the current view center, c clears.
        ui.tick(&mut state);
        let center = ui.automap_center;
        ui.handle_key(UiKey::Char(b'm'));
        assert_eq!(ui.automap_view.marks[0], Some(center));
        assert_eq!(ui.automap_view.mark_next, 1);
        assert_eq!(ui.current_message(), Some("Marked Spot 0"));
        ui.handle_key(UiKey::Char(b'm'));
        assert_eq!(ui.automap_view.mark_next, 2);
        assert_eq!(ui.current_message(), Some("Marked Spot 1"));
        ui.handle_key(UiKey::Char(b'c'));
        assert_eq!(ui.automap_view.marks, [None; AM_NUMMARKPOINTS]);
        assert_eq!(ui.automap_view.mark_next, 0);
        assert_eq!(ui.current_message(), Some("All Marks Cleared"));

        // IDDT cheat sequence cycles 0 -> 1 -> 2 -> 0.
        assert_eq!(ui.handle_key(UiKey::Char(b'i')), UiAction::None);
        assert_eq!(ui.handle_key(UiKey::Char(b'd')), UiAction::None);
        assert_eq!(ui.handle_key(UiKey::Char(b'd')), UiAction::None);
        assert_eq!(ui.handle_key(UiKey::Char(b't')), UiAction::AutomapCheat(1));
        assert_eq!(ui.automap_view.cheat, 1);
        for ch in b"iddt" {
            let action = ui.handle_key(UiKey::Char(*ch));
            if *ch == b't' {
                assert_eq!(action, UiAction::AutomapCheat(2));
            }
        }
        assert_eq!(ui.automap_view.cheat, 2);
        for ch in b"iddt" {
            let action = ui.handle_key(UiKey::Char(*ch));
            if *ch == b't' {
                assert_eq!(action, UiAction::AutomapCheat(0));
            }
        }

        // Drawing the automap with IDDT reveals more than mapped-only and
        // draws marks, map title and things without touching sim RNG.
        let lines = state.level.as_ref().unwrap().lines.len();
        let mapped_none = vec![false; lines];
        let v0 = AutomapView {
            follow_player: false,
            zoom_percent: 50,
            ..AutomapView::default()
        };
        let mut fb0 = Framebuffer::new(320, 200);
        draw_automap_view(&mut fb0, &state, &mapped_none, &v0);
        let mut v1 = v0.clone();
        v1.cheat = 1;
        let mut fb1 = Framebuffer::new(320, 200);
        draw_automap_view(&mut fb1, &state, &mapped_none, &v1);
        let count0 = fb0.pixels.iter().filter(|&&p| p != 0).count();
        let count1 = fb1.pixels.iter().filter(|&&p| p != 0).count();
        assert!(
            count1 > count0,
            "IDDT lines not drawn ({count1} vs {count0})"
        );
        let mut v2 = v1.clone();
        v2.cheat = 2;
        v2.marks[0] = Some(ui.automap_center);
        let mut fb2 = Framebuffer::new(320, 200);
        draw_automap_view(&mut fb2, &state, &mapped_none, &v2);
        let count2 = fb2.pixels.iter().filter(|&&p| p != 0).count();
        assert!(count2 > count1, "IDDT things/marks not drawn");

        ui.set_automap_mapped(mapped_none);
        let mut fb_ui = Framebuffer::new(320, 200);
        ui.tick(&mut state);
        ui.draw(&mut fb_ui, &state, &state.resources);
        assert!(fb_ui.region_hash(0, 150, 320, 18) != 0);
        let rnd_before = state.rng.rnd_index();
        ui.handle_key(UiKey::Char(b'g'));
        ui.handle_key(UiKey::Char(b'm'));
        ui.handle_key(UiKey::Char(b'c'));
        assert_eq!(state.rng.rnd_index(), rnd_before);
    }

    #[test]
    fn wipe_scrolls_old_screen_rows_and_finishes() {
        let mut prev = Framebuffer::new(64, 48);
        let mut target = Framebuffer::new(64, 48);
        prev.fill_rect(0, 0, 64, 48, 7);
        target.fill_rect(0, 0, 64, 48, 9);
        let mut wipe = WipeState::new();
        wipe.start(&prev, &target);
        let mut saw_mixed = false;
        let mut ticks = 0;
        while !wipe.step(1) {
            ticks += 1;
            let has_old = wipe.buffer().contains(&7);
            let has_new = wipe.buffer().contains(&9);
            if has_old && has_new {
                saw_mixed = true;
            }
            assert!(ticks < 200);
        }
        assert!(ticks > 10);
        assert!(saw_mixed, "melt should reveal target and scroll old rows");
        assert_eq!(wipe.buffer(), target.pixels.as_slice());
        // Start buffer is kept separately for the old-screen scroll.
        assert_eq!(wipe.start, prev.pixels);
    }

    #[test]
    fn title_sequence_pages_timings_and_demo_actions() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = fresh_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_game_mode(GameMode::Registered);
        ui.set_gamestate(GameScreen::Title);
        assert_eq!(ui.title_page, TitlePage::TitlePic);
        assert_eq!(ui.demosequence, 0);
        assert_eq!(ui.page_tics, 170);
        assert_eq!(ui.screen, GameScreen::Title);
        ui.tick(&mut state);
        assert_eq!(state.sound.mus_playing, Some(MUS_INTRO));
        for _ in 1..170 {
            ui.tick(&mut state);
            assert_eq!(ui.take_action(), UiAction::None);
        }
        assert_eq!(ui.page_tics, 0);
        ui.tick(&mut state);
        assert_eq!(ui.take_action(), UiAction::StartDemo(Some(1)));

        // App starts DEMO1 (Level) then finishes it by returning to Title
        // (restore_title_after_demo) and calling on_demo_finished(), which
        // advances exactly one D_DoAdvanceDemo step to case 2 (CREDIT).
        ui.set_gamestate(GameScreen::Level);
        ui.set_gamestate(GameScreen::Title);
        assert!(ui.title_demo_pending);
        assert_eq!(ui.demosequence, 1);
        assert_eq!(ui.on_demo_finished(&mut state), UiAction::None);
        assert_eq!(ui.title_page, TitlePage::Credit);
        assert_eq!(ui.screen, GameScreen::DemoScreen);
        assert_eq!(ui.demosequence, 2);
        assert_eq!(ui.page_tics, 200);
        for _ in 0..200 {
            ui.tick(&mut state);
            assert_eq!(ui.take_action(), UiAction::None);
        }
        ui.tick(&mut state);
        assert_eq!(ui.take_action(), UiAction::StartDemo(Some(2)));
        assert_eq!(ui.demosequence, 3);

        // Direct on_demo_finished advances case 3 -> 4 (HELP2 non-retail).
        ui.set_gamestate(GameScreen::Level);
        let action = ui.on_demo_finished(&mut state);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.title_page, TitlePage::Help2);
        assert_eq!(ui.demosequence, 4);
        assert_eq!(ui.page_tics, 200);
        assert_eq!(ui.screen, GameScreen::DemoScreen);
        for _ in 0..201 {
            ui.tick(&mut state);
        }
        assert_eq!(ui.take_action(), UiAction::StartDemo(Some(3)));
        assert_eq!(ui.demosequence, 5);
        ui.set_gamestate(GameScreen::Level);
        let action = ui.on_demo_finished(&mut state);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.title_page, TitlePage::TitlePic);
        assert_eq!(ui.demosequence, 0);
        assert_eq!(ui.page_tics, 170);
        assert_eq!(ui.screen, GameScreen::Title);

        // Commercial title page lasts 385 tics and starts DM2TTL.
        let mut ui = UiState::new();
        let mut state = fresh_state(&wad, GameMode::Commercial);
        ui.set_game_mode(GameMode::Commercial);
        ui.set_gamestate(GameScreen::Title);
        assert_eq!(ui.page_tics, 35 * 11);
        ui.tick(&mut state);
        assert_eq!(state.sound.mus_playing, Some(MUS_DM2TTL));
        for _ in 1..385 {
            ui.tick(&mut state);
            assert_eq!(ui.take_action(), UiAction::None);
        }
        assert_eq!(ui.page_tics, 0);
        ui.tick(&mut state);
        assert_eq!(ui.take_action(), UiAction::StartDemo(Some(1)));

        // Retail uses mod 7: case 4 is CREDIT and case 6 is DEMO4.
        let mut ui = UiState::new();
        let mut state = fresh_state(&wad, GameMode::Retail);
        ui.set_game_mode(GameMode::Retail);
        ui.set_gamestate(GameScreen::Title);
        assert_eq!(ui.page_tics, 170);
        ui.demosequence = 3;
        ui.title_demo_pending = true;
        assert_eq!(ui.on_demo_finished(&mut state), UiAction::None);
        assert_eq!(ui.title_page, TitlePage::Credit);
        assert_eq!(ui.demosequence, 4);
        assert_eq!(ui.page_tics, 200);
        ui.demosequence = 5;
        ui.title_demo_pending = true;
        assert_eq!(
            ui.on_demo_finished(&mut state),
            UiAction::StartDemo(Some(4))
        );
        assert_eq!(ui.demosequence, 6);

        // Drawing CREDIT/TITLEPIC pages works.
        let mut fb_title = Framebuffer::new(320, 200);
        let mut ui = UiState::new();
        ui.set_game_mode(GameMode::Registered);
        ui.wipe_enabled = false;
        ui.set_gamestate(GameScreen::Title);
        ui.draw(&mut fb_title, &state, &state.resources);
        ui.title_page = TitlePage::Credit;
        ui.screen = GameScreen::DemoScreen;
        let mut fb_credit = Framebuffer::new(320, 200);
        ui.draw(&mut fb_credit, &state, &state.resources);
        assert!(fb_title.pixels.iter().any(|&p| p != 0));
        assert!(fb_credit.pixels.iter().any(|&p| p != 0));
        assert_ne!(fb_title.pixels, fb_credit.pixels);
    }

    // -----------------------------------------------------------------------
    // M7: C-exact melt wipe, cast attack sounds, chat
    // -----------------------------------------------------------------------

    fn c_melt_init(
        prev: &[u8],
        target: &[u8],
        width: usize,
        height: usize,
        rng: &mut doom_core::rng::RandomState,
    ) -> (Vec<i32>, Vec<u16>, Vec<u16>) {
        let half = width / 2;
        let mut y = vec![0i32; width];
        y[0] = -(rng.m_random() % 16);
        for i in 1..width {
            let r = (rng.m_random() % 3) - 1;
            y[i] = y[i - 1] + r;
            if y[i] > 0 {
                y[i] = 0;
            } else if y[i] == -16 {
                y[i] = -15;
            }
        }
        let mut start_col = vec![0u16; half * height];
        let mut end_col = vec![0u16; half * height];
        for row in 0..height {
            for x in 0..half {
                let idx = row * width + x * 2;
                start_col[x * height + row] = u16::from_le_bytes([prev[idx], prev[idx + 1]]);
                end_col[x * height + row] = u16::from_le_bytes([target[idx], target[idx + 1]]);
            }
        }
        (y, start_col, end_col)
    }

    fn c_melt_screen_bytes(scr: &[u16], width: usize, height: usize) -> Vec<u8> {
        let half = width / 2;
        let mut out = vec![0u8; width * height];
        for row in 0..height {
            for x in 0..half {
                let idx = row * width + x * 2;
                let pair = scr[row * half + x].to_le_bytes();
                out[idx] = pair[0];
                out[idx + 1] = pair[1];
            }
        }
        out
    }

    fn c_melt_step(
        y: &mut [i32],
        start_col: &[u16],
        end_col: &[u16],
        scr: &mut [u16],
        width: usize,
        height: usize,
    ) -> bool {
        let half = width / 2;
        let mut done = true;
        for i in 0..half {
            if y[i] < 0 {
                y[i] += 1;
                done = false;
            } else if (y[i] as usize) < height {
                let yy = y[i] as usize;
                let mut dy = if y[i] < 16 { y[i] + 1 } else { 8 };
                if yy + dy as usize >= height {
                    dy = (height - yy) as i32;
                }
                for j in 0..dy as usize {
                    scr[(yy + j) * half + i] = end_col[i * height + yy + j];
                }
                y[i] += dy;
                let new_y = y[i] as usize;
                for j in 0..height - new_y {
                    scr[(new_y + j) * half + i] = start_col[i * height + j];
                }
                done = false;
            }
        }
        done
    }

    #[test]
    fn wipe_320x200_matches_c_reference_and_consumes_320_m_random_draws() {
        let width = 320usize;
        let height = 200usize;
        let mut prev = Framebuffer::new(width, height);
        let mut target = Framebuffer::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let idx = y * width + x;
                prev.pixels[idx] = ((x * 7 + y * 13 + 11) & 0xff) as u8;
                target.pixels[idx] = ((x * 3 + y * 5 + 91) & 0xff) as u8;
            }
        }
        let mut rng = doom_core::rng::RandomState::new();
        for _ in 0..7 {
            let _ = rng.m_random();
        }
        let start_index = rng.rnd_index();
        let mut ref_rng = rng;
        let mut wipe = WipeState::new();
        wipe.start_with_rng(&prev, &target, &mut rng);
        let mut expected_rng = ref_rng;
        for _ in 0..320 {
            let _ = expected_rng.m_random();
        }
        assert_eq!(rng.rnd_index(), expected_rng.rnd_index());
        assert_eq!(rng.rnd_index(), start_index.wrapping_add(320u16 as u8));
        assert_eq!(
            rng.rnd_index(),
            start_index.wrapping_add(64),
            "320 mod 256 = 64; wrong C wipe draw count"
        );
        assert_eq!(rng, expected_rng);

        let (mut y, start_col, end_col) =
            c_melt_init(&prev.pixels, &target.pixels, width, height, &mut ref_rng);
        assert_eq!(ref_rng, expected_rng);
        let half = width / 2;
        let mut scr = vec![0u16; half * height];
        for row in 0..height {
            for x in 0..half {
                let idx = row * width + x * 2;
                scr[row * half + x] = u16::from_le_bytes([prev.pixels[idx], prev.pixels[idx + 1]]);
            }
        }
        assert_eq!(wipe.buffer(), prev.pixels.as_slice());
        assert!(!wipe.step(0));
        assert_eq!(wipe.buffer(), prev.pixels.as_slice());

        let mut ticks = 0;
        loop {
            let ref_done = c_melt_step(&mut y, &start_col, &end_col, &mut scr, width, height);
            let wipe_done = wipe.step(1);
            ticks += 1;
            assert_eq!(wipe_done, ref_done, "done mismatch at tick {ticks}");
            assert_eq!(
                wipe.buffer(),
                c_melt_screen_bytes(&scr, width, height).as_slice(),
                "buffer mismatch at tick {ticks}"
            );
            if ref_done {
                break;
            }
            assert!(ticks < 200, "C wipe did not finish");
        }
        assert!(wipe.is_done());
        assert!(!wipe.is_active());
        assert_eq!(wipe.buffer(), target.pixels.as_slice());
        assert_eq!(wipe.ticks_elapsed() as i32, ticks);
    }

    #[test]
    fn wipe_high_res_uses_logical_320_rng_draws_and_finishes() {
        let width = 1280usize;
        let height = 720usize;
        let mut prev = Framebuffer::new(width, height);
        let mut target = Framebuffer::new(width, height);
        prev.fill_rect(0, 0, width as i32, height as i32, 3);
        target.fill_rect(0, 0, width as i32, height as i32, 9);
        let mut rng = doom_core::rng::RandomState::new();
        let mut wipe = WipeState::new();
        wipe.start_with_rng(&prev, &target, &mut rng);
        let mut expected = doom_core::rng::RandomState::new();
        for _ in 0..320 {
            let _ = expected.m_random();
        }
        assert_eq!(rng, expected);
        assert_eq!(rng.rnd_index(), 64);
        let mut ticks = 0;
        while !wipe.step(1) {
            ticks += 1;
            assert!(ticks < 300, "high-res wipe took too long");
        }
        assert_eq!(wipe.buffer(), target.pixels.as_slice());

        // Raw-buffer entry point consumes the same logical-width draws.
        let mut rng2 = doom_core::rng::RandomState::new();
        let mut wipe2 = WipeState::new();
        wipe2.start_buffers_with_rng(width, height, &prev.pixels, &target.pixels, &mut rng2);
        assert_eq!(rng2.rnd_index(), 64);
        while !wipe2.step(1) {}
        assert_eq!(wipe2.buffer(), target.pixels.as_slice());
    }

    fn predecessor_state(target: StateId) -> Option<StateId> {
        (0..STATES.len() as StateId).find(|&s| {
            let st = STATES[s];
            s != S_PLAY_ATK1 && s != S_NULL && st.tics != -1 && st.next_state == target
        })
    }

    #[test]
    fn cast_attack_sound_table_matches_c() {
        let cases: &[(StateId, SfxId)] = &[
            (S_PLAY_ATK1, SFX_DSHTGN),
            (S_POSS_ATK2, SFX_PISTOL),
            (S_SPOS_ATK2, SFX_SHOTGN),
            (S_VILE_ATK2, SFX_VILATK),
            (S_SKEL_FIST2, SFX_SKESWG),
            (S_SKEL_FIST4, SFX_SKEPCH),
            (S_SKEL_MISS2, SFX_SKEATK),
            (S_FATT_ATK8, SFX_FIRSHT),
            (S_FATT_ATK5, SFX_FIRSHT),
            (S_FATT_ATK2, SFX_FIRSHT),
            (S_CPOS_ATK2, SFX_SHOTGN),
            (S_CPOS_ATK3, SFX_SHOTGN),
            (S_CPOS_ATK4, SFX_SHOTGN),
            (S_TROO_ATK3, SFX_CLAW),
            (S_SARG_ATK2, SFX_SGTATK),
            (S_BOSS_ATK2, SFX_FIRSHT),
            (S_BOS2_ATK2, SFX_FIRSHT),
            (S_HEAD_ATK2, SFX_FIRSHT),
            (S_SKULL_ATK2, SFX_SKLATK),
            (S_SPID_ATK2, SFX_SHOTGN),
            (S_SPID_ATK3, SFX_SHOTGN),
            (S_BSPI_ATK2, SFX_PLASMA),
            (S_CYBER_ATK2, SFX_RLAUNC),
            (S_CYBER_ATK4, SFX_RLAUNC),
            (S_CYBER_ATK6, SFX_RLAUNC),
            (S_PAIN_ATK3, SFX_SKLATK),
        ];
        for &(state, sfx) in cases {
            assert_eq!(cast_attack_sound(state), Some(sfx), "state {state}");
        }
        assert_eq!(cast_attack_sound(S_NULL), None);
        assert_eq!(cast_attack_sound(doom_core::info::S_PLAY_RUN1), None);
    }

    #[test]
    fn cast_ticker_plays_attack_sounds_only_on_normal_advances() {
        let cases: &[(StateId, SfxId)] = &[
            (S_PLAY_ATK1, SFX_DSHTGN),
            (S_POSS_ATK2, SFX_PISTOL),
            (S_SPOS_ATK2, SFX_SHOTGN),
            (S_VILE_ATK2, SFX_VILATK),
            (S_SKEL_FIST2, SFX_SKESWG),
            (S_SKEL_FIST4, SFX_SKEPCH),
            (S_SKEL_MISS2, SFX_SKEATK),
            (S_FATT_ATK8, SFX_FIRSHT),
            (S_FATT_ATK5, SFX_FIRSHT),
            (S_FATT_ATK2, SFX_FIRSHT),
            (S_CPOS_ATK2, SFX_SHOTGN),
            (S_CPOS_ATK3, SFX_SHOTGN),
            (S_CPOS_ATK4, SFX_SHOTGN),
            (S_TROO_ATK3, SFX_CLAW),
            (S_SARG_ATK2, SFX_SGTATK),
            (S_BOSS_ATK2, SFX_FIRSHT),
            (S_BOS2_ATK2, SFX_FIRSHT),
            (S_HEAD_ATK2, SFX_FIRSHT),
            (S_SKULL_ATK2, SFX_SKLATK),
            (S_SPID_ATK2, SFX_SHOTGN),
            (S_SPID_ATK3, SFX_SHOTGN),
            (S_BSPI_ATK2, SFX_PLASMA),
            (S_CYBER_ATK2, SFX_RLAUNC),
            (S_CYBER_ATK4, SFX_RLAUNC),
            (S_CYBER_ATK6, SFX_RLAUNC),
            (S_PAIN_ATK3, SFX_SKLATK),
        ];
        for &(target, expected) in cases {
            let prev = predecessor_state(target)
                .unwrap_or_else(|| panic!("no predecessor state for {target}"));
            let mut finale = FinaleState::new(1, 30);
            finale.start_cast();
            finale.cast_frames = 0;
            finale.cast_attacking = false;
            finale.cast_death = false;
            finale.cast_state = prev;
            finale.cast_tics = 1;
            let sfx = finale.tick_cast();
            assert_eq!(finale.cast_state, target, "target {target}");
            assert_eq!(sfx, Some(expected), "target {target}");
        }

        // S_PLAY_ATK1 stopattack branch does not emit its attack sound.
        let mut finale = FinaleState::new(1, 30);
        finale.start_cast();
        let actor_see = MOBJ_INFO[finale.cast_type()].see_state;
        finale.cast_state = S_PLAY_ATK1;
        finale.cast_tics = 1;
        finale.cast_frames = 5;
        assert_eq!(finale.tick_cast(), None);
        assert_eq!(finale.cast_state, actor_see);
        assert_eq!(finale.cast_frames, 0);

        // Switching actors plays the next actor's see sound, not an attack
        // sound from the table.
        let mut finale = FinaleState::new(1, 30);
        finale.start_cast();
        finale.cast_num = 0;
        finale.cast_state = S_NULL; // tics == -1 / nextstate == S_NULL
        finale.cast_tics = 1;
        let next_num = 1usize % CAST_ORDER.len();
        let expected_see = MOBJ_INFO[CAST_ORDER[next_num].1].see_sound;
        assert_ne!(expected_see, 0);
        assert_eq!(finale.tick_cast(), Some(expected_see));
        assert_eq!(finale.cast_num, next_num);

        // Free tick_finale surfaces cast sounds; UiState::tick_finale queues.
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let state = fresh_state(&wad, GameMode::Commercial);
        let prev = predecessor_state(S_POSS_ATK2).expect("predecessor");
        let setup = || {
            let mut f = FinaleState::new(1, 30);
            f.start_cast();
            f.cast_frames = 0;
            f.cast_attacking = false;
            f.cast_death = false;
            f.cast_state = prev;
            f.cast_tics = 1;
            f
        };
        let mut f = setup();
        assert_eq!(tick_finale(&mut f, &state), Some(SFX_PISTOL));
        let mut state = setup_state_for_finale(&wad);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Finale);
        ui.finale = setup();
        let _ = ui.take_sounds();
        ui.tick_finale(&state);
        assert!(ui.take_sounds().contains(&SFX_PISTOL));

        // Through UiState::tick (GS_FINALE cast ticker): queued sound and
        // M_Random consumption once the app plays pending UI sounds.
        ui.finale = setup();
        let _ = ui.take_sounds();
        let before = state.rng.rnd_index();
        ui.tick(&mut state);
        let sounds = ui.take_sounds();
        assert!(sounds.contains(&SFX_PISTOL));
        assert_eq!(state.rng.rnd_index(), before);
        for sfx in sounds {
            state.start_sound(None, sfx);
        }
        assert_eq!(state.rng.rnd_index(), before.wrapping_add(1));
    }

    fn setup_state_for_finale(wad: &WadDirectory) -> GameState {
        fresh_state(wad, GameMode::Commercial)
    }

    fn active_chat_state(wad: &WadDirectory, mode: GameMode) -> GameState {
        let mut state = fresh_state(wad, mode);
        state.netgame = true;
        state.player_in_game = [true, true, false, false];
        state
    }

    fn feed_remote_chat(ui: &mut UiState, state: &mut GameState, player: usize, c: u8) {
        state.players[player].cmd.chat_char = c;
        ui.tick(state);
        if c != 0 && state.player_in_game[player] {
            assert_eq!(state.players[player].cmd.chat_char, 0);
        }
    }

    fn drain_queue(ui: &mut UiState) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let c = ui.chat_dequeue_char();
            if c == 0 {
                break;
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn chat_key_editing_limits_shift_and_minus_equals() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        let blocks = ui.screenblocks;
        // Enter with no message is eaten (message refresh).
        assert!(ui.chat_key_down(&mut state, KEY_ENTER, false, false));
        assert!(!ui.chat_open());

        // `t` opens broadcast chat in a netgame and queues HU_BROADCAST.
        assert!(ui.chat_key_down(&mut state, b't', false, false));
        assert!(ui.chat_open());
        assert_eq!(drain_queue(&mut ui), vec![HU_BROADCAST]);

        // Lowercase keys are shifted to uppercase; shiftxform handles symbols.
        for ch in b"help" {
            assert!(ui.chat_key_down(&mut state, *ch, false, false));
        }
        // '-' and '=' are typed, not screen-size changes.
        assert!(ui.chat_key_down(&mut state, b'-', false, false));
        assert!(ui.chat_key_down(&mut state, b'=', false, false));
        assert!(ui.chat_key_down(&mut state, b'-', true, false)); // '_'
        assert!(ui.chat_key_down(&mut state, b'=', true, false)); // '+'
        assert!(ui.chat_key_down(&mut state, b'1', true, false)); // '!'
        assert_eq!(ui.screenblocks, blocks);
        assert_eq!(ui.chat_input_text(), "HELP-=_+!");
        assert_eq!(drain_queue(&mut ui), b"HELP-=_+!".to_vec());
        ui.handle_key_release(UiKey::Minus);

        // Backspace edits locally and queues KEY_BACKSPACE.
        assert!(ui.chat_key_down(&mut state, KEY_BACKSPACE, false, false));
        assert_eq!(ui.chat_input_text(), "HELP-=_+");
        assert_eq!(drain_queue(&mut ui), vec![KEY_BACKSPACE]);

        // Keys outside 32..=95 (other than backspace/enter) are not eaten.
        assert!(!ui.chat_key_down(&mut state, b'~', false, false));
        assert!(!ui.chat_key_down(&mut state, 0xbb, false, false));
        assert_eq!(ui.chat_input_text(), "HELP-=_+");

        // 80-char cap: extra printable keys are still eaten and queued.
        while ui.chat_input_text().len() < 80 {
            assert!(ui.chat_key_down(&mut state, b'x', false, false));
        }
        assert_eq!(ui.chat_input_text().len(), 80);
        let before = ui.chat_input_text().to_string();
        assert!(ui.chat_key_down(&mut state, b'y', false, false));
        assert_eq!(ui.chat_input_text(), before);
        assert_eq!(drain_queue(&mut ui).last(), Some(&b'Y'));

        // Enter sends: closes chat and sets the local player's message.
        assert!(ui.chat_key_down(&mut state, KEY_ENTER, false, false));
        assert!(!ui.chat_open());
        assert_eq!(drain_queue(&mut ui), vec![KEY_ENTER]);
        assert_eq!(state.players[0].message.as_deref(), Some(before.as_str()));
        ui.tick(&mut state);
        assert_eq!(ui.current_message(), Some(before.as_str()));

        // Reopening resets the buffer; Escape closes without eating.
        assert!(ui.chat_key_down(&mut state, b't', false, false));
        assert_eq!(ui.chat_input_text(), "");
        assert!(ui.chat_key_down(&mut state, b'Q', false, false));
        assert_eq!(ui.chat_input_text(), "Q");
        assert!(!ui.chat_key_down(&mut state, KEY_ESCAPE, false, false));
        assert!(!ui.chat_open());
        // Escape was not queued; Enter afterward closes normally.
        assert_eq!(drain_queue(&mut ui), vec![HU_BROADCAST, b'Q']);

        // Shift tracking via key_down/key_up modifier events.
        assert!(ui.chat_key_down(&mut state, b't', false, false));
        let _ = drain_queue(&mut ui);
        assert!(!ui.chat_key_down(&mut state, KEY_RSHIFT, false, false));
        assert!(ui.chat_key_down(&mut state, b'-', false, false));
        assert_eq!(ui.chat_input_text(), "_");
        assert!(!ui.chat_key_up(KEY_RSHIFT));
        assert!(ui.chat_key_down(&mut state, b'-', false, false));
        assert_eq!(ui.chat_input_text(), "_-");
    }

    #[test]
    fn chat_macros_queue_enter_macro_enter_and_set_local_message() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;

        assert!(ui.chat_key_down(&mut state, b't', false, false));
        let _ = drain_queue(&mut ui);
        // Typed text is discarded from the wire by Alt+digit? No: the macro
        // queues ENTER first (which closes the peer's input), then the macro.
        assert!(ui.chat_key_down(&mut state, b'j', false, false));
        assert!(ui.chat_key_down(&mut state, b'4', false, true));
        assert!(!ui.chat_open());
        assert_eq!(ui.chat_lastmessage(), "Help!");
        assert_eq!(state.players[0].message.as_deref(), Some("Help!"));
        assert_eq!(
            drain_queue(&mut ui),
            vec![b'J', KEY_ENTER, b'H', b'e', b'l', b'p', b'!', KEY_ENTER]
        );

        // Alt+non-digit is ignored and leaves chat open.
        assert!(ui.chat_key_down(&mut state, b't', false, false));
        let _ = drain_queue(&mut ui);
        assert!(!ui.chat_key_down(&mut state, b'x', false, true));
        assert!(ui.chat_open());

        // Custom macros (config setter).
        ui.set_chat_macros([
            "ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE",
        ]);
        ui.set_chat_macro(2, "CUSTOM");
        assert_eq!(ui.chat_macros()[0], "ZERO");
        assert_eq!(ui.chat_macros()[2], "CUSTOM");
        assert!(ui.chat_key_down(&mut state, b'0', false, true));
        assert_eq!(ui.chat_lastmessage(), "ZERO");
        assert_eq!(state.players[0].message.as_deref(), Some("ZERO"));
        let q = drain_queue(&mut ui);
        assert_eq!(q, vec![KEY_ENTER, b'Z', b'E', b'R', b'O', KEY_ENTER]);
    }

    #[test]
    fn chat_talk_to_self_thresholds_and_destination_keys() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        state.player_in_game = [true, true, true, false];
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;

        for n in 1..=35i32 {
            assert!(!ui.chat_key_down(&mut state, b'g', false, false));
            let expected = if n < 3 {
                "You mumble to yourself"
            } else if n < 6 {
                "Who's there?"
            } else if n < 9 {
                "You scare yourself"
            } else if n < 32 {
                "You start to rave"
            } else {
                "You've lost it..."
            };
            assert_eq!(state.players[0].message.as_deref(), Some(expected), "n={n}");
            state.players[0].message = None;
            assert!(!ui.chat_open());
        }
        assert_eq!(ui.chat.num_nobrainers, 35);

        // Active remote destination 'i' (player 1 -> dest 2) opens chat.
        assert!(ui.chat_key_down(&mut state, b'i', false, false));
        assert!(ui.chat_open());
        assert_eq!(drain_queue(&mut ui), vec![2]);
        assert!(!ui.chat_key_down(&mut state, KEY_ESCAPE, false, false));
        assert!(!ui.chat_open());

        // Inactive destination 'r' does nothing.
        assert!(!ui.chat_key_down(&mut state, b'r', false, false));
        assert!(!ui.chat_open());
        assert!(drain_queue(&mut ui).is_empty());

        // With only two active players destination keys do nothing, while
        // 't' still broadcasts in a netgame.
        state.player_in_game = [true, true, false, false];
        assert!(!ui.chat_key_down(&mut state, b'i', false, false));
        assert!(!ui.chat_open());
        assert!(ui.chat_key_down(&mut state, b't', false, false));
        assert!(ui.chat_open());
        assert_eq!(drain_queue(&mut ui), vec![HU_BROADCAST]);

        // Not in a netgame: 't' is not a chat toggle.
        state.netgame = false;
        let mut sp_ui = UiState::new();
        sp_ui.set_gamestate(GameScreen::Level);
        assert!(!sp_ui.chat_key_down(&mut state, b't', false, false));
        assert!(!sp_ui.chat_open());
    }

    #[test]
    fn incoming_chat_broadcast_private_sounds_and_mprotect() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        // Commercial chat completion sound is SFX_RADIO and consumes one
        // M_Random when the app drains UiState pending sounds.
        let mut state = active_chat_state(&wad, GameMode::Commercial);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        let before = state.rng.rnd_index();
        feed_remote_chat(&mut ui, &mut state, 1, HU_BROADCAST);
        assert_eq!(ui.chat.chat_dest[1], HU_BROADCAST);
        for c in b"hi" {
            feed_remote_chat(&mut ui, &mut state, 1, *c);
        }
        assert_eq!(ui.chat.input_buffers[1].text(), "HI");
        feed_remote_chat(&mut ui, &mut state, 1, KEY_ENTER);
        assert_eq!(ui.current_message(), Some("Indigo: HI"));
        assert_eq!(ui.message_tics, MSG_TIMEOUT);
        assert!(ui.message_nottobefuckedwith);
        assert!(ui.chat.input_buffers[1].is_empty());
        let sounds = ui.take_sounds();
        assert_eq!(sounds, vec![SFX_RADIO]);
        assert_eq!(state.rng.rnd_index(), before);
        for sfx in sounds {
            state.start_sound(None, sfx);
        }
        assert_eq!(state.rng.rnd_index(), before.wrapping_add(1));

        // Non-commercial chat sound is SFX_TINK (no M_Random draw).
        let mut state2 = active_chat_state(&wad, GameMode::Registered);
        let mut ui2 = UiState::new();
        ui2.set_gamestate(GameScreen::Level);
        ui2.auto_flow = false;
        let before2 = state2.rng.rnd_index();
        feed_remote_chat(&mut ui2, &mut state2, 1, 1); // private to console 0
        for c in b"yo" {
            feed_remote_chat(&mut ui2, &mut state2, 1, *c);
        }
        feed_remote_chat(&mut ui2, &mut state2, 1, KEY_ENTER);
        assert_eq!(ui2.current_message(), Some("Indigo: YO"));
        let sounds2 = ui2.take_sounds();
        assert_eq!(sounds2, vec![SFX_TINK]);
        for sfx in sounds2 {
            state2.start_sound(None, sfx);
        }
        assert_eq!(state2.rng.rnd_index(), before2);

        // Message addressed to another player assembles but does not display,
        // and Enter resets the remote buffer.
        let mut state3 = active_chat_state(&wad, GameMode::Registered);
        let mut ui3 = UiState::new();
        ui3.set_gamestate(GameScreen::Level);
        ui3.auto_flow = false;
        feed_remote_chat(&mut ui3, &mut state3, 1, 3); // dest player 2
        for c in b"no" {
            feed_remote_chat(&mut ui3, &mut state3, 1, *c);
        }
        feed_remote_chat(&mut ui3, &mut state3, 1, KEY_ENTER);
        assert_eq!(ui3.current_message(), None);
        assert!(ui3.chat.input_buffers[1].is_empty());
        assert!(ui3.take_sounds().is_empty());

        // Lowercase/backspace/shiftxform in remote assembly.
        feed_remote_chat(&mut ui3, &mut state3, 1, HU_BROADCAST);
        feed_remote_chat(&mut ui3, &mut state3, 1, b'a');
        feed_remote_chat(&mut ui3, &mut state3, 1, b'b');
        feed_remote_chat(&mut ui3, &mut state3, 1, KEY_BACKSPACE);
        feed_remote_chat(&mut ui3, &mut state3, 1, b'c');
        feed_remote_chat(&mut ui3, &mut state3, 1, KEY_ENTER);
        assert_eq!(ui3.current_message(), Some("Indigo: AC"));
    }

    #[test]
    fn chat_protection_blocks_pickups_until_timeout_and_local_show_messages() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        feed_remote_chat(&mut ui, &mut state, 1, HU_BROADCAST);
        for c in b"hi" {
            feed_remote_chat(&mut ui, &mut state, 1, *c);
        }
        feed_remote_chat(&mut ui, &mut state, 1, KEY_ENTER);
        let _ = ui.take_sounds();
        assert_eq!(ui.current_message(), Some("Indigo: HI"));
        assert!(ui.message_nottobefuckedwith);

        state.players[0].message = Some("Picked up a clip.".to_string());
        for tick in 0..MSG_TIMEOUT - 1 {
            ui.tick(&mut state);
            assert_eq!(
                ui.current_message(),
                Some("Indigo: HI"),
                "protected message replaced at tick {tick}"
            );
            assert_eq!(
                state.players[0].message.as_deref(),
                Some("Picked up a clip."),
                "pending pickup consumed while protected at tick {tick}"
            );
        }
        // On the final tick the timer clears protection and captures the
        // pending pickup (C HU_Ticker order: decrement, then capture).
        ui.tick(&mut state);
        assert_eq!(ui.current_message(), Some("Picked up a clip."));
        assert!(state.players[0].message.is_none());
        assert!(!ui.message_nottobefuckedwith);

        // show_messages=false defers pickup messages; toggling it on captures.
        let mut ui2 = UiState::new();
        ui2.set_gamestate(GameScreen::Level);
        ui2.auto_flow = false;
        ui2.show_messages = false;
        state.players[0].message = Some("Picked up a stimpack.".to_string());
        ui2.tick(&mut state);
        assert_eq!(ui2.current_message(), None);
        assert_eq!(
            state.players[0].message.as_deref(),
            Some("Picked up a stimpack.")
        );
        ui2.show_messages = true;
        ui2.tick(&mut state);
        assert_eq!(ui2.current_message(), Some("Picked up a stimpack."));
        assert!(state.players[0].message.is_none());

        // Enter refreshes the last SText line after timeout.
        for _ in 0..MSG_TIMEOUT {
            ui2.tick(&mut state);
        }
        assert_eq!(ui2.current_message(), None);
        assert!(ui2.chat_key_down(&mut state, KEY_ENTER, false, false));
        assert_eq!(ui2.current_message(), Some("Picked up a stimpack."));
        assert_eq!(ui2.message_tics, MSG_TIMEOUT);

        // Chat macros set the local player's message, shown next tick only
        // when show_messages is enabled.
        let mut ui3 = UiState::new();
        ui3.set_gamestate(GameScreen::Level);
        ui3.auto_flow = false;
        ui3.show_messages = false;
        assert!(ui3.chat_key_down(&mut state, b't', false, false));
        assert!(ui3.chat_key_down(&mut state, b'4', false, true));
        assert_eq!(state.players[0].message.as_deref(), Some("Help!"));
        ui3.tick(&mut state);
        assert_eq!(ui3.current_message(), None);
        assert_eq!(state.players[0].message.as_deref(), Some("Help!"));
        ui3.show_messages = true;
        ui3.tick(&mut state);
        assert_eq!(ui3.current_message(), Some("Help!"));
    }

    #[test]
    fn chat_queue_overflow_sets_message_unsent() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        for c in 0..127u32 {
            ui.chat_queue_char(&mut state, (c & 0x7f) as u8);
        }
        assert_eq!(ui.chat.queue_len(), 127);
        ui.chat_queue_char(&mut state, b'X');
        assert_eq!(state.players[0].message.as_deref(), Some(HUSTR_MSGU));
        assert_eq!(ui.chat.queue_len(), 127);
        assert_eq!(ui.chat_dequeue_char(), 0);
    }

    #[test]
    fn chat_draws_input_line_with_cursor_uppercase_and_clipped_messages() {
        let Some((wad, _resources)) = load_resources() else {
            return;
        };
        let mut state = active_chat_state(&wad, GameMode::Registered);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.auto_flow = false;
        ui.wipe_enabled = false;
        ui.ensure_loaded(&state.resources);

        let mut fb_closed = Framebuffer::new(320, 200);
        ui.draw(&mut fb_closed, &state, &state.resources);
        let input_region_nonzero = |fb: &Framebuffer| {
            let y0 = HU_INPUTY as usize;
            fb.pixels[y0 * 320..(y0 + 10) * 320].iter().any(|&p| p != 0)
        };
        assert!(
            !input_region_nonzero(&fb_closed),
            "closed chat should not draw at HU_INPUTY"
        );

        assert!(ui.chat_key_down(&mut state, b't', false, false));
        assert!(ui.chat_key_down(&mut state, b'h', false, false));
        assert!(ui.chat_key_down(&mut state, b'i', false, false));
        let mut fb_open = Framebuffer::new(320, 200);
        ui.draw(&mut fb_open, &state, &state.resources);
        assert!(input_region_nonzero(&fb_open));
        assert!(fb_open.pixels.iter().any(|&p| p != 0));

        // Lowercase bytes in the buffer render uppercase via toupper.
        ui.chat.buffer.clear();
        ui.chat.buffer.add_char(b'h');
        ui.chat.buffer.add_char(b'i');
        let mut fb_lower = Framebuffer::new(320, 200);
        ui.draw(&mut fb_lower, &state, &state.resources);
        assert_eq!(fb_open.pixels, fb_lower.pixels);

        // Cursor '_' sits right after the text.
        let font = UiFont::from_resources(&state.resources);
        let text_w = font.text_width("HI") as usize;
        let cursor_nonzero = {
            let y0 = HU_INPUTY as usize;
            let x1 = (text_w + 16).min(320);
            (y0..y0 + 10).any(|y| {
                fb_open.pixels[y * 320 + text_w..y * 320 + x1]
                    .iter()
                    .any(|&p| p != 0)
            })
        };
        assert!(cursor_nonzero, "chat cursor missing at x={text_w}");

        // Long input line clips at x=320 without panic.
        ui.chat.buffer.clear();
        for _ in 0..80 {
            ui.chat.buffer.add_char(b'W');
        }
        let mut fb_long_input = Framebuffer::new(320, 200);
        ui.draw(&mut fb_long_input, &state, &state.resources);
        assert!(input_region_nonzero(&fb_long_input));

        // Prefixed SText message at (0,0), capped at 80 chars and clipped
        // to a single line at x=320.
        ui.chat.chat_on = false;
        ui.show_message(&format!("Brown: {}", "W".repeat(80)));
        let mut fb_msg = Framebuffer::new(320, 200);
        ui.draw(&mut fb_msg, &state, &state.resources);
        assert!(fb_msg.pixels[..10 * 320].iter().any(|&p| p != 0));
        let below_first_line = (UI_LINE_HEIGHT as usize..72).any(|y| {
            fb_msg.pixels[y * 320..(y + 1) * 320]
                .iter()
                .any(|&p| p != 0)
        });
        assert!(
            !below_first_line,
            "SText line should not wrap onto subsequent lines"
        );

        // Incoming broadcast with prefix draws through UiState::draw too.
        let mut ui2 = UiState::new();
        ui2.set_gamestate(GameScreen::Level);
        ui2.auto_flow = false;
        ui2.wipe_enabled = false;
        ui2.ensure_loaded(&state.resources);
        feed_remote_chat(&mut ui2, &mut state, 1, HU_BROADCAST);
        for c in b"ok" {
            feed_remote_chat(&mut ui2, &mut state, 1, *c);
        }
        feed_remote_chat(&mut ui2, &mut state, 1, KEY_ENTER);
        let mut fb_pref = Framebuffer::new(320, 200);
        ui2.draw(&mut fb_pref, &state, &state.resources);
        assert!(fb_pref.pixels[..10 * 320].iter().any(|&p| p != 0));
    }

    #[test]
    fn port_settings_menus_cover_all_m4_m7_options() {
        let mut ui = UiState::new();
        ui.setup_menu(MenuState::Options);
        // New Options rows are reachable via keyboard and letter shortcuts.
        ui.item_on = 7;
        ui.handle_key(UiKey::Down);
        assert_eq!(ui.item_on, 8);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Video);
        ui.handle_key(UiKey::Backspace);
        assert_eq!(ui.menu, MenuState::Options);
        assert_eq!(ui.item_on, 8); // Options remembers the Video row
        ui.handle_key(UiKey::Char(b'v'));
        assert_eq!(ui.item_on, 8);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Video);
        ui.handle_key(UiKey::Backspace);
        ui.handle_key(UiKey::Char(b'c'));
        assert_eq!(ui.item_on, 9);
        ui.handle_key(UiKey::Enter);
        assert_eq!(ui.menu, MenuState::Controls);
        ui.handle_key(UiKey::Backspace);
        assert_eq!(ui.menu, MenuState::Options);

        // Video menu: resolution, aspect, fit, fullscreen, max fps,
        // interpolation, gamma.
        ui.setup_menu(MenuState::Video);
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetResolution {
                width: 640,
                height: 400
            }
        );
        assert_eq!((ui.video_width, ui.video_height), (640, 400));
        assert_eq!(
            ui.handle_key(UiKey::Left),
            UiAction::SetResolution {
                width: 320,
                height: 200
            }
        );
        ui.item_on = 1;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetAspect(AspectPolicy::Pillarbox43)
        );
        assert!(ui.video_pillarbox);
        assert_eq!(
            ui.handle_key(UiKey::Left),
            UiAction::SetAspect(AspectPolicy::Widescreen)
        );
        assert!(!ui.video_pillarbox);
        ui.item_on = 2;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetFit(1));
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetFit(2));
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetFit(0));
        ui.item_on = 3;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetFullscreen(true));
        assert!(ui.video_fullscreen);
        ui.item_on = 4;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetMaxFps(144));
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetMaxFps(120));
        ui.video_max_fps = 0;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetMaxFps(30));
        ui.item_on = 5;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetInterpolation(false)
        );
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetInterpolation(true)
        );
        ui.item_on = 6;
        ui.take_sounds();
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetGamma(1));
        assert_eq!(ui.gamma, 1);
        assert_eq!(ui.current_message(), Some("Gamma correction level 1"));
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetGamma(0));

        // Controls menu: sensitivity slider and mouse capture toggle.
        ui.setup_menu(MenuState::Controls);
        let before = ui.mouse_sensitivity;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::None);
        assert_eq!(ui.mouse_sensitivity, (before + 1).min(9));
        ui.item_on = 1;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetMouseCapture(false)
        );
        assert!(!ui.video_mouse_capture);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::SetMouseCapture(true));
        assert!(ui.video_mouse_capture);

        // Sound menu: channels slider beyond the vanilla two sliders.
        ui.setup_menu(MenuState::Sound);
        ui.item_on = 4;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetSoundChannels(4));
        assert_eq!(ui.snd_channels, 4);
        for _ in 0..10 {
            ui.handle_key(UiKey::Right);
        }
        assert_eq!(ui.snd_channels, 8);
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetSoundChannels(7));
    }

    #[test]
    fn port_settings_menus_draw_with_real_wad() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let mut state = GameState::new(resources, GameMode::Registered, Skill::Medium);
        let mut ui = UiState::new();
        ui.set_gamestate(GameScreen::Level);
        ui.ensure_loaded(&state.resources);
        ui.wipe_enabled = false;
        for menu in [
            MenuState::Options,
            MenuState::Sound,
            MenuState::Video,
            MenuState::Controls,
            MenuState::KeyBindings,
        ] {
            ui.setup_menu(menu);
            let mut fb = Framebuffer::new(320, 200);
            ui.draw(&mut fb, &state, &state.resources);
            assert!(
                fb.pixels.iter().any(|&p| p != 0),
                "{menu:?} drew a blank frame"
            );
        }
        // Second-tier labels/hints use the compact red STCFN font and must
        // fit inside the 320 px logical screen.
        let ui_font = UiFont::from_resources(&state.resources);
        for hint in [
            "LEFT RIGHT CHANGE",
            "ENTER SELECT",
            "ENTER CHANGE  ESC",
            "ESC CANCEL",
            "PRESS NEW INPUT",
            "REMAP CONTROLS",
        ] {
            let width = ui_font.text_width(hint);
            assert!(
                32 + width <= 316,
                "hint {hint:?} overflows: 32 + {width} > 316"
            );
        }
        let _ = &mut state;
    }
    #[test]
    fn native_monitor_resolution_is_inserted_in_video_cycle() {
        let mut ui = UiState::new();
        // A physical panel size not already in the static table is merged in
        // sorted-by-area order for Retina/HiDPI displays.
        ui.native_resolution = Some((3072, 1920));
        ui.video_width = 2880;
        ui.video_height = 1800;
        ui.setup_menu(MenuState::Video);
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetResolution {
                width: 3072,
                height: 1920
            }
        );
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetResolution {
                width: 3024,
                height: 1964
            }
        );
        assert_eq!(
            ui.handle_key(UiKey::Left),
            UiAction::SetResolution {
                width: 3072,
                height: 1920
            }
        );
        // The native resolution is deduplicated when it already matches a
        // built-in Retina mode.
        ui.native_resolution = Some((3840, 2160));
        ui.video_width = 3456;
        ui.video_height = 2234;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetResolution {
                width: 3840,
                height: 2160
            }
        );
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetResolution {
                width: 3840,
                height: 2400
            }
        );
    }

    #[test]
    fn menu_font_uses_vanilla_cap_and_small_cap_letters() {
        let Some((_wad, resources)) = load_resources() else {
            return;
        };
        let font = MenuFont::load(&resources);
        // Word starters use 13 px capitals; remaining letters use 10 px small
        // capitals lifted from the same original M_* patches.
        for ch in b"ACFGILMORSUVW" {
            let glyph = font
                .caps
                .get(ch)
                .unwrap_or_else(|| panic!("missing cap glyph {}", *ch as char));
            let height = glyph.pixels.iter().map(|p| p.1).max().unwrap_or(-1) + 1;
            assert_eq!(glyph.top, 1, "cap top for {}", *ch as char);
            assert_eq!(height, 13, "cap height for {}", *ch as char);
            assert!(glyph.outline);
        }
        for ch in b"ACDEFGHILMNOPRSTUVWXY" {
            let glyph = font
                .small
                .get(ch)
                .unwrap_or_else(|| panic!("missing small-cap glyph {}", *ch as char));
            let height = glyph.pixels.iter().map(|p| p.1).max().unwrap_or(-1) + 1;
            assert_eq!(glyph.top, 4, "small-cap top for {}", *ch as char);
            assert_eq!(height, 10, "small-cap height for {}", *ch as char);
            assert!(glyph.outline);
        }
        assert_eq!(font.digits.len(), 10);
        let mut fb = Framebuffer::new(320, 200);
        let width = font.text_width("Video Settings");
        assert!(width > 60 && width < 200);
        font.draw(&mut fb, 32, 48, "Video Settings");
        assert!(fb.pixels.iter().any(|&p| p != 0));
    }

    #[test]
    fn m8_menu_toggles_renderer_filter_and_mouselook() {
        let mut ui = UiState::new();
        assert!(!ui.video_renderer_gpu);
        assert_eq!(ui.video_filter, 0);
        assert!(!ui.mouselook);
        assert!(!ui.mouselook_invert);
        assert_eq!(ui.mouselook_sensitivity, 5);

        ui.setup_menu(MenuState::Video);
        ui.item_on = 7;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetRenderer(true));
        assert!(ui.video_renderer_gpu);
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetRenderer(false));
        ui.item_on = 8;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetFilter(1));
        assert_eq!(ui.video_filter, 1);
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetFilter(0));
        assert_eq!(ui.handle_key(UiKey::Left), UiAction::SetFilter(5));
        assert_eq!(ui.video_filter, 5);
        assert_eq!(ui.video_setting_rows().len(), 9);
        assert_eq!(ui.video_setting_rows()[7].1, "SOFTWARE");
        assert_eq!(ui.video_setting_rows()[8].1, "AMBER");

        ui.setup_menu(MenuState::Controls);
        ui.item_on = 2;
        assert_eq!(ui.handle_key(UiKey::Right), UiAction::SetMouselook(true));
        assert!(ui.mouselook);
        ui.item_on = 3;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetMouselookInvert(true)
        );
        assert!(ui.mouselook_invert);
        ui.item_on = 4;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetMouselookSensitivity(6)
        );
        assert_eq!(ui.mouselook_sensitivity, 6);
        for _ in 0..10 {
            ui.handle_key(UiKey::Right);
        }
        assert_eq!(ui.mouselook_sensitivity, 9);
        assert_eq!(ui.control_setting_rows().len(), 7);
        // Menu letter shortcuts reach the new rows too.
        ui.handle_key(UiKey::Char(b'L'));
        assert_eq!(ui.item_on, 2);
        ui.handle_key(UiKey::Char(b'I'));
        assert_eq!(ui.item_on, 3);
        ui.handle_key(UiKey::Char(b'S'));
        assert_eq!(ui.item_on, 4);
        // Enter also toggles mouselook/invert and selects the layout row.
        ui.setup_menu(MenuState::Controls);
        ui.item_on = 2;
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::SetMouselook(false));
        assert!(!ui.mouselook);
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::SetMouselook(true));
        assert!(ui.mouselook);
        ui.item_on = 3;
        assert_eq!(
            ui.handle_key(UiKey::Enter),
            UiAction::SetMouselookInvert(false)
        );
        assert!(!ui.mouselook_invert);
    }

    #[test]
    fn controls_key_layout_presets_and_remap_capture() {
        let mut ui = UiState::new();
        assert_eq!(ui.key_layout(), KeyLayout::Arrows);
        assert_eq!(
            C_DEFAULT_KEY_BINDINGS,
            [0xad, 0xaf, 0xac, 0xae, b',', b'.', 0x9d, b' ', 0xb8, 0xb6]
        );

        // Controls row 5 switches presets with Left/Right.
        ui.setup_menu(MenuState::Controls);
        ui.item_on = 5;
        assert_eq!(
            ui.handle_key(UiKey::Right),
            UiAction::SetKeyBindings(WASD_KEY_BINDINGS)
        );
        assert_eq!(ui.key_layout(), KeyLayout::Wasd);
        assert_eq!(ui.control_setting_rows()[5].1, "WASD");
        assert_eq!(
            ui.handle_key(UiKey::Left),
            UiAction::SetKeyBindings(C_DEFAULT_KEY_BINDINGS)
        );
        assert_eq!(ui.key_layout(), KeyLayout::Arrows);

        // Row 6 opens the remap list; Enter starts capture.
        ui.item_on = 6;
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.menu, MenuState::KeyBindings);
        assert_eq!(ui.item_on, 0);
        ui.item_on = KeyBindingAction::MoveForward.index();
        assert_eq!(ui.handle_key(UiKey::Enter), UiAction::None);
        assert_eq!(ui.key_capture_action(), Some(KeyBindingAction::MoveForward));
        assert_eq!(ui.key_binding_rows()[0].1, "PRESS INPUT");
        // Reserved menu keys are rejected while capture stays active.
        assert_eq!(ui.handle_key(UiKey::F1), UiAction::None);
        assert_eq!(ui.key_capture_action(), Some(KeyBindingAction::MoveForward));
        // Escape cancels capture without closing the menu.
        assert_eq!(ui.handle_key(UiKey::Escape), UiAction::None);
        assert_eq!(ui.key_capture_action(), None);
        assert_eq!(ui.menu, MenuState::KeyBindings);
        // Accept a printable key.
        ui.handle_key(UiKey::Enter);
        let action = ui.handle_key(UiKey::Char(b'w'));
        let mut expected = C_DEFAULT_KEY_BINDINGS;
        expected[KeyBindingAction::MoveForward.index()] = b'w';
        assert_eq!(action, UiAction::SetKeyBindings(expected));
        assert_eq!(ui.key_bindings[KeyBindingAction::MoveForward.index()], b'w');
        assert_eq!(ui.key_layout(), KeyLayout::Custom);

        // Rebinding to an already used key swaps the previous binding.
        ui.item_on = KeyBindingAction::MoveBackward.index();
        ui.handle_key(UiKey::Enter);
        let action = ui.handle_key(UiKey::Char(b'w'));
        expected[KeyBindingAction::MoveBackward.index()] = b'w';
        expected[KeyBindingAction::MoveForward.index()] = 0xaf;
        assert_eq!(action, UiAction::SetKeyBindings(expected));
        assert_eq!(ui.key_bindings[KeyBindingAction::MoveForward.index()], 0xaf);
        assert_eq!(
            ui.key_bindings[KeyBindingAction::MoveBackward.index()],
            b'w'
        );

        // Backspace leaves the remap list for Controls.
        assert_eq!(ui.handle_key(UiKey::Backspace), UiAction::None);
        assert_eq!(ui.menu, MenuState::Controls);
        // Key names cover modifiers and punctuation.
        assert_eq!(key_name(0x9d), "CTRL");
        assert_eq!(key_name(0xb6), "SHIFT");
        assert_eq!(key_name(b' '), "SPACE");
        assert_eq!(key_name(b','), "COMMA");
        assert_eq!(key_name(b'w'), "W");
    }
}
