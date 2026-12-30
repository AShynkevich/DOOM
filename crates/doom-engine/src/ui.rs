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
use doom_core::sounds::{SFX_PISTOL, SFX_PSTOP, SFX_STNMOV, SFX_SWTCHN, SFX_SWTCHX, SfxId};
use doom_core::wad::WadDirectory;

use crate::game::{AM_NOAMMO, CF_GODMODE, GameMode, GameState, MAXPLAYERS, NUMAMMO, Player, Skill};
use crate::gfx::{Framebuffer, Patch, SBARHEIGHT, SCREENHEIGHT, SCREENWIDTH, draw_patch};
use crate::items::WEAPON_INFO;
use crate::level::{MAPBLOCKSIZE, ML_DONTDRAW, ML_MAPPED, ML_SECRET};
use crate::resources::Resources;

pub const TICRATE: i32 = 35;
pub const UI_LINE_HEIGHT: i32 = 12;
pub const MSG_TIMEOUT: i32 = 4 * TICRATE;
pub const SBAR_Y: i32 = (SCREENHEIGHT - SBARHEIGHT) as i32;
pub const SKULLXOFF: i32 = -32;
pub const LINEHEIGHT: i32 = 16;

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

/// Deterministic melt screen wipe (a column-based `f_wipe.c` melt with its
/// own tiny LCG so simulation RNG is never touched).
#[derive(Debug, Clone)]
pub struct WipeState {
    width: usize,
    height: usize,
    buffer: Vec<u8>,
    target: Vec<u8>,
    column_y: Vec<i32>,
    active: bool,
    done: bool,
    ticks_elapsed: u32,
    rng: u32,
}

impl Default for WipeState {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            buffer: Vec::new(),
            target: Vec::new(),
            column_y: Vec::new(),
            active: false,
            done: true,
            ticks_elapsed: 0,
            rng: 0x1234_5678,
        }
    }
}

impl WipeState {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_rand(&mut self) -> u32 {
        // Numerical Recipes LCG, independent of doom-core/game RNG.
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rng >> 16) & 0xff
    }

    /// Begin a wipe from `prev` (old screen) to `target` (new screen).
    pub fn start(&mut self, prev: &Framebuffer, target: &Framebuffer) {
        self.start_buffers(
            prev.width.min(target.width),
            prev.height.min(target.height),
            &prev.pixels,
            &target.pixels,
        );
    }

    /// Begin a wipe from raw pixel buffers of identical dimensions.
    pub fn start_buffers(&mut self, width: usize, height: usize, prev: &[u8], target: &[u8]) {
        self.width = width;
        self.height = height;
        let len = width.saturating_mul(height);
        self.buffer = vec![0; len];
        self.target = vec![0; len];
        let copy_len = len.min(prev.len());
        self.buffer[..copy_len].copy_from_slice(&prev[..copy_len]);
        let copy_len = len.min(target.len());
        self.target[..copy_len].copy_from_slice(&target[..copy_len]);
        self.column_y = vec![0; width];
        self.rng = 0x1234_5678;
        self.ticks_elapsed = 0;
        if width == 0 || height == 0 {
            self.active = false;
            self.done = true;
            return;
        }
        // Same initialization shape as f_wipe.c's melt columns.
        let r = (self.next_rand() % 16) as i32;
        self.column_y[0] = -r;
        for i in 1..width {
            let r = (self.next_rand() % 3) as i32 - 1;
            let mut y = self.column_y[i - 1] + r;
            if y > 0 {
                y = 0;
            } else if y == -16 {
                y = -15;
            }
            self.column_y[i] = y;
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
        for _ in 0..ticks.max(0) {
            if !self.active {
                break;
            }
            let mut any_work = false;
            for i in 0..w {
                let y = self.column_y[i];
                if y < 0 {
                    self.column_y[i] = y + 1;
                    any_work = true;
                } else if (y as usize) < h {
                    let yy = y as usize;
                    let dy = if yy < 16 { yy + 1 } else { 8 };
                    let dy = dy.min(h - yy);
                    for row in yy..yy + dy {
                        let idx = row * w + i;
                        self.buffer[idx] = self.target[idx];
                    }
                    self.column_y[i] = (yy + dy) as i32;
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

#[derive(Debug, Clone)]
pub struct AutomapView {
    /// 100 = whole map fits the viewport; 50..400 supported.
    pub zoom_percent: i32,
    pub pan_x: Fixed,
    pub pan_y: Fixed,
    pub follow_player: bool,
    pub grid: bool,
}

impl Default for AutomapView {
    fn default() -> Self {
        Self {
            zoom_percent: 100,
            pan_x: 0,
            pan_y: 0,
            follow_player: false,
            grid: false,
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
        self.pan_x = self.pan_x.saturating_add(dx);
        self.pan_y = self.pan_y.saturating_add(dy);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Default)]
pub struct FinaleState {
    /// 0 = text, 1 = art/end picture.
    pub stage: i32,
    pub count: i32,
    pub episode: i32,
    pub map: i32,
}

impl FinaleState {
    pub fn new(episode: i32, map: i32) -> Self {
        Self {
            stage: 0,
            count: 0,
            episode,
            map,
        }
    }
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

/// Level display name (`HUSTR_*` for the classic episodes).
pub fn map_display_name(episode: i32, map: i32, mode: GameMode) -> String {
    if mode.is_commercial() {
        return format!("LEVEL {map}");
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

/// Next episode/map after completing `(episode, map)`, mirroring
/// `G_DoCompleted`'s non-commercial secret-level logic.  Level 8 is handled
/// by the finale path rather than this helper.
pub fn next_episode_map(episode: i32, map: i32, mode: GameMode) -> Option<(i32, i32)> {
    if mode.is_commercial() {
        if map >= 32 {
            return None;
        }
        let next = match map {
            31 | 32 => 15,
            _ => map + 1,
        };
        return Some((1, next));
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

/// Advance finale text reveal / stage transition (one 35 Hz tic).
pub fn tick_finale(finale: &mut FinaleState, state: &GameState) {
    if finale.episode == 0 {
        let (ep, map) = current_episode_map(state);
        finale.episode = ep;
        finale.map = map;
    }
    let text = finale_text(finale.episode, finale.map, state.game_mode);
    finale.count = finale.count.wrapping_add(1);
    if finale.stage == 0 && finale.count > (text.len() as i32) * TEXTSPEED + TEXTWAIT {
        finale.count = 0;
        finale.stage = 1;
    }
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

    // Arms background and six weapon slots (weaponowned[1..=6]).
    cache.draw(
        fb,
        resources,
        "STARMS",
        ox + ST_ARMSBGX,
        oy + (ST_ARMSBGY - SBAR_Y),
    );
    if state.deathmatch == 0 {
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

fn draw_messages_with(fb: &mut Framebuffer, text: &str, font: &UiFont) {
    if text.is_empty() {
        return;
    }
    // HU_Drawer draws messages from the top-left corner.  Wrap long cheat /
    // pickup strings within the logical screen width.
    font.draw_text_wrapped(fb, 0, 0, SCREENWIDTH as i32 - 4, text, None);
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
    fb.fill_rect(0, 0, fb.width as i32, fb.height as i32, COLOR_BLACK);
    let Some(level) = &state.level else {
        return;
    };
    if level.vertices.is_empty() || fb.width == 0 || fb.height == 0 {
        return;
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

    let (center_x, center_y) = if view.follow_player {
        if let Some(mo) = player_mobj {
            (
                i64::from(mo.x) + i64::from(view.pan_x),
                i64::from(mo.y) + i64::from(view.pan_y),
            )
        } else {
            (
                (min_x + max_x) / 2 + i64::from(view.pan_x),
                (min_y + max_y) / 2 + i64::from(view.pan_y),
            )
        }
    } else {
        (
            (min_x + max_x) / 2 + i64::from(view.pan_x),
            (min_y + max_y) / 2 + i64::from(view.pan_y),
        )
    };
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
    let use_mapped = !mapped.is_empty();
    for (i, line) in level.lines.iter().enumerate() {
        let visible = if !use_mapped {
            true
        } else {
            mapped.get(i).copied().unwrap_or(false) || (line.flags & ML_MAPPED) != 0 || allmap
        };
        if !visible {
            continue;
        }
        if use_mapped && (line.flags & ML_DONTDRAW) != 0 && !allmap {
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
        let cos = doom_core::angle::fine_cosine(angle_to_fine_index(mo.angle));
        let sin = doom_core::angle::fine_sine(angle_to_fine_index(mo.angle));
        let rotate = |x: Fixed, y: Fixed| -> (Fixed, Fixed) {
            let rx = fixed_mul(x, cos).wrapping_sub(fixed_mul(y, sin));
            let ry = fixed_mul(x, sin).wrapping_add(fixed_mul(y, cos));
            (rx, ry)
        };
        for &(ax, ay, bx, by) in &arrow {
            let (rax, ray) = rotate(ax, ay);
            let (rbx, rby) = rotate(bx, by);
            let (sx0, sy0) = project(mo.x.wrapping_add(rax), mo.y.wrapping_add(ray));
            let (sx1, sy1) = project(mo.x.wrapping_add(rbx), mo.y.wrapping_add(rby));
            draw_line(fb, sx0, sy0, sx1, sy1, COLOR_AMMO_WHITE);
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

fn pct(count: i32, total: i32) -> i32 {
    if total <= 0 {
        return 0;
    }
    ((count.max(0) as i64 * 100) / total as i64).clamp(0, 100) as i32
}

fn draw_wi_percent(
    fb: &mut Framebuffer,
    cache: &mut PatchCache,
    resources: &Resources,
    x_right: i32,
    y: i32,
    pct: i32,
) {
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
        cache.draw(fb, resources, "WISUCKS", x_right - 72, y);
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

fn draw_intermission_with(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    cache: &mut PatchCache,
    font: &UiFont,
    episode: i32,
    map: i32,
) {
    fb.clear(COLOR_BLACK);
    let commercial = state.game_mode.is_commercial();
    let episode = episode.max(1);
    let map = map.max(1);
    let bg_name = if commercial || (episode == 4 && state.game_mode == GameMode::Retail) {
        "INTERPIC".to_string()
    } else {
        format!("WIMAP{}", episode - 1)
    };
    if !cache.draw(fb, resources, &bg_name, 0, 0) {
        cache.draw(fb, resources, "INTERPIC", 0, 0);
    }

    // Level title + "finished!".
    let mut y = 2;
    let title_patch = if commercial {
        format!("CWILV{:02}", map - 1)
    } else {
        format!("WILV{}{:02}", episode - 1, map - 1)
    };
    if let Some((_, h)) = cache.size(resources, &title_patch) {
        cache.draw_centered(fb, resources, &title_patch, 160, y);
        y += (5 * h as i32) / 4;
    } else {
        let name = map_display_name(episode, map, state.game_mode);
        font.draw_text_centered(fb, 160, y, &name, Some(COLOR_WHITE));
        y += 15;
    }
    if !cache.draw_centered(fb, resources, "WIF", 160, y) {
        font.draw_text_centered(fb, 160, y, "FINISHED!", Some(COLOR_WHITE));
    }

    let cp = state.console_player.min(MAXPLAYERS - 1);
    let player = &state.players[cp];
    let stats_x = 50;
    let stats_y = 50;
    let lh = 18;
    let kills = pct(player.kill_count, state.totalkills);
    let items = pct(player.item_count, state.totalitems);
    let secrets = pct(player.secret_count, state.totalsecret);

    let rows = [
        ("WIOSTK", "KILLS", kills),
        ("WIOSTI", "ITEMS", items),
        ("WISCRT2", "SECRET", secrets),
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
    let seconds = state.leveltime.max(0) / TICRATE;
    draw_wi_time(fb, cache, resources, 144, time_y, seconds);

    let par = par_time(episode, map, state.game_mode);
    if !commercial && episode <= 3 {
        if !cache.draw(fb, resources, "WIPAR", 176, time_y) {
            font.draw_text_ex(fb, 176, time_y, "PAR", Some(COLOR_WHITE), 1);
        }
        draw_wi_time(fb, cache, resources, 304, time_y, par);
    }
}

/// Draw the single-player intermission screen for `(episode, map)` (1-based).
pub fn draw_intermission(
    fb: &mut Framebuffer,
    state: &GameState,
    resources: &Resources,
    episode: i32,
    map: i32,
) {
    let mut cache = PatchCache::new();
    let font = UiFont::from_resources(resources);
    draw_intermission_with(fb, state, resources, &mut cache, &font, episode, map);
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

    if finale.stage == 0 {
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
            cache.draw(fb, resources, "CREDIT", 0, 0);
        }
        return;
    }
    match episode {
        1 => {
            if !cache.draw(fb, resources, "CREDIT", 0, 0) {
                cache.draw(fb, resources, "HELP2", 0, 0);
            }
        }
        2 => {
            if !cache.draw(fb, resources, "VICTORY2", 0, 0) {
                cache.draw(fb, resources, "CREDIT", 0, 0);
            }
        }
        3 => {
            // F_BunnyScroll (PFUB1/PFUB2 + END0..6).
            let p1 = cache.get(resources, "PFUB1").cloned();
            let p2 = cache.get(resources, "PFUB2").cloned();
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

const OPTIONS_ITEMS: [MenuItem; 8] = [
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
];

const SOUND_ITEMS: [MenuItem; 4] = [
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
];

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
    Quit,
    StartSkill { skill: Skill, episode: i32 },
}

#[derive(Debug, Clone)]
struct UiDialog {
    text: String,
    action: DialogAction,
    prev_menu: MenuState,
    prev_item: usize,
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
        MenuState::ReadThis => 6,
        MenuState::ReadThis2 => 7,
        MenuState::Load => 8,
        MenuState::Save => 9,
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
    pub automap_active: bool,
    pub automap_view: AutomapView,
    automap_mapped: Vec<bool>,
    pub wipe_enabled: bool,
    pub auto_flow: bool,
    pub game_mode: GameMode,
    pub skill: Skill,
    pub episode: i32,
    pub map: i32,
    pub title_tics: i32,
    pub intermission_tics: i32,
    pub finale: FinaleState,
    pub wipe: WipeState,
    font: Option<UiFont>,
    patches: PatchCache,
    current_message: Option<String>,
    message_tics: i32,
    dialog: Option<UiDialog>,
    pending_action: UiAction,
    pending_sounds: Vec<SfxId>,
    last_on: [usize; 10],
    title_demo_requested: bool,
    level_exit_handled: bool,
    wipe_pending: bool,
    last_drawn_screen: Option<GameScreen>,
    last_frame: Option<Framebuffer>,
    current_level_name: Option<String>,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn new() -> Self {
        let mut last_on = [0usize; 10];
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
            automap_active: false,
            automap_view: AutomapView::default(),
            automap_mapped: Vec::new(),
            wipe_enabled: true,
            auto_flow: true,
            game_mode: GameMode::Registered,
            skill: Skill::Medium,
            episode: 1,
            map: 1,
            title_tics: 0,
            intermission_tics: 0,
            finale: FinaleState::default(),
            wipe: WipeState::new(),
            font: None,
            patches: PatchCache::new(),
            current_message: None,
            message_tics: 0,
            dialog: None,
            pending_action: UiAction::None,
            pending_sounds: Vec::new(),
            last_on,
            title_demo_requested: false,
            level_exit_handled: false,
            wipe_pending: false,
            last_drawn_screen: None,
            last_frame: None,
            current_level_name: None,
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
        match &state.level {
            Some(level) => {
                if self.current_level_name.as_deref() != Some(level.name.as_str()) {
                    self.current_level_name = Some(level.name.clone());
                    if let Some((ep, map)) = parse_map_label(&level.name) {
                        self.episode = ep;
                        self.map = map;
                    }
                    self.level_exit_handled = false;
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
            MenuState::ReadThis => (280, 185),
            MenuState::ReadThis2 => (330, 175),
            MenuState::Load | MenuState::Save => (80, 54),
            MenuState::None | MenuState::Message => (0, 0),
        }
    }

    fn setup_menu(&mut self, menu: MenuState) {
        self.menu = menu;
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

    /// Change game screen, clearing menus/modes and requesting a wipe for
    /// the next draw when appropriate.
    pub fn set_gamestate(&mut self, screen: GameScreen) {
        if self.screen != screen && self.last_drawn_screen.is_some() {
            self.wipe_pending = true;
        }
        self.screen = screen;
        self.menu = MenuState::None;
        self.dialog = None;
        self.pending_action = UiAction::None;
        match screen {
            GameScreen::Title => {
                self.title_tics = 0;
                self.title_demo_requested = false;
                self.automap_active = false;
            }
            GameScreen::DemoScreen => {
                self.automap_active = false;
            }
            GameScreen::Level => {
                self.automap_active = false;
                self.level_exit_handled = false;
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
        self.pending_sounds.push(id);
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
        self.current_message = Some(msg.to_string());
        self.message_tics = MSG_TIMEOUT;
    }

    pub fn toggle_detail(&mut self) -> UiAction {
        self.detail_level = 1 - self.detail_level;
        UiAction::ToggleDetail
    }

    pub fn toggle_automap(&mut self) {
        if self.screen == GameScreen::Level {
            self.automap_active = !self.automap_active;
        }
    }

    /// Optional per-line mapped flags from the renderer for the automap.
    pub fn set_automap_mapped(&mut self, mapped: Vec<bool>) {
        self.automap_mapped = mapped;
    }

    pub fn set_game_mode(&mut self, mode: GameMode) {
        self.game_mode = mode;
    }

    pub fn open_main_menu(&mut self) {
        self.dialog = None;
        self.setup_menu(MenuState::Main);
    }

    pub fn close_menu(&mut self) {
        self.remember_item();
        self.menu = MenuState::None;
        self.dialog = None;
    }

    fn open_dialog(&mut self, text: &str, action: DialogAction, needs_input: bool) {
        let prev_menu = if self.menu == MenuState::Message {
            MenuState::Main
        } else {
            self.menu
        };
        self.dialog = Some(UiDialog {
            text: text.to_string(),
            action,
            prev_menu,
            prev_item: self.item_on,
            needs_input,
        });
        self.menu = MenuState::Message;
    }

    fn cancel_dialog(&mut self) {
        if let Some(dialog) = self.dialog.take() {
            self.menu = dialog.prev_menu;
            self.item_on = dialog.prev_item;
        } else {
            self.menu = MenuState::None;
        }
    }

    fn confirm_dialog(&mut self, key: UiKey) -> UiAction {
        let Some(dialog) = self.dialog.take() else {
            return UiAction::None;
        };
        if !dialog.needs_input {
            self.menu = dialog.prev_menu;
            self.item_on = dialog.prev_item;
            return UiAction::None;
        }
        match key {
            UiKey::Char(c) if c.eq_ignore_ascii_case(&b'y') => {
                self.queue_sound(SFX_SWTCHX);
                match dialog.action {
                    DialogAction::Quit => {
                        self.menu = MenuState::None;
                        UiAction::Quit
                    }
                    DialogAction::StartSkill { skill, episode } => {
                        self.menu = MenuState::None;
                        self.skill = skill;
                        self.episode = episode.max(1);
                        self.map = 1;
                        UiAction::StartGame {
                            skill,
                            episode: self.episode,
                            map: 1,
                        }
                    }
                }
            }
            UiKey::Char(c) if c.eq_ignore_ascii_case(&b'n') => {
                self.menu = dialog.prev_menu;
                self.item_on = dialog.prev_item;
                self.queue_sound(SFX_SWTCHX);
                UiAction::None
            }
            UiKey::Escape => {
                self.menu = dialog.prev_menu;
                self.item_on = dialog.prev_item;
                self.queue_sound(SFX_SWTCHX);
                UiAction::None
            }
            _ => {
                self.dialog = Some(dialog);
                UiAction::None
            }
        }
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
                _ => UiAction::None,
            },
            _ => UiAction::None,
        }
    }

    fn activate_item(&mut self) -> UiAction {
        let menu = self.menu;
        let item = self.item_on;
        let items = self.menu_items(menu);
        let Some(entry) = items.get(item).copied() else {
            return UiAction::None;
        };
        if entry.status == 0 || entry.status == -1 {
            return UiAction::None;
        }
        let name = entry.name;
        match menu {
            MenuState::Main => match name {
                "M_NGAME" => {
                    if self.game_mode.is_commercial() {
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
                    self.setup_menu(MenuState::Load);
                    UiAction::None
                }
                "M_SAVEG" => {
                    self.setup_menu(MenuState::Save);
                    UiAction::None
                }
                "M_RDTHIS" => {
                    self.setup_menu(MenuState::ReadThis);
                    UiAction::None
                }
                "M_QUITG" => {
                    self.open_dialog(
                        "are you sure you want to\nquit this great game?\n\n(press y to quit)",
                        DialogAction::Quit,
                        true,
                    );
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
                        "are you sure? this skill level\nisn't even remotely fair.\n\npress y or n.",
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
                    UiAction::StartGame {
                        skill,
                        episode: self.episode,
                        map: 1,
                    }
                }
            }
            MenuState::Options => match item {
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
                _ => UiAction::None,
            },
            MenuState::Sound => match item {
                0 | 2 => self.adjust_item(1),
                _ => UiAction::None,
            },
            MenuState::ReadThis => {
                self.setup_menu(MenuState::ReadThis2);
                UiAction::None
            }
            MenuState::ReadThis2 => {
                self.setup_menu(MenuState::Main);
                UiAction::None
            }
            MenuState::Load | MenuState::Save => UiAction::None,
            MenuState::None | MenuState::Message => UiAction::None,
        }
    }

    /// Handle Escape: close a dialog, close a menu, or open the main menu.
    pub fn handle_escape(&mut self) -> UiAction {
        if self.dialog.is_some() {
            self.cancel_dialog();
            return UiAction::None;
        }
        if self.menu != MenuState::None {
            self.close_menu();
            return UiAction::None;
        }
        self.open_main_menu();
        UiAction::None
    }

    /// Feed a UI key event.  Returns an action for the game loop when a menu
    /// selection/options change needs to be applied.
    pub fn handle_key(&mut self, key: KeyInput) -> UiAction {
        if self.dialog.is_some() {
            return self.confirm_dialog(key);
        }
        if self.menu != MenuState::None {
            return self.handle_menu_key(key);
        }

        // Global function keys / screen-size keys while no menu is open.
        match key {
            UiKey::Escape => {
                if self.screen == GameScreen::Finale {
                    return self.advance_finale();
                }
                let opened = self.menu == MenuState::None;
                let action = self.handle_escape();
                if opened {
                    self.queue_sound(SFX_SWTCHN);
                }
                return action;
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
            UiKey::F4 => {
                self.setup_menu(MenuState::Sound);
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F5 => {
                self.queue_sound(SFX_SWTCHN);
                return self.toggle_detail();
            }
            UiKey::F8 => {
                self.toggle_messages();
                self.queue_sound(SFX_SWTCHN);
                return UiAction::None;
            }
            UiKey::F10 => {
                self.open_dialog(
                    "are you sure you want to\nquit this great game?\n\n(press y to quit)",
                    DialogAction::Quit,
                    true,
                );
                self.queue_sound(SFX_SWTCHN);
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
                    return self.finish_intermission();
                }
                UiAction::None
            }
            GameScreen::Finale => {
                if matches!(
                    key,
                    UiKey::Enter | UiKey::Char(b' ') | UiKey::Char(b'u') | UiKey::Char(b'U')
                ) {
                    return self.advance_finale();
                }
                UiAction::None
            }
            GameScreen::Level => {
                if self.automap_active {
                    self.handle_automap_key(key);
                }
                UiAction::None
            }
        }
    }

    fn handle_automap_key(&mut self, key: KeyInput) {
        match key {
            UiKey::Char(c) => match c.to_ascii_lowercase() {
                b'g' => self.automap_view.grid = !self.automap_view.grid,
                b'f' => self.automap_view.follow_player = !self.automap_view.follow_player,
                _ => {}
            },
            UiKey::Left if !self.automap_view.follow_player => {
                self.automap_view.pan(-64 * FRACUNIT, 0);
            }
            UiKey::Right if !self.automap_view.follow_player => {
                self.automap_view.pan(64 * FRACUNIT, 0);
            }
            UiKey::Up if !self.automap_view.follow_player => {
                self.automap_view.pan(0, 64 * FRACUNIT);
            }
            UiKey::Down if !self.automap_view.follow_player => {
                self.automap_view.pan(0, -64 * FRACUNIT);
            }
            _ => {}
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
                    MenuState::Sound => Some(MenuState::Options),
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

    fn advance_finale(&mut self) -> UiAction {
        if self.finale.stage == 0 {
            self.finale.stage = 1;
            self.finale.count = 0;
        } else {
            self.set_gamestate(GameScreen::Title);
        }
        UiAction::None
    }

    fn finish_intermission(&mut self) -> UiAction {
        let mode = self.game_mode;
        let ep = self.episode.max(1);
        let map = self.map.max(1);
        if mode.is_commercial() {
            if map >= 32 {
                self.set_gamestate(GameScreen::Title);
                return UiAction::None;
            }
            let next = match map {
                31 | 32 => 15,
                _ => map + 1,
            };
            self.map = next;
            self.intermission_tics = 0;
            return UiAction::StartGame {
                skill: self.skill,
                episode: 1,
                map: next,
            };
        }
        if let Some((nep, nmap)) = next_episode_map(ep, map, mode) {
            self.episode = nep;
            self.map = nmap;
            self.intermission_tics = 0;
            UiAction::StartGame {
                skill: self.skill,
                episode: nep,
                map: nmap,
            }
        } else {
            self.set_gamestate(GameScreen::Title);
            UiAction::None
        }
    }

    /// Handle level completion (`state.level_completed`) manually, e.g. if the
    /// caller drives screen transitions.  Returns `true` if a transition
    /// happened.
    pub fn notify_level_completed(&mut self, state: &GameState) -> bool {
        if self.screen != GameScreen::Level || self.level_exit_handled {
            return false;
        }
        self.sync_from_state(state);
        self.level_exit_handled = true;
        let commercial = state.game_mode.is_commercial();
        if !commercial && self.map == 8 {
            self.finale = FinaleState::new(self.episode, self.map);
            self.set_gamestate(GameScreen::Finale);
        } else {
            self.intermission_tics = 0;
            self.set_gamestate(GameScreen::Intermission);
        }
        true
    }

    /// Advance one 35 Hz UI tic.
    pub fn tick(&mut self, state: &mut GameState) {
        self.sync_from_state(state);

        if self.wipe.is_active() {
            self.wipe.step(1);
        }

        // Skull animation (`M_Ticker`).
        self.skull_anim_counter -= 1;
        if self.skull_anim_counter <= 0 {
            self.which_skull ^= 1;
            self.skull_anim_counter = 8;
        }

        // Message timeout and pickup message capture (`HU_Ticker`).
        if self.message_tics > 0 {
            self.message_tics -= 1;
            if self.message_tics == 0 {
                self.current_message = None;
            }
        }
        if self.screen == GameScreen::Level && self.show_messages {
            let cp = state.console_player.min(MAXPLAYERS - 1);
            let msg = state.players[cp].message.take();
            if let Some(msg) = msg.filter(|m| !m.is_empty()) {
                self.current_message = Some(msg);
                self.message_tics = MSG_TIMEOUT;
            }
        }

        match self.screen {
            GameScreen::Title => {
                if self.menu == MenuState::None && self.dialog.is_none() {
                    self.title_tics += 1;
                    if self.title_tics > 170 && !self.title_demo_requested {
                        self.title_demo_requested = true;
                        self.pending_action = UiAction::StartDemo(None);
                    }
                }
            }
            GameScreen::DemoScreen => {}
            GameScreen::Level => {
                if self.auto_flow && state.level_completed && !self.level_exit_handled {
                    let _ = self.notify_level_completed(state);
                }
            }
            GameScreen::Intermission => {
                self.intermission_tics = self.intermission_tics.wrapping_add(1);
            }
            GameScreen::Finale => {
                tick_finale(&mut self.finale, state);
            }
        }
    }

    /// Advance the current finale state (also available as the free
    /// [`tick_finale`] function).
    pub fn tick_finale(&mut self, state: &GameState) {
        tick_finale(&mut self.finale, state);
    }

    pub fn start_wipe(&mut self, prev: &Framebuffer, target: &Framebuffer) {
        self.wipe.start(prev, target);
        self.wipe_pending = false;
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
        let h = font.text_height(&text);
        let y = 100 - h / 2;
        let mut cy = y;
        for line in text.split('\n') {
            // Keep the original STCFN font palette: the glyphs contain red
            // highlight/shadow shades (177..191). Forcing pure white flattens
            // the shading and turns the message into a white blur.
            font.draw_text_centered(fb, 160, cy, line, None);
            cy += UI_LINE_HEIGHT;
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
        let candidates: &[&str] = if page2 {
            &["HELP2", "CREDIT"]
        } else {
            &["HELP1", "CREDIT"]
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

    fn draw_menu(&mut self, fb: &mut Framebuffer, _state: &GameState, resources: &Resources) {
        if self.menu == MenuState::Message {
            self.draw_dialog(fb, resources);
            return;
        }
        let menu = self.menu;
        let font = self
            .font
            .get_or_insert_with(|| UiFont::from_resources(resources));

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
            }
            MenuState::Sound => {
                self.patches.draw(fb, resources, "M_SVOL", 60, 38);
                self.draw_thermo(fb, resources, 80, 64 + 16, 16, self.sfx_volume);
                self.draw_thermo(fb, resources, 80, 64 + 16 * 3, 16, self.music_volume);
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
                for i in 0..6 {
                    let y = 54 + LINEHEIGHT * i;
                    // M_DrawSaveLoadBorder.
                    self.patches.draw(fb, resources, "M_LSLEFT", 80 - 8, y + 7);
                    let mut x = 80;
                    for _ in 0..24 {
                        self.patches.draw(fb, resources, "M_LSCNTR", x, y + 7);
                        x += 8;
                    }
                    self.patches.draw(fb, resources, "M_LSRGHT", x, y + 7);
                    font.draw_text(fb, 80, y, "empty slot");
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
        self.patches.draw(
            fb,
            resources,
            skull,
            x + SKULLXOFF,
            y - 5 + LINEHEIGHT * self.item_on as i32,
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
        self.sync_from_state(state);
        self.ensure_loaded(resources);

        let first_draw = self.last_drawn_screen.is_none();
        let changed = self.last_drawn_screen != Some(self.screen);
        let transitioned = changed || self.wipe_pending;

        match self.screen {
            GameScreen::Title | GameScreen::DemoScreen => {
                fb.clear(COLOR_BLACK);
                if !self.patches.draw(fb, resources, "TITLEPIC", 0, 0) {
                    let font = self
                        .font
                        .get_or_insert_with(|| UiFont::from_resources(resources));
                    font.draw_text_centered(fb, 160, 60, "DOOM", Some(COLOR_WHITE));
                }
            }
            GameScreen::Level => {
                if self.automap_active {
                    draw_automap_view(fb, state, &self.automap_mapped, &self.automap_view);
                }
                let cp = state.console_player.min(MAXPLAYERS - 1);
                let msg = self.current_message.clone().or_else(|| {
                    if self.show_messages {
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
                if self.screenblocks != 11 || self.automap_active {
                    draw_status_bar_with(fb, state, resources, &mut self.patches, 0, SBAR_Y);
                }
                if state.paused {
                    self.patches.draw(fb, resources, "M_PAUSE", 126, 4);
                }
            }
            GameScreen::Intermission => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                draw_intermission_with(
                    fb,
                    state,
                    resources,
                    &mut self.patches,
                    font,
                    self.episode,
                    self.map,
                );
            }
            GameScreen::Finale => {
                let font = self
                    .font
                    .get_or_insert_with(|| UiFont::from_resources(resources));
                draw_finale_with(fb, state, resources, &mut self.patches, font, &self.finale);
            }
        }

        if transitioned && !first_draw && self.wipe_enabled && !self.wipe.is_active() {
            if let Some(prev) = self.last_frame.clone() {
                self.wipe.start(&prev, fb);
            }
            self.wipe_pending = false;
        } else if first_draw || !self.wipe_enabled {
            self.wipe_pending = false;
        }

        self.draw_wipe_overlay(fb);

        if self.menu != MenuState::None {
            self.draw_menu(fb, state, resources);
        }

        self.last_drawn_screen = Some(self.screen);
        if !self.wipe.is_active() {
            self.last_frame = Some(fb.clone());
        }
    }
}

// ===========================================================================
// Tests
// ===========================================================================
#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(ui.menu, MenuState::Skill);
        ui.handle_key(UiKey::Enter);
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
            tick_finale(&mut finale, &state);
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
        assert_eq!(ui.take_action(), UiAction::StartDemo(None));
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
        assert_eq!(ui.menu, MenuState::Main);
        ui.handle_escape();
        assert_eq!(ui.menu, MenuState::None);

        // Screen wipe triggered by a gamestate transition.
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
}
