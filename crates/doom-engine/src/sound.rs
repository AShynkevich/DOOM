// SPDX-License-Identifier: GPL-2.0-only

//! Sound effect bank, sndserv mixer, and `s_sound.c` logical channel layer.
//!
//! The canonical mixer is a faithful safe-Rust port of the original
//! `sndserv/soundsrv.c` + `wadread.c` math (512 stereo frames per block at
//! 11025 Hz, 8 mixer channels). `SoundSystem` ports `s_sound.c`'s logical
//! channels and parameter/RNG rules; it emits [`SoundCommand`]s for the
//! platform audio backend without depending on OS APIs.

use std::fmt;
use std::sync::Arc;

use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_mul};
use doom_core::rng::RandomState;
use doom_core::sounds::{
    NUMSFX, SFX_INFO, SFX_ITEMUP, SFX_PISTOL, SFX_SAWFUL, SFX_SAWHIT, SFX_SAWIDL, SFX_SAWUP,
    SFX_STNMOV, SFX_TINK, SfxId,
};
use doom_core::tables::{ANGLETOFINESHIFT, FINESINE};
use doom_core::wad::WadDirectory;

use crate::ids::{MobjId, SectorId};
use crate::maputl::point_to_angle2;

pub const SAMPLE_RATE: u32 = 11_025;
pub const SAMPLE_COUNT: usize = 512;
pub const MIX_CHANNELS: usize = 8;
pub const MAX_VOLUME: i32 = 127;
pub const NORM_PITCH: i32 = 128;
pub const NORM_PRIORITY: i32 = 64;
pub const NORM_SEP: i32 = 128;
pub const DEFAULT_CHANNELS: usize = 3;

/// Fixed-point clipping distance (`S_CLIPPING_DIST`, 1200 map units).
pub const S_CLIPPING_DIST: Fixed = 1200 * FRACUNIT;
/// Fixed-point close distance (`S_CLOSE_DIST`, 160 map units in s_sound.c).
pub const S_CLOSE_DIST: Fixed = 160 * FRACUNIT;
/// `S_ATTENUATOR` = (1200 - 160) = 1040 map-unit steps.
pub const S_ATTENUATOR: i32 = 1040;
const STEREO_SWING: Fixed = 96 * FRACUNIT;

/// Exact sndserv `steptable[256]` derived from
/// `(int)(pow(2.0, (pitch - 128) / 64.0) * 65536.0)` on the 32-bit C oracle.
pub static STEP_TABLE: [u32; 256] = [
    16384, 16562, 16742, 16925, 17109, 17295, 17484, 17674, 17866, 18061, 18258, 18456, 18657,
    18861, 19066, 19274, 19483, 19696, 19910, 20127, 20346, 20568, 20792, 21018, 21247, 21478,
    21712, 21949, 22188, 22429, 22673, 22920, 23170, 23422, 23677, 23935, 24196, 24459, 24726,
    24995, 25267, 25542, 25820, 26102, 26386, 26673, 26964, 27257, 27554, 27854, 28157, 28464,
    28774, 29087, 29404, 29724, 30048, 30375, 30706, 31040, 31378, 31720, 32065, 32415, 32768,
    33124, 33485, 33850, 34218, 34591, 34968, 35348, 35733, 36122, 36516, 36913, 37315, 37722,
    38132, 38548, 38967, 39392, 39821, 40254, 40693, 41136, 41584, 42037, 42494, 42957, 43425,
    43898, 44376, 44859, 45347, 45841, 46340, 46845, 47355, 47871, 48392, 48919, 49452, 49990,
    50535, 51085, 51641, 52204, 52772, 53347, 53928, 54515, 55108, 55709, 56315, 56928, 57548,
    58175, 58809, 59449, 60096, 60751, 61412, 62081, 62757, 63440, 64131, 64830, 65536, 66249,
    66971, 67700, 68437, 69182, 69936, 70697, 71467, 72245, 73032, 73827, 74631, 75444, 76265,
    77096, 77935, 78784, 79642, 80509, 81386, 82272, 83168, 84074, 84989, 85915, 86850, 87796,
    88752, 89718, 90695, 91683, 92681, 93691, 94711, 95742, 96785, 97839, 98904, 99981, 101070,
    102170, 103283, 104408, 105545, 106694, 107856, 109030, 110217, 111418, 112631, 113857, 115097,
    116351, 117618, 118898, 120193, 121502, 122825, 124162, 125514, 126881, 128263, 129660, 131072,
    132499, 133942, 135400, 136875, 138365, 139872, 141395, 142935, 144491, 146064, 147655, 149263,
    150888, 152531, 154192, 155871, 157569, 159284, 161019, 162772, 164545, 166337, 168148, 169979,
    171830, 173701, 175592, 177504, 179437, 181391, 183367, 185363, 187382, 189422, 191485, 193570,
    195678, 197809, 199963, 202140, 204341, 206566, 208816, 211090, 213388, 215712, 218061, 220435,
    222836, 225262, 227715, 230195, 232702, 235236, 237797, 240387, 243004, 245650, 248325, 251029,
    253763, 256526, 259320,
];

/// Interleaved stereo i16 count for one mixer block.
pub const BLOCK_SAMPLES: usize = SAMPLE_COUNT * 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundError {
    InvalidVolume(i32),
    InvalidSeparation(i32),
    InvalidChannel(i32),
}

impl fmt::Display for SoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVolume(v) => write!(f, "volume {v} out of range 0..127"),
            Self::InvalidSeparation(v) => write!(f, "separation {v} out of range 0..255"),
            Self::InvalidChannel(v) => write!(f, "sound channel {v} out of range"),
        }
    }
}

impl std::error::Error for SoundError {}

/// Identity of a sound origin (`mobj_t*` or `&sector->soundorg` in C).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundOrigin {
    Mobj(MobjId),
    Sector(SectorId),
    /// C `buttonlist[i].soundorg` pointer quirks in `p_spec.c`:
    /// expiry plays with `&buttonlist[i].soundorg` reinterpreted as a mobj,
    /// reading the next slot's `btexture`/`btimer` as x/y.
    ButtonExpiry(usize),
}

/// Listener position/angle needed by `S_AdjustSoundParams`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundListener {
    pub origin: SoundOrigin,
    pub x: Fixed,
    pub y: Fixed,
    pub angle: u32,
}

/// Source coordinates for a distant sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundPoint {
    pub x: Fixed,
    pub y: Fixed,
}

/// Commands emitted by the engine sound layer and consumed by the audio
/// backend (which owns a `SoundMixer` on the audio thread).
#[derive(Debug, Clone)]
pub enum SoundCommand {
    Start {
        sfx_id: SfxId,
        data: Arc<[u8]>,
        volume: i32,
        separation: i32,
        pitch: i32,
    },
}

/// Loaded/padded sound effect clips keyed by `SfxId` (`DS*` lumps).
#[derive(Debug, Clone)]
pub struct SoundBank {
    clips: Vec<Option<Arc<[u8]>>>,
}

impl Default for SoundBank {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundBank {
    pub fn new() -> Self {
        Self {
            clips: vec![None; NUMSFX],
        }
    }

    /// Apply the C `getsfx` padding rules: skip the 8-byte Doom sound header,
    /// round the sample count up to a multiple of 512, and pad with `128`.
    pub fn pad_lump(data: &[u8]) -> Arc<[u8]> {
        let sample_bytes = data.len().saturating_sub(8);
        let padded = sample_bytes.div_ceil(SAMPLE_COUNT) * SAMPLE_COUNT;
        if padded == 0 {
            return Arc::from([]);
        }
        let mut out = vec![128u8; padded];
        let copy = sample_bytes.min(padded);
        let start = 8.min(data.len());
        out[..copy].copy_from_slice(&data[start..start + copy]);
        Arc::from(out)
    }

    fn load_clip_from_wad(wad: &WadDirectory, sfx_id: usize) -> Option<Arc<[u8]>> {
        let target = SFX_INFO.get(sfx_id)?.link.unwrap_or(sfx_id);
        let info = SFX_INFO.get(target)?;
        let lump_name = format!("ds{}", info.name);
        let data = wad
            .read_lump_by_name(&lump_name)
            .ok()
            .or_else(|| wad.read_lump_by_name("dspistol").ok())?;
        Some(Self::pad_lump(data))
    }

    /// Lazily load (and cache) a sound clip, following `SfxInfo::link` aliases.
    /// Missing `DS*` lumps fall back to `dspistol` like `i_sound.c:getsfx`.
    pub fn ensure_loaded(&mut self, wad: &WadDirectory, sfx_id: usize) -> Option<Arc<[u8]>> {
        if sfx_id == 0 || sfx_id >= NUMSFX {
            return None;
        }
        if let Some(clip) = self.clips.get(sfx_id).and_then(|c| c.clone()) {
            return Some(clip);
        }
        let target = SFX_INFO[sfx_id].link.unwrap_or(sfx_id);
        if let Some(clip) = self.clips.get(target).and_then(|c| c.clone()) {
            self.clips[sfx_id] = Some(clip.clone());
            return Some(clip);
        }
        let clip = Self::load_clip_from_wad(wad, sfx_id)?;
        self.clips[target] = Some(clip.clone());
        self.clips[sfx_id] = Some(clip.clone());
        Some(clip)
    }

    /// Insert already-padded clip data (used by synthetic/golden tests).
    pub fn insert_clip(&mut self, sfx_id: SfxId, data: Arc<[u8]>) {
        if sfx_id < self.clips.len() {
            self.clips[sfx_id] = Some(data);
        }
    }

    pub fn get(&self, sfx_id: SfxId) -> Option<&Arc<[u8]>> {
        self.clips.get(sfx_id).and_then(|c| c.as_ref())
    }
}

#[derive(Debug, Clone, Default)]
struct MixerChannel {
    data: Option<Arc<[u8]>>,
    pos: usize,
    step: u32,
    remainder: u32,
    start: i32,
    handle: i32,
    id: usize,
    left_level: i32,
    right_level: i32,
}

impl MixerChannel {
    fn clear(&mut self) {
        self.data = None;
        self.pos = 0;
        self.remainder = 0;
        self.start = 0;
        self.handle = 0;
        self.id = 0;
        self.left_level = 0;
        self.right_level = 0;
    }
}

/// Safe Rust port of `sndserv/soundsrv.c`'s 8-channel mixer.
#[derive(Debug, Clone)]
pub struct SoundMixer {
    channels: [MixerChannel; MIX_CHANNELS],
    /// Number of 512-sample blocks already mixed (C `mytime`).
    mytime: i32,
    handlenums: u16,
}

impl Default for SoundMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundMixer {
    pub fn new() -> Self {
        Self {
            channels: std::array::from_fn(|_| MixerChannel::default()),
            mytime: 0,
            handlenums: 0,
        }
    }

    pub fn mytime(&self) -> i32 {
        self.mytime
    }

    pub fn active_channels(&self) -> usize {
        self.channels.iter().filter(|c| c.data.is_some()).count()
    }

    pub fn reset(&mut self) {
        for ch in &mut self.channels {
            ch.clear();
        }
        self.mytime = 0;
        self.handlenums = 0;
    }

    #[inline]
    fn vol_lookup(level: i32, sample: u8) -> i32 {
        // (i * (j - 128) * 256) / 127, with signed truncation toward zero.
        (level * (i32::from(sample) - 128) * 256) / 127
    }

    fn pan_levels(volume: i32, separation: i32) -> Result<(i32, i32), SoundError> {
        if !(0..=MAX_VOLUME).contains(&volume) {
            return Err(SoundError::InvalidVolume(volume));
        }
        if !(0..=255).contains(&separation) {
            return Err(SoundError::InvalidSeparation(separation));
        }
        // C: seperation += 1; leftvol = volume - volume*sep*sep / (256*256);
        //    seperation -= 257; rightvol = volume - volume*sep*sep / (256*256).
        let sep = separation + 1;
        let left = volume - (volume * sep * sep) / (256 * 256);
        let right_sep = sep - 257;
        let right = volume - (volume * right_sep * right_sep) / (256 * 256);
        if !(0..=MAX_VOLUME).contains(&left) {
            return Err(SoundError::InvalidVolume(left));
        }
        if !(0..=MAX_VOLUME).contains(&right) {
            return Err(SoundError::InvalidVolume(right));
        }
        Ok((left, right))
    }

    /// Start a sound with a precomputed step value (C `addsfx(sfxid, volume,
    /// step, separation)`), using the next mixer block's timestamp.
    pub fn start_sound_with_step(
        &mut self,
        id: SfxId,
        data: Arc<[u8]>,
        volume: i32,
        step: u32,
        separation: i32,
    ) -> Result<i32, SoundError> {
        let (left_level, right_level) = Self::pan_levels(volume, separation)?;
        let next_time = self.mytime + 1;

        // Play these effects only one at a time (chainsaw, moving doors,
        // pistol).
        if matches!(
            id,
            SFX_SAWUP | SFX_SAWIDL | SFX_SAWFUL | SFX_SAWHIT | SFX_STNMOV | SFX_PISTOL
        ) {
            for ch in &mut self.channels {
                if ch.data.is_some() && ch.id == id {
                    ch.clear();
                    break;
                }
            }
        }

        let mut oldest = next_time;
        let mut oldest_num = 0usize;
        let mut i = 0usize;
        while i < MIX_CHANNELS && self.channels[i].data.is_some() {
            if self.channels[i].start < oldest {
                oldest = self.channels[i].start;
                oldest_num = i;
            }
            i += 1;
        }
        let slot = if i == MIX_CHANNELS { oldest_num } else { i };

        if self.handlenums == 0 {
            self.handlenums = 100;
        }
        let handle = i32::from(self.handlenums);
        self.handlenums = self.handlenums.wrapping_add(1);

        let ch = &mut self.channels[slot];
        if data.is_empty() {
            ch.clear();
        } else {
            ch.data = Some(data);
            ch.pos = 0;
            ch.step = step;
            ch.remainder = 0;
            ch.start = next_time;
            ch.handle = handle;
            ch.id = id;
            ch.left_level = left_level;
            ch.right_level = right_level;
        }
        Ok(handle)
    }

    /// Start a sound using a pitch index 0..255 (`I_StartSound`/protocol).
    pub fn start_sound(
        &mut self,
        id: SfxId,
        data: Arc<[u8]>,
        volume: i32,
        separation: i32,
        pitch: i32,
    ) -> Result<i32, SoundError> {
        let pitch = pitch.clamp(0, 255) as usize;
        self.start_sound_with_step(id, data, volume, STEP_TABLE[pitch], separation)
    }

    /// Apply a sound command from the simulation/UI thread.
    pub fn apply_command(&mut self, cmd: SoundCommand) {
        match cmd {
            SoundCommand::Start {
                sfx_id,
                data,
                volume,
                separation,
                pitch,
            } => {
                let _ = self.start_sound(sfx_id, data, volume, separation, pitch);
            }
        }
    }

    /// Update an active channel's volume/pan/pitch by handle (local
    /// `I_UpdateSoundParams` equivalent; sndserv's wire protocol had no such
    /// command, but the API is provided for completeness).
    pub fn update_params(
        &mut self,
        handle: i32,
        volume: i32,
        separation: i32,
        pitch: i32,
    ) -> Result<(), SoundError> {
        let (left_level, right_level) = Self::pan_levels(volume, separation)?;
        let step = STEP_TABLE[pitch.clamp(0, 255) as usize];
        let Some(ch) = self
            .channels
            .iter_mut()
            .find(|c| c.data.is_some() && c.handle == handle)
        else {
            return Ok(());
        };
        ch.left_level = left_level;
        ch.right_level = right_level;
        ch.step = step;
        Ok(())
    }

    /// Render one 512-frame stereo block (interleaved L,R i16).
    pub fn mix_block(&mut self, out: &mut [i16; BLOCK_SAMPLES]) {
        for frame in 0..SAMPLE_COUNT {
            let mut dl = 0i32;
            let mut dr = 0i32;
            for ch in &mut self.channels {
                let sample = if let Some(data) = ch.data.as_ref() {
                    data[ch.pos]
                } else {
                    continue;
                };
                dl += Self::vol_lookup(ch.left_level, sample);
                dr += Self::vol_lookup(ch.right_level, sample);
                ch.remainder = ch.remainder.wrapping_add(ch.step);
                ch.pos += (ch.remainder >> 16) as usize;
                ch.remainder &= 65535;
                let end = ch.data.as_ref().map_or(0, |d| d.len());
                if ch.pos >= end {
                    ch.clear();
                }
            }
            out[frame * 2] = dl.clamp(-0x8000, 0x7fff) as i16;
            out[frame * 2 + 1] = dr.clamp(-0x8000, 0x7fff) as i16;
        }
        self.mytime = self.mytime.wrapping_add(1);
    }

    /// Render a single interleaved stereo frame while preserving block
    /// boundaries. `block_buf`/`block_pos` hold leftover samples from the
    /// previous block.
    pub fn next_frame(
        &mut self,
        block_buf: &mut [i16; BLOCK_SAMPLES],
        block_pos: &mut usize,
    ) -> (i16, i16) {
        if *block_pos == 0 || *block_pos >= BLOCK_SAMPLES {
            self.mix_block(block_buf);
            *block_pos = 0;
        }
        let l = block_buf[*block_pos];
        let r = block_buf[*block_pos + 1];
        *block_pos += 2;
        (l, r)
    }

    pub fn is_handle_active(&self, handle: i32) -> bool {
        self.channels
            .iter()
            .any(|c| c.data.is_some() && c.handle == handle)
    }
}

/// Result of `S_AdjustSoundParams`: adjusted volume and stereo separation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdjustedSound {
    pub volume: i32,
    pub separation: i32,
}

/// Faithful port of `S_AdjustSoundParams`. Returns `None` when clipped out.
pub fn adjust_sound_params(
    listener: SoundListener,
    source: SoundPoint,
    map_number: i32,
    sfx_volume: i32,
) -> Option<AdjustedSound> {
    let adx = listener.x.wrapping_sub(source.x).wrapping_abs();
    let ady = listener.y.wrapping_sub(source.y).wrapping_abs();
    let min_axis = adx.min(ady);
    let approx_dist = adx.wrapping_add(ady).wrapping_sub(min_axis >> 1);
    if map_number != 8 && approx_dist > S_CLIPPING_DIST {
        return None;
    }

    let mut angle = point_to_angle2(listener.x, listener.y, source.x, source.y);
    if angle > listener.angle {
        angle = angle.wrapping_sub(listener.angle);
    } else {
        angle = angle.wrapping_add(0xffff_ffffu32.wrapping_sub(listener.angle));
    }
    let fine = (angle >> ANGLETOFINESHIFT) as usize;
    let separation = 128 - (fixed_mul(STEREO_SWING, FINESINE[fine]) >> FRACBITS);

    let volume = if approx_dist < S_CLOSE_DIST {
        sfx_volume
    } else if map_number == 8 {
        let dist = approx_dist.min(S_CLIPPING_DIST);
        let factor = (S_CLIPPING_DIST - dist) >> FRACBITS;
        15 + ((sfx_volume - 15) * factor) / S_ATTENUATOR
    } else {
        let factor = (S_CLIPPING_DIST - approx_dist) >> FRACBITS;
        (sfx_volume * factor) / S_ATTENUATOR
    };
    if volume > 0 {
        Some(AdjustedSound { volume, separation })
    } else {
        None
    }
}

/// Map name (e.g. `E1M8`, `MAP08`) to its numeric map index.
pub fn map_number_from_name(name: &str) -> i32 {
    let upper = name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("MAP") {
        return rest.parse::<i32>().unwrap_or(1);
    }
    upper
        .rsplit_once('M')
        .and_then(|(_, map)| map.parse::<i32>().ok())
        .unwrap_or(1)
}

#[derive(Debug, Clone, Copy, Default)]
struct LogicalChannel {
    sfx: Option<SfxId>,
    origin: Option<SoundOrigin>,
    handle: i32,
}

/// Port of `s_sound.c`'s logical channel/priority/pitch layer plus a bank of
/// lazily loaded sound clips. Commands are queued in `pending_commands` for
/// the platform audio mixer/backend.
#[derive(Debug, Clone)]
pub struct SoundSystem {
    pub bank: SoundBank,
    pub sfx_volume: i32,
    pub music_volume: i32,
    pub num_channels: usize,
    pub gametic: i32,
    pub mus_paused: bool,
    pub mus_playing: Option<usize>,
    pub map_number: i32,
    channels: Vec<LogicalChannel>,
    pending_commands: Vec<SoundCommand>,
}

impl Default for SoundSystem {
    fn default() -> Self {
        Self::new(DEFAULT_CHANNELS)
    }
}

impl SoundSystem {
    pub fn new(num_channels: usize) -> Self {
        let num_channels = num_channels.clamp(1, MIX_CHANNELS);
        Self {
            bank: SoundBank::new(),
            sfx_volume: 8,
            music_volume: 8,
            num_channels,
            gametic: 0,
            mus_paused: false,
            mus_playing: None,
            map_number: 1,
            channels: vec![LogicalChannel::default(); num_channels],
            pending_commands: Vec::new(),
        }
    }

    pub fn set_num_channels(&mut self, num_channels: usize) {
        let num_channels = num_channels.clamp(1, MIX_CHANNELS);
        if num_channels != self.num_channels {
            self.num_channels = num_channels;
            self.channels = vec![LogicalChannel::default(); num_channels];
        }
    }

    pub fn set_sfx_volume(&mut self, volume: i32) -> Result<(), SoundError> {
        if !(0..=MAX_VOLUME).contains(&volume) {
            return Err(SoundError::InvalidVolume(volume));
        }
        self.sfx_volume = volume;
        Ok(())
    }

    pub fn set_music_volume(&mut self, volume: i32) -> Result<(), SoundError> {
        if !(0..=MAX_VOLUME).contains(&volume) {
            return Err(SoundError::InvalidVolume(volume));
        }
        self.music_volume = volume;
        Ok(())
    }

    pub fn take_commands(&mut self) -> Vec<SoundCommand> {
        std::mem::take(&mut self.pending_commands)
    }

    pub fn active_logical_channels(&self) -> usize {
        self.channels.iter().filter(|c| c.sfx.is_some()).count()
    }

    /// `S_Start`: kill all logical channels at level start and start dummy
    /// music state.
    pub fn start_level(&mut self) {
        for i in 0..self.num_channels {
            self.stop_channel(i);
        }
        self.mus_paused = false;
        self.mus_playing = None;
    }

    fn stop_channel(&mut self, cnum: usize) {
        if let Some(ch) = self.channels.get_mut(cnum)
            && ch.sfx.is_some()
        {
            // SNDSERV's wire protocol had no stop command and I_StopSound was
            // a no-op there; the mixer plays the clip out. Only the logical
            // slot is freed here.
            ch.sfx = None;
            ch.origin = None;
            ch.handle = 0;
        }
    }

    /// `S_StopSound(origin)`: stop the first logical channel using `origin`.
    pub fn stop_sound(&mut self, origin: Option<SoundOrigin>) {
        for cnum in 0..self.num_channels {
            if self.channels[cnum].sfx.is_some() && self.channels[cnum].origin == origin {
                self.stop_channel(cnum);
                break;
            }
        }
    }

    fn get_channel(&mut self, origin: Option<SoundOrigin>, sfx_id: SfxId) -> Option<usize> {
        let mut chosen = None;
        for cnum in 0..self.num_channels {
            if self.channels[cnum].sfx.is_none() {
                chosen = Some(cnum);
                break;
            }
            if origin.is_some() && self.channels[cnum].origin == origin {
                self.stop_channel(cnum);
                chosen = Some(cnum);
                break;
            }
        }
        let cnum = match chosen {
            Some(cnum) => cnum,
            None => {
                let priority = SFX_INFO.get(sfx_id)?.priority;
                let mut found = None;
                for (cnum, channel) in self.channels.iter().enumerate() {
                    let existing = channel.sfx?;
                    if SFX_INFO[existing].priority >= priority {
                        found = Some(cnum);
                        break;
                    }
                }
                let cnum = found?;
                self.stop_channel(cnum);
                cnum
            }
        };
        self.channels[cnum].sfx = Some(sfx_id);
        self.channels[cnum].origin = origin;
        Some(cnum)
    }

    /// `I_SoundIsPlaying(handle)` for the SNDSERV build.
    pub fn is_playing(&self, handle: i32) -> bool {
        self.gametic < handle
    }

    /// Port of `S_StartSoundAtVolume`.
    #[allow(clippy::too_many_arguments)]
    pub fn start_sound_at_volume(
        &mut self,
        wad: &WadDirectory,
        rng: &mut RandomState,
        listener: Option<SoundListener>,
        source_point: Option<SoundPoint>,
        origin: Option<SoundOrigin>,
        sfx_id: SfxId,
        mut volume: i32,
    ) {
        let Some(info) = SFX_INFO.get(sfx_id) else {
            return;
        };
        if sfx_id == 0 {
            return;
        }
        let mut pitch;
        if let Some(link) = info.link {
            pitch = info.pitch;
            volume += info.volume;
            if volume < 1 {
                return;
            }
            if volume > self.sfx_volume {
                volume = self.sfx_volume;
            }
            let _ = link;
        } else {
            pitch = NORM_PITCH;
        }

        let mut separation = NORM_SEP;
        if let (Some(orig), Some(lis)) = (origin, listener)
            && orig != lis.origin
        {
            let Some(point) = source_point else {
                return;
            };
            let Some(adjusted) = adjust_sound_params(lis, point, self.map_number, self.sfx_volume)
            else {
                return;
            };
            volume = adjusted.volume;
            separation = adjusted.separation;
            if point.x == lis.x && point.y == lis.y {
                separation = NORM_SEP;
            }
        }

        if (SFX_SAWUP..=SFX_SAWHIT).contains(&sfx_id) {
            pitch += 8 - (rng.m_random() & 15);
            pitch = pitch.clamp(0, 255);
        } else if sfx_id != SFX_ITEMUP && sfx_id != SFX_TINK {
            pitch += 16 - (rng.m_random() & 31);
            pitch = pitch.clamp(0, 255);
        }

        self.stop_sound(origin);
        let Some(cnum) = self.get_channel(origin, sfx_id) else {
            return;
        };
        volume = volume.clamp(0, MAX_VOLUME);
        separation = separation.clamp(0, 255);

        if let Some(data) = self.bank.ensure_loaded(wad, sfx_id) {
            self.pending_commands.push(SoundCommand::Start {
                sfx_id,
                data,
                volume,
                separation,
                pitch,
            });
        }
        self.channels[cnum].handle = sfx_id as i32;
    }

    /// Origins currently assigned to occupied logical channels.
    pub fn active_origins(&self) -> Vec<SoundOrigin> {
        self.channels
            .iter()
            .filter_map(|c| if c.sfx.is_some() { c.origin } else { None })
            .collect()
    }

    /// `S_UpdateSounds`: free logical channels whose SNDSERV handle is no
    /// longer considered playing and drop channels that became inaudible.
    /// Parameter updates are no-ops on the SNDSERV wire protocol (volume/pan/
    /// pitch are baked at start time).
    pub fn update_sounds(&mut self) {
        self.update_sounds_with(None, &[]);
    }

    /// `S_UpdateSounds` with listener/point data for positional audibility
    /// rechecks.
    pub fn update_sounds_with(
        &mut self,
        listener: Option<SoundListener>,
        source_points: &[(SoundOrigin, SoundPoint)],
    ) {
        for cnum in 0..self.num_channels {
            let Some(ch) = self.channels.get(cnum) else {
                continue;
            };
            let Some(sfx_id) = ch.sfx else {
                continue;
            };
            if !self.is_playing(ch.handle) {
                self.stop_channel(cnum);
                continue;
            }
            let Some(info) = SFX_INFO.get(sfx_id) else {
                self.stop_channel(cnum);
                continue;
            };
            if info.link.is_some() {
                let mut volume = self.sfx_volume + info.volume;
                if volume < 1 {
                    self.stop_channel(cnum);
                    continue;
                }
                if volume > self.sfx_volume {
                    volume = self.sfx_volume;
                }
                let _ = volume;
            }
            let Some(origin) = ch.origin else {
                continue;
            };
            if listener.map(|l| l.origin) == Some(origin) {
                // Local/self sound: always audible.
                continue;
            }
            if let Some(listener) = listener
                && let Some((_, point)) = source_points.iter().find(|(orig, _)| *orig == origin)
                && adjust_sound_params(listener, *point, self.map_number, self.sfx_volume).is_none()
            {
                self.stop_channel(cnum);
            }
        }
    }

    pub fn start_music(&mut self, music_id: usize) {
        self.change_music(music_id, false);
    }

    pub fn change_music(&mut self, music_id: usize, _looping: bool) {
        if music_id == 0 || music_id >= doom_core::sounds::NUMMUSIC {
            return;
        }
        if self.mus_playing == Some(music_id) {
            return;
        }
        self.mus_playing = Some(music_id);
        self.mus_paused = false;
    }

    pub fn stop_music(&mut self) {
        self.mus_playing = None;
    }

    pub fn pause_music(&mut self) {
        if self.mus_playing.is_some() {
            self.mus_paused = true;
        }
    }

    pub fn resume_music(&mut self) {
        if self.mus_playing.is_some() {
            self.mus_paused = false;
        }
    }
}

/// Music id played by `S_Start` for a level.
pub fn music_for_level(mode: crate::game::GameMode, map_name: &str) -> usize {
    use doom_core::sounds::{
        MUS_E1M1, MUS_E1M5, MUS_E1M9, MUS_E2M4, MUS_E2M5, MUS_E2M6, MUS_E2M7, MUS_E3M2, MUS_E3M3,
        MUS_E3M4, MUS_RUNNIN, NUMMUSIC,
    };
    let upper = map_name.to_ascii_uppercase();
    let map = map_number_from_name(&upper);
    if mode.is_commercial() {
        return (MUS_RUNNIN + (map - 1).max(0) as usize).min(NUMMUSIC - 1);
    }
    let episode = upper
        .strip_prefix('E')
        .and_then(|rest| rest.chars().next())
        .and_then(|c| c.to_digit(10))
        .unwrap_or(1) as i32;
    if episode < 4 {
        let idx = (episode - 1) * 9 + (map - 1).clamp(0, 8);
        return (MUS_E1M1 + idx as usize).min(NUMMUSIC - 1);
    }
    let spmus = [
        MUS_E3M4, MUS_E3M2, MUS_E3M3, MUS_E1M5, MUS_E2M7, MUS_E2M4, MUS_E2M6, MUS_E2M5, MUS_E1M9,
    ];
    spmus[(map - 1).clamp(0, 8) as usize]
}

impl crate::game::GameState {
    /// Listener pose used by `S_AdjustSoundParams` (console player mobj).
    pub fn sound_listener(&self) -> Option<SoundListener> {
        let cp = self.console_player.min(self.players.len() - 1);
        let mo_id = self.players[cp].mo?;
        let mo = self.mobjs.get(mo_id.index())?;
        Some(SoundListener {
            origin: SoundOrigin::Mobj(mo_id),
            x: mo.x,
            y: mo.y,
            angle: mo.angle,
        })
    }

    fn sound_origin_point(&self, origin: SoundOrigin) -> Option<SoundPoint> {
        match origin {
            SoundOrigin::Mobj(id) => {
                let mo = self.mobjs.get(id.index())?;
                Some(SoundPoint { x: mo.x, y: mo.y })
            }
            SoundOrigin::Sector(id) => {
                let sector = self.level.as_ref()?.sectors.get(id.index())?;
                Some(SoundPoint {
                    x: sector.sound_org.x,
                    y: sector.sound_org.y,
                })
            }
            SoundOrigin::ButtonExpiry(slot) => {
                // 32-bit i386 button_t layout: pointer to soundorg field plus
                // mobj_t x/y offsets (12/16) aliases next slot's btexture and
                // btimer. Inactive next slot reads zeroed memory; slot 15
                // reads adjacent BSS (model as zero).
                if let Some(next) = self
                    .buttons
                    .iter()
                    .find(|button| button.slot == slot.saturating_add(1))
                {
                    Some(SoundPoint {
                        x: next.btexture as Fixed,
                        y: next.timer,
                    })
                } else {
                    Some(SoundPoint { x: 0, y: 0 })
                }
            }
        }
    }

    pub(crate) fn listener_for_state(&self) -> Option<SoundListener> {
        self.sound_listener()
    }

    pub(crate) fn source_point_for_state(&self, origin: SoundOrigin) -> Option<SoundPoint> {
        self.sound_origin_point(origin)
    }

    /// `S_StartSound(origin, sfx_id)` at normal volume.
    pub fn start_sound(&mut self, origin: Option<SoundOrigin>, sfx_id: SfxId) {
        let volume = self.sound.sfx_volume;
        self.start_sound_at_volume(origin, sfx_id, volume);
    }

    /// `S_StartSoundAtVolume(origin, sfx_id, volume)`.
    pub fn start_sound_at_volume(
        &mut self,
        origin: Option<SoundOrigin>,
        sfx_id: SfxId,
        volume: i32,
    ) {
        let listener = self.sound_listener();
        let source_point = origin.and_then(|o| self.sound_origin_point(o));
        let wad = &self.resources.wad;
        self.sound.start_sound_at_volume(
            wad,
            &mut self.rng,
            listener,
            source_point,
            origin,
            sfx_id,
            volume,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_clip(id: usize) -> Arc<[u8]> {
        let raw_len = 2500usize + (id % 4) * 170;
        let padded = raw_len.div_ceil(SAMPLE_COUNT) * SAMPLE_COUNT;
        let mut out = vec![128u8; padded];
        for (i, slot) in out.iter_mut().enumerate().take(raw_len) {
            let v = i
                .wrapping_mul(37)
                .wrapping_add(id.wrapping_mul(53))
                .wrapping_add((i >> 2).wrapping_mul(11))
                .wrapping_add((i.wrapping_mul(i)) >> 5);
            *slot = (v & 0xff) as u8;
        }
        Arc::from(out)
    }

    #[test]
    fn mixer_matches_sndserv_golden_buffers() {
        let mut mixer = SoundMixer::new();
        let commands = [
            (1, SFX_PISTOL, 100, 128, 128),
            (1, 2, 80, 160, 64),
            (1, 20, 120, 96, 200),
            (2, SFX_PISTOL, 90, 128, 128),
            (2, SFX_SAWIDL, 127, 140, 10),
            (3, 3, 70, 128, 128),
            (3, 4, 127, 255, 0),
            (3, 5, 60, 64, 255),
            (3, 6, 100, 192, 128),
            (4, 7, 90, 128, 128),
            (4, 8, 110, 80, 40),
            (9, 20, 127, 128, 128),
            (10, 9, 100, 128, 128),
        ];
        let golden = include_bytes!("../../../tests/golden/audio_mixer.pcm");
        let mut produced = Vec::new();
        for block in 1..=12 {
            for &(b, id, vol, pitch, sep) in &commands {
                if b == block {
                    let data = synthetic_clip(id);
                    mixer
                        .start_sound(id, data, vol, sep, pitch)
                        .expect("valid pan/volume");
                }
            }
            let mut out = [0i16; BLOCK_SAMPLES];
            mixer.mix_block(&mut out);
            for sample in out {
                produced.extend_from_slice(&sample.to_le_bytes());
            }
        }
        assert_eq!(produced.len(), golden.len());
        assert_eq!(
            produced.as_slice(),
            golden.as_slice(),
            "Rust mixer output differs from C sndserv golden buffer"
        );
    }

    #[test]
    fn mixer_singularity_and_oldest_replacement() {
        let data: Arc<[u8]> = Arc::from(vec![200u8; 1024]);
        let mut mixer = SoundMixer::new();
        // Fill all eight slots.
        for i in 0..8 {
            let mut out = [0i16; BLOCK_SAMPLES];
            if i == 0 {
                mixer.mix_block(&mut out);
            }
            mixer
                .start_sound(50 + i, data.clone(), 64, 128, 128)
                .unwrap();
        }
        assert_eq!(mixer.active_channels(), 8);
        let mut out = [0i16; BLOCK_SAMPLES];
        mixer.mix_block(&mut out);
        // Replacing the duplicate pistol clears the first slot then reuses it.
        mixer
            .start_sound(SFX_PISTOL, data.clone(), 64, 128, 128)
            .unwrap();
        mixer
            .start_sound(SFX_PISTOL, data.clone(), 64, 128, 128)
            .unwrap();
        assert_eq!(mixer.active_channels(), 8);
        // The two pistol starts share the newest timestamp, so the oldest
        // still-active channel (slot 1) is replaced by the next sound.
        assert_eq!(mixer.channels[0].id, SFX_PISTOL);
        let before = mixer.channels[1].id;
        mixer.start_sound(99, data, 64, 128, 128).unwrap();
        assert_eq!(mixer.active_channels(), 8);
        assert_ne!(mixer.channels[1].id, before);
        assert!(mixer.channels.iter().any(|c| c.id == 99));
    }

    #[test]
    fn adjust_sound_params_clips_and_attenuates() {
        let listener = SoundListener {
            origin: SoundOrigin::Mobj(MobjId(0)),
            x: 0,
            y: 0,
            angle: 0,
        };
        let near = adjust_sound_params(
            listener,
            SoundPoint {
                x: 100 * FRACUNIT,
                y: 0,
            },
            1,
            127,
        )
        .expect("near audible");
        assert_eq!(near.volume, 127);
        let far = adjust_sound_params(
            listener,
            SoundPoint {
                x: 2000 * FRACUNIT,
                y: 0,
            },
            1,
            127,
        );
        assert!(far.is_none());
        // Map 8 uses the special 15-volume floor formula within clip range.
        let map8 = adjust_sound_params(
            listener,
            SoundPoint {
                x: 800 * FRACUNIT,
                y: 0,
            },
            8,
            127,
        )
        .expect("map8 audible");
        assert!(map8.volume > 15);
    }

    #[test]
    fn sound_pitch_consumes_m_random_like_s_sound_c() {
        let mut status = SoundSystem::new(3);
        let mut rng = RandomState::new();
        // Can't load a WAD here; the RNG call still happens before caching.
        // start_sound_at_volume checks clip after random, so use a missing WAD
        // directory: we just verify random sequence via a public helper path.
        let before = rng.rnd_index();
        // Directly exercising the pitch branch with a valid Sfx id and no
        // mixer/backend still must advance M_Random once.
        // (Empty WAD directory; bank load returns None.)
        let wad = WadDirectory::new();
        let listener = None;
        status.start_sound_at_volume(&wad, &mut rng, listener, None, None, SFX_PISTOL, 8);
        assert_ne!(rng.rnd_index(), before);

        // itemup and tink skip the pitch RNG call.
        let idx = rng.rnd_index();
        status.start_sound_at_volume(&wad, &mut rng, listener, None, None, SFX_ITEMUP, 8);
        assert_eq!(rng.rnd_index(), idx);
        status.start_sound_at_volume(&wad, &mut rng, listener, None, None, SFX_TINK, 8);
        assert_eq!(rng.rnd_index(), idx);
    }

    #[test]
    fn sound_bank_pads_lump_and_handles_links() {
        let lump = [vec![0u8; 8], vec![129u8; 600]].concat();
        let padded = SoundBank::pad_lump(&lump);
        assert_eq!(padded.len(), 1024);
        assert!(padded[..600].iter().all(|&b| b == 129));
        assert!(padded[600..].iter().all(|&b| b == 128));
        // Invalid/zero id never loads.
        let mut bank = SoundBank::new();
        let wad = WadDirectory::new();
        assert!(bank.ensure_loaded(&wad, 0).is_none());
        bank.insert_clip(1, Arc::from(vec![200u8; 512]));
        assert!(bank.get(1).is_some());
    }

    fn find_test_wad() -> Option<WadDirectory> {
        let dir = std::env::var("DOOM_TEST_WADS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("..")
                    .join("testdata")
                    .join("wads")
            });
        let mut wads: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("wad"))
            })
            .collect();
        wads.sort();
        let path = wads.into_iter().next()?;
        let mut wad = WadDirectory::new();
        wad.add_file(path).ok()?;
        Some(wad)
    }

    #[test]
    fn sound_bank_loads_real_ds_lumps_with_padding_and_links() {
        let Some(wad) = find_test_wad() else {
            return;
        };
        let mut bank = SoundBank::new();
        for (id, info) in SFX_INFO.iter().enumerate().skip(1) {
            let clip = bank.ensure_loaded(&wad, id);
            // All Sfx ids load via their DS lump or the dspistol fallback.
            if let Some(clip) = clip {
                assert_eq!(
                    clip.len() % SAMPLE_COUNT,
                    0,
                    "sfx {id} ({}) padded length {} is not block-aligned",
                    info.name,
                    clip.len()
                );
            }
        }
        let pistol = bank.get(SFX_PISTOL).cloned().expect("dspistol present");
        let chgun = bank.get(86).cloned().expect("linked chgun clip");
        assert!(Arc::ptr_eq(&pistol, &chgun));
        // Verify exact getsfx padding on a real lump: payload = header+8,
        // tail after payload is 128 until the next 512-byte boundary.
        let lump = wad.read_lump_by_name("dspistol").expect("dspistol lump");
        let payload = lump.len().saturating_sub(8);
        assert_eq!(pistol.len(), payload.div_ceil(SAMPLE_COUNT) * SAMPLE_COUNT);
        if payload < pistol.len() {
            assert!(pistol[payload..].iter().all(|&b| b == 128));
        }
        if payload > 0 {
            assert_eq!(&pistol[..payload.min(64)], &lump[8..8 + payload.min(64)]);
        }
        assert!(bank.ensure_loaded(&wad, 0).is_none());
    }

    #[test]
    fn logical_channels_respect_limit_priorities_and_origin_reuse() {
        let mut sys = SoundSystem::new(2);
        // Use a tiny synthetic WAD with "dspistol"/"dshotgn" lumps for loading.
        let mut wad = WadDirectory::new();
        let mut data = vec![0u8; 8];
        data.extend(std::iter::repeat_n(180u8, 100));
        wad_add(&mut wad, "dspistol", data.clone());
        wad_add(&mut wad, "dshotgn", data);
        let mut rng = RandomState::new();
        let o1 = Some(SoundOrigin::Mobj(MobjId(1)));
        let o2 = Some(SoundOrigin::Mobj(MobjId(2)));
        sys.start_sound_at_volume(&wad, &mut rng, None, None, o1, SFX_PISTOL, 8);
        sys.start_sound_at_volume(&wad, &mut rng, None, None, o2, 2, 8);
        assert_eq!(sys.active_logical_channels(), 2);
        let cmds = sys.take_commands();
        assert_eq!(cmds.len(), 2);
        // Most effects have priority 64; equal priority replaces the first
        // slot (C condition is existing.priority >= new.priority).
        sys.start_sound_at_volume(&wad, &mut rng, None, None, o2, 2, 8);
        assert_eq!(sys.active_logical_channels(), 2);
        assert_eq!(sys.take_commands().len(), 1);
        // Origin reuse: second start at same origin replaces its channel.
        sys.start_sound_at_volume(&wad, &mut rng, None, None, o1, SFX_PISTOL, 8);
        assert_eq!(sys.active_logical_channels(), 2);
        // Stop by origin clears the logical slot.
        sys.stop_sound(o1);
        assert_eq!(sys.active_logical_channels(), 1);
        sys.stop_sound(o2);
        assert_eq!(sys.active_logical_channels(), 0);
    }

    fn wad_add(wad: &mut WadDirectory, name: &str, data: Vec<u8>) {
        wad.add_single_lump("test", doom_core::wad::LumpName::from_str_lossy(name), data);
    }

    #[test]
    fn multichannel_stepping_is_chunk_invariant() {
        let data = synthetic_clip(1);
        let mut a = SoundMixer::new();
        let mut b = SoundMixer::new();
        a.start_sound(1, data.clone(), 90, 128, 160).unwrap();
        b.start_sound(1, data.clone(), 90, 128, 160).unwrap();
        let mut full = [0i16; BLOCK_SAMPLES];
        a.mix_block(&mut full);
        let mut buf = [0i16; BLOCK_SAMPLES];
        let mut pos = 0usize;
        let mut streamed = Vec::new();
        for _ in 0..SAMPLE_COUNT {
            let (l, r) = b.next_frame(&mut buf, &mut pos);
            streamed.push(l);
            streamed.push(r);
        }
        assert_eq!(&full[..], streamed.as_slice());
    }
}
