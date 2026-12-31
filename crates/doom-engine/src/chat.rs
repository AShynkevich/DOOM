// SPDX-License-Identifier: GPL-2.0-only

//! Multiplayer chat state and input widgets (`hu_stuff.c` / `hu_lib.c`).
//!
//! Mirrors the original Linux Doom `hu_itext_t` input buffers, the 128-byte
//! chat queue, English shift translation, chat macros, destination routing
//! and the per-player incoming chat assembly performed by `HU_Ticker`.
//! `UiState` owns one `ChatState` and exposes the app-facing key/tick/draw
//! hooks.

pub use crate::game::MAXPLAYERS;

pub const HU_BROADCAST: u8 = 5;
pub const HU_MAXLINELENGTH: usize = 80;
pub const QUEUESIZE: usize = 128;
pub const CHAT_QUEUE_SIZE: usize = QUEUESIZE;
pub const HU_QUEUESIZE: usize = QUEUESIZE;
pub const HU_INPUTX: i32 = 0;
/// `HU_INPUTY` = `HU_MSGY + HU_MSGHEIGHT * (hu_font[0]->height + 1)`.
/// The stock `STCFN033` glyph is 7 pixels high, giving 8.
pub const HU_INPUTY: i32 = 8;
pub const HU_INPUTWIDTH: usize = 64;
pub const HU_INPUTHEIGHT: usize = 1;
pub const HU_MSGTIMEOUT: i32 = 4 * 35;

pub const KEY_ENTER: u8 = 13;
pub const KEY_ESCAPE: u8 = 27;
pub const KEY_BACKSPACE: u8 = 127;
pub const KEY_RSHIFT: u8 = 0x80 + 0x36;
pub const KEY_RALT: u8 = 0x80 + 0x38;
pub const KEY_LALT: u8 = KEY_RALT;
pub const HU_INPUTTOGGLE: u8 = b't';

pub const HUSTR_MSGU: &str = "[Message unsent]";

/// `chat_macros[]` in `hu_stuff.c` (`d_englsh.h` `HUSTR_CHATMACRO0..9`).
pub const CHAT_MACROS: [&str; 10] = [
    "No",
    "I'm ready to kick butt!",
    "I'm OK.",
    "I'm not looking too good!",
    "Help!",
    "You suck!",
    "Next time, scumbag...",
    "Come here!",
    "I'll take care of it.",
    "Yes",
];

/// `player_names[]` in `hu_stuff.c` (`HUSTR_PLRGREEN` etc.).
pub const CHAT_PLAYER_NAMES: [&str; MAXPLAYERS] = ["Green: ", "Indigo: ", "Brown: ", "Red: "];
pub const PLAYER_NAMES: [&str; MAXPLAYERS] = CHAT_PLAYER_NAMES;

/// `HUSTR_TALKTOSELF1..5`.
pub const TALK_TO_SELF_MESSAGES: [&str; 5] = [
    "You mumble to yourself",
    "Who's there?",
    "You scare yourself",
    "You start to rave",
    "You've lost it...",
];
pub const TALK_TO_SELF: [&str; 5] = TALK_TO_SELF_MESSAGES;

/// `destination_keys[]` in `HU_Responder`.
pub const DESTINATION_KEYS: [u8; MAXPLAYERS] = *b"gibr";

/// `english_shiftxform[]` from `hu_stuff.c` (128 bytes, verbatim).
pub const ENGLISH_SHIFTXFORM: [u8; 128] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, // 0..31 control bytes
    32, 33, 34, 35, 36, 37, 38, 34, // ' ' '!' '"' '#' '$' '%' '&' '"'
    40, 41, 42, 43, 60, 95, 62, 63, // '(' ')' '*' '+' '<' '_' '>' '?'
    41, 33, 64, 35, 36, 37, 94, 38, 42, 40, // ')' '!' '@' '#' '$' '%' '^' '&' '*' '('
    58, 58, 60, 43, 62, 63, 64, // ':' ':' '<' '+' '>' '?' '@'
    65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88,
    89, 90, // 'A'..'Z'
    91, 33, 93, 34, 95, 39, // '[' '!' ']' '"' '_' '\''
    65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88,
    89, 90, // 'a'..'z' -> 'A'..'Z'
    123, 124, 125, 126, 127, // '{' '|' '}' '~' DEL
];

/// Alias matching the C variable name.
pub const SHIFTXFORM: [u8; 128] = ENGLISH_SHIFTXFORM;

pub fn shiftxform_char(c: u8) -> u8 {
    let idx = usize::from(c);
    if idx < ENGLISH_SHIFTXFORM.len() {
        ENGLISH_SHIFTXFORM[idx]
    } else {
        c
    }
}

/// `HU_Responder`'s local shift rule: `if (shiftdown || (c >= 'a' && c <= 'z'))`.
pub fn shifted_char(c: u8, shift: bool) -> u8 {
    if shift || c.is_ascii_lowercase() {
        shiftxform_char(c)
    } else {
        c
    }
}

/// Talk-to-self message selected from the cumulative `num_nobrainers` count.
pub fn talk_to_self_message(num_nobrainers: i32) -> &'static str {
    if num_nobrainers < 3 {
        TALK_TO_SELF_MESSAGES[0]
    } else if num_nobrainers < 6 {
        TALK_TO_SELF_MESSAGES[1]
    } else if num_nobrainers < 9 {
        TALK_TO_SELF_MESSAGES[2]
    } else if num_nobrainers < 32 {
        TALK_TO_SELF_MESSAGES[3]
    } else {
        TALK_TO_SELF_MESSAGES[4]
    }
}

/// Build a `hu_stext_t` line (`HUlib_addMessageToSText`): optional prefix
/// followed by the message, capped at the 80-byte text-line capacity.
pub fn stext_line(prefix: Option<&str>, msg: &str) -> String {
    let mut out = Vec::with_capacity(HU_MAXLINELENGTH);
    if let Some(prefix) = prefix {
        for &b in prefix.as_bytes() {
            if out.len() == HU_MAXLINELENGTH {
                break;
            }
            out.push(b);
        }
    }
    for &b in msg.as_bytes() {
        if out.len() == HU_MAXLINELENGTH {
            break;
        }
        out.push(b);
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// `hu_textline_t` / `hu_itext_t`: an editable text line with a left margin
/// that backspace will not cross (`lm` is 0 for chat/input buffers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputText {
    pub line: [u8; HU_MAXLINELENGTH + 1],
    pub len: usize,
    pub lm: usize,
}

impl Default for InputText {
    fn default() -> Self {
        Self::new()
    }
}

impl InputText {
    pub fn new() -> Self {
        Self {
            line: [0; HU_MAXLINELENGTH + 1],
            len: 0,
            lm: 0,
        }
    }

    pub fn clear(&mut self) {
        self.line = [0; HU_MAXLINELENGTH + 1];
        self.len = 0;
    }

    /// `HUlib_resetIText`: clear text and reset left margin.
    pub fn reset(&mut self) {
        self.lm = 0;
        self.clear();
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.line[..self.len]
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// `HUlib_addCharToTextLine`: returns false when the 80-char line is full.
    pub fn add_char(&mut self, ch: u8) -> bool {
        if self.len == HU_MAXLINELENGTH {
            return false;
        }
        self.line[self.len] = ch;
        self.len += 1;
        self.line[self.len] = 0;
        true
    }

    /// `HUlib_delCharFromTextLine`: returns false when already empty.
    pub fn del_char(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        self.line[self.len] = 0;
        true
    }

    /// `HUlib_delCharFromIText`: honors the left margin.
    pub fn del_char_from_input(&mut self) -> bool {
        if self.len != self.lm {
            self.del_char()
        } else {
            false
        }
    }

    /// `HUlib_addPrefixToIText`.
    pub fn add_prefix(&mut self, prefix: &str) {
        for &b in prefix.as_bytes() {
            let _ = self.add_char(b);
        }
        self.lm = self.len;
    }

    /// `HUlib_keyInIText`: printable Doom font range (`' '`..=`'_'`) appends
    /// (up to 80), backspace deletes within the margin, Enter is eaten
    /// without changing the buffer, and everything else (including Escape)
    /// returns false.
    pub fn key_in(&mut self, ch: u8) -> bool {
        if (b' '..=b'_').contains(&ch) {
            let _ = self.add_char(ch);
        } else if ch == KEY_BACKSPACE {
            self.del_char_from_input();
        } else if ch != KEY_ENTER {
            return false;
        }
        true
    }
}

/// `chatchars[QUEUESIZE]` ring buffer (`HU_queueChatChar`/`HU_dequeueChatChar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatQueue {
    pub chars: [u8; QUEUESIZE],
    pub head: usize,
    pub tail: usize,
}

impl Default for ChatQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatQueue {
    pub fn new() -> Self {
        Self {
            chars: [0; QUEUESIZE],
            head: 0,
            tail: 0,
        }
    }

    fn is_full(&self) -> bool {
        ((self.head + 1) & (QUEUESIZE - 1)) == self.tail
    }

    /// Returns false when full (one slot is reserved to distinguish full).
    pub fn push(&mut self, c: u8) -> bool {
        if self.is_full() {
            return false;
        }
        self.chars[self.head] = c;
        self.head = (self.head + 1) & (QUEUESIZE - 1);
        true
    }

    /// Returns 0 when empty.
    pub fn pop(&mut self) -> u8 {
        if self.head != self.tail {
            let c = self.chars[self.tail];
            self.tail = (self.tail + 1) & (QUEUESIZE - 1);
            c
        } else {
            0
        }
    }

    pub fn len(&self) -> usize {
        (self.head.wrapping_sub(self.tail)) & (QUEUESIZE - 1)
    }

    pub fn is_empty(&self) -> bool {
        self.head == self.tail
    }
}

/// A complete incoming chat line accepted by `HU_Ticker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedChat {
    pub player: usize,
    /// Raw player input line (without the `"Green: "` prefix).
    pub text: String,
    /// `hu_stext_t` display line with prefix, capped at 80 bytes.
    pub line: String,
}

/// Global `hu_stuff.c` chat widget state.
#[derive(Debug, Clone)]
pub struct ChatState {
    pub macros: [String; 10],
    /// Per-player destination byte received over the network (`chat_dest`).
    pub chat_dest: [u8; MAXPLAYERS],
    /// Per-player remote input buffers (`w_inputbuffer`).
    pub input_buffers: [InputText; MAXPLAYERS],
    pub chat_on: bool,
    /// Local chat input line (`w_chat`).
    pub buffer: InputText,
    pub lastmessage: String,
    pub num_nobrainers: i32,
    pub queue: ChatQueue,
    /// Modifier state tracked from Doom key events.
    pub shift_down: bool,
    pub alt_down: bool,
}

impl Default for ChatState {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatState {
    pub fn new() -> Self {
        Self {
            macros: std::array::from_fn(|i| CHAT_MACROS[i].to_string()),
            chat_dest: [0; MAXPLAYERS],
            input_buffers: std::array::from_fn(|_| InputText::new()),
            chat_on: false,
            buffer: InputText::new(),
            lastmessage: String::new(),
            num_nobrainers: 0,
            queue: ChatQueue::new(),
            shift_down: false,
            alt_down: false,
        }
    }

    /// `HU_Start` widget reset (level start): closes chat and clears the
    /// local/remote input lines.  The queue and `num_nobrainers` persist.
    pub fn reset_for_level(&mut self) {
        self.chat_on = false;
        self.buffer.reset();
        for input in &mut self.input_buffers {
            input.reset();
        }
    }

    pub fn set_macros<T: Into<String>>(&mut self, macros: [T; 10]) {
        self.macros = macros.map(Into::into);
    }

    pub fn set_macro(&mut self, index: usize, text: impl Into<String>) {
        if let Some(slot) = self.macros.get_mut(index) {
            *slot = text.into();
        }
    }

    pub fn macros(&self) -> &[String; 10] {
        &self.macros
    }

    pub fn is_open(&self) -> bool {
        self.chat_on
    }

    /// `HU_queueChatChar`: returns false on overflow (caller shows
    /// `HUSTR_MSGU`).
    pub fn queue_char(&mut self, c: u8) -> bool {
        self.queue.push(c)
    }

    /// `HU_dequeueChatChar`.
    pub fn dequeue_char(&mut self) -> u8 {
        self.queue.pop()
    }

    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    pub fn input_text(&self) -> &str {
        self.buffer.text()
    }

    /// Process one `players[player].cmd.chatchar` byte from `HU_Ticker`.
    /// Destination bytes (`<= HU_BROADCAST`) update `chat_dest[player]`;
    /// printable/backspace/Enter bytes feed that player's remote input
    /// buffer.  Enter always resets the buffer and returns a message only
    /// when the buffer is non-empty and addressed to broadcast or this
    /// console player.
    pub fn process_remote_char(
        &mut self,
        player: usize,
        console: usize,
        c: u8,
    ) -> Option<ReceivedChat> {
        if player >= MAXPLAYERS {
            return None;
        }
        if c <= HU_BROADCAST {
            self.chat_dest[player] = c;
            return None;
        }
        let ch = if c.is_ascii_lowercase() {
            shiftxform_char(c)
        } else {
            c
        };
        let buffer = &mut self.input_buffers[player];
        let rc = buffer.key_in(ch);
        if rc && ch == KEY_ENTER {
            let ok = !buffer.is_empty()
                && (self.chat_dest[player] == console as u8 + 1
                    || self.chat_dest[player] == HU_BROADCAST);
            let received = if ok {
                Some(ReceivedChat {
                    player,
                    text: buffer.text().to_string(),
                    line: stext_line(Some(CHAT_PLAYER_NAMES[player]), buffer.text()),
                })
            } else {
                None
            };
            buffer.reset();
            return received;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn itext_editing_limits_and_key_semantics() {
        let mut it = InputText::new();
        assert!(!it.key_in(KEY_ESCAPE));
        assert!(it.key_in(KEY_ENTER));
        assert!(it.is_empty());
        assert!(it.key_in(KEY_BACKSPACE)); // backspace is eaten even when empty
        assert!(it.is_empty());
        assert!(it.key_in(b' '));
        assert!(it.key_in(b'_'));
        assert!(it.key_in(b'!'));
        assert!(!it.key_in(b'a'));
        assert!(!it.key_in(b'~'));
        assert_eq!(it.text(), " _!");
        assert!(it.key_in(KEY_BACKSPACE));
        assert_eq!(it.text(), " _");
        for _ in 0..200 {
            assert!(it.key_in(b'X'));
        }
        assert_eq!(it.len(), HU_MAXLINELENGTH);
        assert_eq!(it.text().len(), 80);
        assert!(it.key_in(KEY_ENTER)); // eaten even when full
        assert_eq!(it.len(), 80);
        assert!(it.key_in(KEY_BACKSPACE));
        assert_eq!(it.len(), 79);

        // Left margin is protected from backspace.
        let mut pref = InputText::new();
        pref.add_prefix("Green: ");
        assert_eq!(pref.len, 7);
        pref.key_in(b'A');
        pref.key_in(KEY_BACKSPACE);
        assert_eq!(pref.text(), "Green: ");
        pref.key_in(KEY_BACKSPACE);
        assert_eq!(pref.text(), "Green: ");
        assert!(pref.del_char()); // raw textline delete ignores margin
        assert_eq!(pref.text(), "Green:");
    }

    #[test]
    fn english_shiftxform_matches_c_table() {
        assert_eq!(ENGLISH_SHIFTXFORM.len(), 128);
        assert_eq!(shifted_char(b'a', false), b'A');
        assert_eq!(shifted_char(b'z', true), b'Z');
        assert_eq!(shifted_char(b'A', true), b'A');
        assert_eq!(shifted_char(b'1', true), b'!');
        assert_eq!(shifted_char(b'2', true), b'@');
        assert_eq!(shifted_char(b'-', true), b'_');
        assert_eq!(shifted_char(b'=', true), b'+');
        assert_eq!(shifted_char(b'-', false), b'-');
        assert_eq!(shifted_char(b';', true), b':');
        assert_eq!(shifted_char(b'\'', true), b'"');
        assert_eq!(shifted_char(b'\\', true), b'!');
        assert_eq!(shifted_char(b'`', false), b'`');
        assert_eq!(shifted_char(b'`', true), b'\'');
        assert_eq!(shifted_char(b'~', true), b'~');
        assert_eq!(shiftxform_char(127), 127);
        assert_eq!(shiftxform_char(200), 200);
    }

    #[test]
    fn queue_ring_capacity_wraparound_and_overflow() {
        let mut q = ChatQueue::new();
        assert_eq!(q.len(), 0);
        assert_eq!(q.pop(), 0);
        for i in 0..127u32 {
            assert!(q.push((i & 0x7f) as u8));
        }
        assert_eq!(q.len(), 127);
        assert!(!q.push(b'X'));
        // Pop two, then push two: wraps around end of ring.
        assert_eq!(q.pop(), 0);
        assert_eq!(q.pop(), 1);
        assert!(q.push(b'A'));
        assert!(q.push(b'B'));
        for i in 2..127u32 {
            assert_eq!(q.pop(), (i & 0x7f) as u8);
        }
        assert_eq!(q.pop(), b'A');
        assert_eq!(q.pop(), b'B');
        assert_eq!(q.pop(), 0);
        assert!(q.is_empty());
    }

    #[test]
    fn defaults_strings_macros_and_talk_to_self_thresholds() {
        let chat = ChatState::new();
        assert_eq!(chat.macros[0], "No");
        assert_eq!(chat.macros[1], "I'm ready to kick butt!");
        assert_eq!(chat.macros[2], "I'm OK.");
        assert_eq!(chat.macros[3], "I'm not looking too good!");
        assert_eq!(chat.macros[4], "Help!");
        assert_eq!(chat.macros[5], "You suck!");
        assert_eq!(chat.macros[6], "Next time, scumbag...");
        assert_eq!(chat.macros[7], "Come here!");
        assert_eq!(chat.macros[8], "I'll take care of it.");
        assert_eq!(chat.macros[9], "Yes");
        assert_eq!(CHAT_PLAYER_NAMES[0], "Green: ");
        assert_eq!(CHAT_PLAYER_NAMES[1], "Indigo: ");
        assert_eq!(CHAT_PLAYER_NAMES[2], "Brown: ");
        assert_eq!(CHAT_PLAYER_NAMES[3], "Red: ");
        assert_eq!(HUSTR_MSGU, "[Message unsent]");
        assert_eq!(talk_to_self_message(1), TALK_TO_SELF_MESSAGES[0]);
        assert_eq!(talk_to_self_message(2), TALK_TO_SELF_MESSAGES[0]);
        assert_eq!(talk_to_self_message(3), TALK_TO_SELF_MESSAGES[1]);
        assert_eq!(talk_to_self_message(5), TALK_TO_SELF_MESSAGES[1]);
        assert_eq!(talk_to_self_message(6), TALK_TO_SELF_MESSAGES[2]);
        assert_eq!(talk_to_self_message(8), TALK_TO_SELF_MESSAGES[2]);
        assert_eq!(talk_to_self_message(9), TALK_TO_SELF_MESSAGES[3]);
        assert_eq!(talk_to_self_message(31), TALK_TO_SELF_MESSAGES[3]);
        assert_eq!(talk_to_self_message(32), TALK_TO_SELF_MESSAGES[4]);
        assert_eq!(talk_to_self_message(99), TALK_TO_SELF_MESSAGES[4]);
        assert_eq!(stext_line(Some("Green: "), "HI").len(), 9);
        let long = stext_line(Some("Indigo: "), &"W".repeat(80));
        assert_eq!(long.len(), HU_MAXLINELENGTH);
    }

    #[test]
    fn remote_char_assembly_destinations_and_reset() {
        let mut chat = ChatState::new();
        // Destination byte (broadcast).
        assert_eq!(chat.process_remote_char(1, 0, 5), None);
        assert_eq!(chat.chat_dest[1], 5);
        assert_eq!(chat.process_remote_char(1, 0, b'h'), None);
        assert_eq!(chat.process_remote_char(1, 0, b'i'), None);
        assert_eq!(chat.input_buffers[1].text(), "HI");
        // Backspace deletes.
        assert_eq!(chat.process_remote_char(1, 0, 127), None);
        assert_eq!(chat.input_buffers[1].text(), "H");
        assert_eq!(chat.process_remote_char(1, 0, b'!'), None);
        let msg = chat.process_remote_char(1, 0, 13).expect("broadcast msg");
        assert_eq!(msg.player, 1);
        assert_eq!(msg.text, "H!");
        assert_eq!(msg.line, "Indigo: H!");
        assert!(chat.input_buffers[1].is_empty());

        // Private message to console player 1 (dest 2), sent by player 2.
        assert_eq!(chat.process_remote_char(2, 1, 2), None);
        for c in b"ok" {
            assert_eq!(chat.process_remote_char(2, 1, *c), None);
        }
        let private = chat.process_remote_char(2, 1, 13).expect("private msg");
        assert_eq!(private.line, "Brown: OK");

        // Addressed elsewhere: consumed but not returned.
        assert_eq!(chat.process_remote_char(2, 0, 3), None);
        assert_eq!(chat.process_remote_char(2, 0, b'x'), None);
        assert_eq!(chat.process_remote_char(2, 0, 13), None);
        assert!(chat.input_buffers[2].is_empty());

        // Empty Enter clears buffer without producing a message.
        assert_eq!(chat.process_remote_char(1, 0, 5), None);
        assert_eq!(chat.process_remote_char(1, 0, 13), None);

        // Bytes > '_' are not eaten and don't modify the buffer.
        assert_eq!(chat.process_remote_char(1, 0, b'~'), None);
        assert!(chat.input_buffers[1].is_empty());
    }
}
