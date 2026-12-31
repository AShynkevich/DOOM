// SPDX-License-Identifier: GPL-2.0-only

//! Doom key codes, platform input events, and winit translation helpers.
//!
//! Key codes follow `linuxdoom-1.10/doomdef.h` so existing `.doomrc` key
//! bindings stay meaningful. Printable characters are ASCII; see
//! [`char_to_key`] (uppercased per `doomdef.h`) and
//! [`char_to_key_lowercase`] (the exact behavior of Linux Doom's X11
//! `xlatekey`, which the winit event translation mirrors so ported menu and
//! automap key checks keep working).

use winit::event::MouseButton;
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

/// Doom `NUMKEYS` table size (`doomdef.h`).
pub const NUMKEYS: usize = 256;

pub const KEY_RIGHTARROW: u8 = 0xae;
pub const KEY_LEFTARROW: u8 = 0xac;
pub const KEY_UPARROW: u8 = 0xad;
pub const KEY_DOWNARROW: u8 = 0xaf;
pub const KEY_ESCAPE: u8 = 27;
pub const KEY_ENTER: u8 = 13;
pub const KEY_TAB: u8 = 9;

pub const KEY_F1: u8 = 0x80 + 0x3b;
pub const KEY_F2: u8 = 0x80 + 0x3c;
pub const KEY_F3: u8 = 0x80 + 0x3d;
pub const KEY_F4: u8 = 0x80 + 0x3e;
pub const KEY_F5: u8 = 0x80 + 0x3f;
pub const KEY_F6: u8 = 0x80 + 0x40;
pub const KEY_F7: u8 = 0x80 + 0x41;
pub const KEY_F8: u8 = 0x80 + 0x42;
pub const KEY_F9: u8 = 0x80 + 0x43;
pub const KEY_F10: u8 = 0x80 + 0x44;
pub const KEY_F11: u8 = 0x80 + 0x57;
pub const KEY_F12: u8 = 0x80 + 0x58;

pub const KEY_BACKSPACE: u8 = 127;
pub const KEY_PAUSE: u8 = 0xff;
pub const KEY_EQUALS: u8 = 0x3d;
pub const KEY_MINUS: u8 = 0x2d;
pub const KEY_SPACE: u8 = 0x20;

pub const KEY_RSHIFT: u8 = 0x80 + 0x36;
pub const KEY_RCTRL: u8 = 0x80 + 0x1d;
pub const KEY_RALT: u8 = 0x80 + 0x38;
pub const KEY_LALT: u8 = KEY_RALT;

// `doomdef.h` only defines the right-hand modifier codes (shared by both
// sides in Linux Doom). Aliases keep platform code readable.
pub const KEY_LSHIFT: u8 = KEY_RSHIFT;
pub const KEY_LCTRL: u8 = KEY_RCTRL;

/// Platform-independent input event delivered to the game layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent {
    /// Doom key code pressed (see `KEY_*` constants).
    KeyDown(u8),
    /// Doom key code released.
    KeyUp(u8),
    /// Relative mouse motion in raw OS units: `dx` positive right, `dy`
    /// positive down. Use [`scale_mouse_delta`] to obtain Doom `mousex` /
    /// `mousey` values (`dy` is flipped to Doom's positive-up convention).
    MouseMove { dx: i16, dy: i16 },
    /// Mouse button edge. Buttons: 0 = left, 1 = middle, 2 = right (matching
    /// the X11 Button1/2/3 bits Linux Doom stores in `mousebuttons`).
    MouseButton { button: u8, down: bool },
    /// The window manager requested closing the window (e.g. titlebar close).
    QuitRequested,
    /// Window lost focus, was minimized, or became occluded. The caller should
    /// pause/reset its frame pacer and drop held input.
    FocusLost,
    /// User-requested windowed/borderless-fullscreen toggle (Alt+Enter).
    ToggleFullscreen,
    /// User-requested mouse capture on/off toggle (Alt+M).
    ToggleMouseCapture,
}

/// Map a printable ASCII character to a Doom key code, uppercasing ASCII
/// letters as described by `doomdef.h` ("Most key data are simple ascii
/// (uppercased)").
pub fn char_to_key(ch: char) -> Option<u8> {
    if ch.is_ascii() && (0x20..=0x7e).contains(&(ch as u32)) {
        Some(ch.to_ascii_uppercase() as u8)
    } else {
        None
    }
}

/// Map a printable ASCII character to a Doom key code using Linux Doom's X11
/// `xlatekey` behavior: printable ASCII with letters lowercased.
///
/// Ported menu/automap code compares against lowercase literals (`'y'`, `'f'`,
/// ...), so this is what the winit translator uses.
pub fn char_to_key_lowercase(ch: char) -> Option<u8> {
    if ch.is_ascii() && (0x20..=0x7e).contains(&(ch as u32)) {
        Some(ch.to_ascii_lowercase() as u8)
    } else {
        None
    }
}

/// Translate a winit logical key to a Doom key code.
///
/// Mirrors Linux Doom's `i_video.c:xlatekey` table (including mapping both
/// shift keys to `KEY_RSHIFT`, both control keys to `KEY_RCTRL`, and both alt
/// keys to `KEY_RALT`, plus `XK_KP_Equal`/`XK_KP_Subtract` to
/// `KEY_EQUALS`/`KEY_MINUS`). Unsupported keys return `None`.
pub fn map_winit_key(key: &Key) -> Option<u8> {
    match key {
        Key::Named(named) => match named {
            NamedKey::ArrowLeft => Some(KEY_LEFTARROW),
            NamedKey::ArrowRight => Some(KEY_RIGHTARROW),
            NamedKey::ArrowUp => Some(KEY_UPARROW),
            NamedKey::ArrowDown => Some(KEY_DOWNARROW),
            NamedKey::Escape => Some(KEY_ESCAPE),
            NamedKey::Enter => Some(KEY_ENTER),
            NamedKey::Tab => Some(KEY_TAB),
            NamedKey::Backspace | NamedKey::Delete => Some(KEY_BACKSPACE),
            NamedKey::Pause => Some(KEY_PAUSE),
            NamedKey::Space => Some(KEY_SPACE),
            NamedKey::F1 => Some(KEY_F1),
            NamedKey::F2 => Some(KEY_F2),
            NamedKey::F3 => Some(KEY_F3),
            NamedKey::F4 => Some(KEY_F4),
            NamedKey::F5 => Some(KEY_F5),
            NamedKey::F6 => Some(KEY_F6),
            NamedKey::F7 => Some(KEY_F7),
            NamedKey::F8 => Some(KEY_F8),
            NamedKey::F9 => Some(KEY_F9),
            NamedKey::F10 => Some(KEY_F10),
            NamedKey::F11 => Some(KEY_F11),
            NamedKey::F12 => Some(KEY_F12),
            NamedKey::Shift => Some(KEY_RSHIFT),
            NamedKey::Control => Some(KEY_RCTRL),
            NamedKey::Alt | NamedKey::AltGraph | NamedKey::Meta => Some(KEY_RALT),
            _ => None,
        },
        Key::Character(text) => {
            let ch = text.chars().next()?;
            char_to_key_lowercase(ch)
        }
        Key::Dead(_) | Key::Unidentified(_) => None,
    }
}

/// Translate a winit physical key for keypad keys Linux Doom's X11
/// `xlatekey` table handles explicitly: `XK_KP_Equal` -> `KEY_EQUALS` and
/// `XK_KP_Subtract` -> `KEY_MINUS`. Winit models those as physical `KeyCode`
/// variants rather than named logical keys, so the window loop uses this as a
/// fallback when the logical key is not translated. `XK_KP_Add` is not mapped
/// in C, so it stays unmapped for parity.
pub fn map_winit_physical_key(physical: PhysicalKey) -> Option<u8> {
    match physical {
        PhysicalKey::Code(KeyCode::NumpadEqual) => Some(KEY_EQUALS),
        PhysicalKey::Code(KeyCode::NumpadSubtract) => Some(KEY_MINUS),
        _ => None,
    }
}

/// Translate a winit mouse button to the Doom button index used in
/// [`PlatformEvent::MouseButton`].
pub fn map_winit_mouse_button(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Back => 3,
        MouseButton::Forward => 4,
        MouseButton::Other(n) => u8::try_from(5u32.saturating_add(u32::from(n))).unwrap_or(u8::MAX),
    }
}

/// Scale raw relative mouse motion into Doom `mousex` / `mousey` deltas.
///
/// `raw_dx` is positive right and `raw_dy` is positive down (as delivered by
/// winit `DeviceEvent::MouseMotion`). The result matches Linux Doom:
/// `i_video.c` shifts motion by `<< 2` and flips Y (`lastmousey - y`), then
/// `g_game.c:G_Responder` multiplies by `(mouseSensitivity + 5) / 10` with
/// integer truncation. Thus:
///
/// ```text
/// mousex = (raw_dx << 2) * (sensitivity + 5) / 10
/// mousey = (-raw_dy << 2) * (sensitivity + 5) / 10
/// ```
pub fn scale_mouse_delta(raw_dx: i32, raw_dy: i32, sensitivity: i32) -> (i32, i32) {
    let factor = i64::from(sensitivity) + 5;
    let mouse_x = (i64::from(raw_dx) * 4 * factor) / 10;
    let mouse_y = (i64::from(-raw_dy) * 4 * factor) / 10;
    (clamp_i32(mouse_x), clamp_i32(mouse_y))
}

/// Scale raw vertical mouse motion (`raw_dy` positive down) into a signed
/// BAM pitch delta for opt-in M8 mouselook (positive = look up).
pub fn scale_look_delta(raw_dy: i32, sensitivity: i32, invert_y: bool) -> i32 {
    let factor = i64::from(sensitivity.clamp(0, 9)) + 5;
    let mut delta = -i64::from(raw_dy) * factor * 1_000_000;
    if invert_y {
        delta = -delta;
    }
    clamp_i32(delta)
}

fn clamp_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_constants_match_doomdef() {
        assert_eq!(KEY_LEFTARROW, 0xac);
        assert_eq!(KEY_RIGHTARROW, 0xae);
        assert_eq!(KEY_UPARROW, 0xad);
        assert_eq!(KEY_DOWNARROW, 0xaf);
        assert_eq!(KEY_ESCAPE, 27);
        assert_eq!(KEY_ENTER, 13);
        assert_eq!(KEY_TAB, 9);
        assert_eq!(KEY_F1, 0xbb);
        assert_eq!(KEY_F10, 0xc4);
        assert_eq!(KEY_F11, 0xd7);
        assert_eq!(KEY_F12, 0xd8);
        assert_eq!(KEY_BACKSPACE, 127);
        assert_eq!(KEY_PAUSE, 0xff);
        assert_eq!(KEY_EQUALS, b'=');
        assert_eq!(KEY_MINUS, b'-');
        assert_eq!(KEY_RSHIFT, 0xb6);
        assert_eq!(KEY_RCTRL, 0x9d);
        assert_eq!(KEY_RALT, 0xb8);
        assert_eq!(KEY_LALT, KEY_RALT);
    }

    #[test]
    fn printable_ascii_mapping_helpers() {
        assert_eq!(char_to_key('a'), Some(b'A'));
        assert_eq!(char_to_key('Z'), Some(b'Z'));
        assert_eq!(char_to_key('1'), Some(b'1'));
        assert_eq!(char_to_key(' '), Some(0x20));
        assert_eq!(char_to_key('~'), Some(0x7e));
        assert_eq!(char_to_key('\u{7f}'), None);
        assert_eq!(char_to_key('\n'), None);
        assert_eq!(char_to_key('é'), None);

        // Linux Doom's X11 xlatekey lowercases letters.
        assert_eq!(char_to_key_lowercase('A'), Some(b'a'));
        assert_eq!(char_to_key_lowercase('a'), Some(b'a'));
        assert_eq!(char_to_key_lowercase('='), Some(b'='));
        assert_eq!(char_to_key_lowercase('€'), None);
    }

    #[test]
    fn winit_named_and_character_keys_map_to_doom_codes() {
        let named = [
            (NamedKey::ArrowLeft, KEY_LEFTARROW),
            (NamedKey::ArrowRight, KEY_RIGHTARROW),
            (NamedKey::ArrowUp, KEY_UPARROW),
            (NamedKey::ArrowDown, KEY_DOWNARROW),
            (NamedKey::Escape, KEY_ESCAPE),
            (NamedKey::Enter, KEY_ENTER),
            (NamedKey::Tab, KEY_TAB),
            (NamedKey::Space, KEY_SPACE),
            (NamedKey::Backspace, KEY_BACKSPACE),
            (NamedKey::Delete, KEY_BACKSPACE),
            (NamedKey::Pause, KEY_PAUSE),
            (NamedKey::F1, KEY_F1),
            (NamedKey::F10, KEY_F10),
            (NamedKey::F11, KEY_F11),
            (NamedKey::F12, KEY_F12),
            (NamedKey::Shift, KEY_RSHIFT),
            (NamedKey::Control, KEY_RCTRL),
            (NamedKey::Alt, KEY_RALT),
            (NamedKey::AltGraph, KEY_RALT),
            (NamedKey::Meta, KEY_RALT),
        ];
        for (named_key, expected) in named {
            assert_eq!(map_winit_key(&Key::Named(named_key)), Some(expected));
        }
        assert_eq!(map_winit_key(&Key::Character("y".into())), Some(b'y'));
        assert_eq!(map_winit_key(&Key::Character("=".into())), Some(KEY_EQUALS));
        assert_eq!(map_winit_key(&Key::Character("-".into())), Some(KEY_MINUS));
        assert_eq!(map_winit_key(&Key::Named(NamedKey::F13)), None);
        assert_eq!(map_winit_key(&Key::Named(NamedKey::CapsLock)), None);
    }

    #[test]
    fn winit_physical_keypad_equal_and_subtract_match_c_xlatekey() {
        assert_eq!(
            map_winit_physical_key(PhysicalKey::Code(KeyCode::NumpadEqual)),
            Some(KEY_EQUALS)
        );
        assert_eq!(
            map_winit_physical_key(PhysicalKey::Code(KeyCode::NumpadSubtract)),
            Some(KEY_MINUS)
        );
        // C xlatekey does not map XK_KP_Add/keypad enter to Doom keys.
        assert_eq!(
            map_winit_physical_key(PhysicalKey::Code(KeyCode::NumpadAdd)),
            None
        );
        assert_eq!(
            map_winit_physical_key(PhysicalKey::Code(KeyCode::NumpadEnter)),
            None
        );
        assert_eq!(
            map_winit_physical_key(PhysicalKey::Code(KeyCode::Equal)),
            None
        );
    }

    #[test]
    fn mouse_buttons_match_doom_indices() {
        assert_eq!(map_winit_mouse_button(MouseButton::Left), 0);
        assert_eq!(map_winit_mouse_button(MouseButton::Middle), 1);
        assert_eq!(map_winit_mouse_button(MouseButton::Right), 2);
        assert_eq!(map_winit_mouse_button(MouseButton::Back), 3);
        assert_eq!(map_winit_mouse_button(MouseButton::Forward), 4);
    }

    #[test]
    fn mouse_delta_scaling_matches_c_formula() {
        // sensitivity 5 => factor (5+5)/10 == 1 after <<2.
        assert_eq!(scale_mouse_delta(0, 0, 5), (0, 0));
        assert_eq!(scale_mouse_delta(1, 1, 5), (4, -4));
        assert_eq!(scale_mouse_delta(-3, 2, 5), (-12, -8));

        // sensitivity 0 => factor 5/10 (integer halving after <<2).
        assert_eq!(scale_mouse_delta(1, 1, 0), (2, -2));
        assert_eq!(scale_mouse_delta(3, -1, 0), (6, 2));

        // sensitivity 9 => factor 14/10; matches C truncation.
        assert_eq!(scale_mouse_delta(1, 1, 9), (5, -5));
        // sensitivity 2 => factor 7/10: 1<<2 = 4, 4*7/10 = 2.
        assert_eq!(scale_mouse_delta(1, -1, 2), (2, 2));

        // C treats mouseY as positive up: raw downward motion is negative.
        let (mx, my) = scale_mouse_delta(0, 10, 5);
        assert_eq!((mx, my), (0, -40));

        // Mouselook pitch: raw downward motion looks down (negative BAM);
        // invert-Y flips it; sensitivity 0..9 scales with the same factor.
        assert_eq!(scale_look_delta(0, 5, false), 0);
        assert_eq!(scale_look_delta(2, 5, false), -20_000_000);
        assert_eq!(scale_look_delta(2, 5, true), 20_000_000);
        assert_eq!(scale_look_delta(-2, 5, false), 20_000_000);
        assert_eq!(scale_look_delta(2, 0, false), -10_000_000);
        assert_eq!(scale_look_delta(2, 9, false), -28_000_000);
        assert_eq!(scale_look_delta(2, 99, false), -28_000_000);
    }
}
