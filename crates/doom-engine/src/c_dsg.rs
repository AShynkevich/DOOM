// SPDX-License-Identifier: GPL-2.0-only

//! Import of original Linux Doom 1.10 32-bit i386 `.dsg` savegames
//! (`g_game.c:G_DoLoadGame` and `p_saveg.c:P_UnArchive*`).
//!
//! The C format is a raw-struct `memcpy` stream with absolute pointer values
//! and 32-bit i386 layout assumptions. This module parses it with explicit
//! bounds-checked little-endian readers and never trusts raw pointers.
//!
//! # Layout source and verification
//!
//! The sizes and offsets below were verified by compiling a probe against
//! `linuxdoom-1.10/` with the oracle's 32-bit toolchain:
//!
//! ```text
//! i686-linux-gnu-gcc -DNORMALUNIX -DLINUX -Ilinuxdoom-1.10 probe.c -static
//! qemu-i386 a.out
//! ```
//!
//! using `doom-oracle:latest` (`sizeof` / `offsetof` output):
//!
//! - header: 24-byte description, 16-byte `"version 110"` (NUL padded),
//!   skill/episode/map bytes, 4 `playeringame` bytes, 3-byte big-endian
//!   `leveltime`; 50 bytes total, then `PADSAVEP()` to 52.
//! - `thinker_t` 12, `ticcmd_t` 8, `pspdef_t` 16, `player_t` 280,
//!   `mobj_t` 156, `mapthing_t` 10.
//! - `vldoor_t` 40, `plat_t` 56, `floormove_t` 44, `ceiling_t` 48,
//!   `lightflash_t` 36, `strobe_t` 36, `glow_t` 28, `fireflicker_t` 28.
//! - `PADSAVEP()` pads the offset (relative to the 4-byte-aligned
//!   `savebuffer`) to a 4-byte boundary before every player/mobj/special
//!   structure.
//!
//! # C loading semantics mirrored
//!
//! `G_DoLoadGame` loads a base level through `G_InitNew` (fresh
//! `GameState::new` + `load_level`: RNG cleared and map-spawned per saved
//! skill, applying the fast/Nightmare table effects), sets the saved
//! `leveltime`, unarchives players, world, thinkers and specials, and checks
//! the `0x1d` terminator. Details:
//!
//! - Raw pointers in `player_t` (`mo`, `message`, `attacker`) and `mobj_t`
//!   (`snext`, `sprev`, `bnext`, `bprev`, `subsector`, `info`, `target`,
//!   `tracer`, `thinker` links/function) and special thinkers are ignored.
//!   `player->mo` is rebuilt from each mobj's 1-based `player` backlink
//!   (`0` = NULL), matching `P_UnArchiveThinkers`. `mobj->target` is reset
//!   to NULL as in C; `mobj->tracer` is also reset to NULL deterministically
//!   (C leaves the raw stale pointer in place; it is never converted by
//!   `P_ArchiveThinkers`, so restoring it is undefined behavior).
//! - `mobj->state` and `psprites[].state` are stored as element offsets from
//!   `states`; stored `0` is treated as NULL for psprites (C cannot
//!   distinguish `&states[0]` from NULL there).
//! - Mobj `subsector`/`floorz`/`ceilingz` are recomputed from the restored
//!   sector heights and `y`, `x` via the normal thing-linking path; sector
//!   thing lists and blockmap block links are rebuilt from the saved mobjs.
//! - World sector/line/side values are 16-bit shorts shifted `<< FRACBITS`
//!   (heights/offsets truncate to map units; textures/flats are validated).
//!   Sector `sound_target` and `special_data` are cleared before restoring
//!   specials (which mark `special_data` with an internal token; the Rust
//!   simulation does not index through it).
//! - `P_UnArchiveThinkers` removes the freshly spawned map thinkers first;
//!   `P_RemoveMobj`'s item-respawn queue side effect is reproduced with the
//!   saved `leveltime`.
//! - Specials: ceiling/door/floor/plat/flash/strobe/glow thinkers are
//!   restored in file order; `fireflicker` is never archived by
//!   `P_ArchiveSpecials` and stasis plats (`function == NULL`) are skipped
//!   there, so both are lost on a C roundtrip. Ceiling stasis (`direction
//!   == 0`) is preserved. `plat_t::oldstatus` maps to the separate Rust
//!   `plat_old_status` vector.
//! - `0x1d` terminator is required; trailing bytes are rejected.
//!
//! # Not stored by `.dsg`
//!
//! Game mode, RNG state, `totalkills`/`totalitems`/`totalsecret` (derived
//! from the fresh map load), `deathmatch`/`netgame`/CLI parms
//! (`-fast`/`-respawn`/`-nomonsters`), sound state, button timers, item
//! respawn queue contents (the fresh-map item-queue side effect mirrors C,
//! but saved queue entries are not stored), player starts/deathmatch starts
//! (reconstructed from the WAD map), player message text (only a raw pointer
//! is stored) and the fast-history tables. They use the fresh-load values /
//! caller-supplied parameters.

use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed};
use doom_core::info::{
    MF_DROPPED, MF_SPECIAL, MT_INS, MT_INV, NUMMOBJTYPES, NUMSPRITES, NUMSTATES,
};
use doom_core::map::MapThing;
use doom_core::wad::WadDirectory;

use crate::game::{
    GameError, GameMode, GameState, ITEM_QUEUE_SIZE, MAXPLAYERS, Mobj, NUMWEAPONS, Player,
    PlayerState, Skill, ThinkerEntry, ThinkerKind, TicCmd, WP_NOCHANGE,
};
use crate::ids::{CeilingId, DoorId, FloorId, LightId, MobjId, PlatId, SectorId};
use crate::resources::Resources;
use crate::save::SaveMeta;
use crate::spec::{CeilingMove, FloorMove, LightThinker, Plat, VerticalDoor};

const MAX_DSG_BYTES: usize = 16 * 1024 * 1024;

const DESCRIPTION_SIZE: usize = 24;
const VERSION_SIZE: usize = 16;
const VERSION_FIELD: &[u8; VERSION_SIZE] = b"version 110\0\0\0\0\0";
const HEADER_SIZE: usize = DESCRIPTION_SIZE + VERSION_SIZE + 3 + MAXPLAYERS + 3;
const TERMINATOR: u8 = 0x1d;

const PLAYER_SIZE: usize = 280;
const MOBJ_SIZE: usize = 156;
const CEILING_SIZE: usize = 48;
const DOOR_SIZE: usize = 40;
const FLOOR_SIZE: usize = 44;
const PLAT_SIZE: usize = 56;
const LIGHT_FLASH_SIZE: usize = 36;
const STROBE_SIZE: usize = 36;
const GLOW_SIZE: usize = 28;

// C thinker class tags.
const TC_END: u8 = 0;
const TC_MOBJ: u8 = 1;
const TC_CEILING: u8 = 0;
const TC_DOOR: u8 = 1;
const TC_FLOOR: u8 = 2;
const TC_PLAT: u8 = 3;
const TC_FLASH: u8 = 4;
const TC_STROBE: u8 = 5;
const TC_GLOW: u8 = 6;
const TC_END_SPECIALS: u8 = 7;

// Rust `spec::LightThinker::kind` values (private constants in spec.rs).
const LIGHT_KIND_FLASH: i32 = 1;
const LIGHT_KIND_STROBE: i32 = 2;
const LIGHT_KIND_GLOW: i32 = 3;

const MAX_SPECIAL_SPEED: Fixed = 8 * FRACUNIT;

// Deterministic sector.special_data tokens for imported movers. The Rust
// simulation does not dereference these, but clearing them with the world
// and restoring them with the specials mirrors C's `sector->specialdata`.
const SPECIAL_DATA_CEILING: u8 = 1;
const SPECIAL_DATA_DOOR: u8 = 2;
const SPECIAL_DATA_FLOOR: u8 = 3;
const SPECIAL_DATA_PLAT: u8 = 4;

/// Whether `data` has the Linux Doom 1.10 `.dsg` header magic (24-byte
/// description + 16-byte `"version 110"` field) and minimum header length.
pub fn is_c_dsg(data: &[u8]) -> bool {
    data.len() >= HEADER_SIZE
        && data[DESCRIPTION_SIZE..DESCRIPTION_SIZE + VERSION_SIZE] == *VERSION_FIELD
}

/// Parse save-menu metadata from a `.dsg` header.
pub fn c_dsg_meta(data: &[u8]) -> Result<SaveMeta, GameError> {
    let header = parse_header(data).map_err(GameError::Invalid)?;
    Ok(SaveMeta {
        description: header.description,
        skill: header.skill,
        episode: u32::from(header.episode),
        map: u32::from(header.map),
        time: header.leveltime,
    })
}

/// Import a Linux Doom 1.10 32-bit i386 `.dsg` savegame into a fresh
/// [`GameState`] for the given game mode, console player and `gametic`.
///
/// `game_mode` cannot be inferred from a `.dsg`; it selects `MAP##` vs
/// `E#M#` map naming and spawn rules. `console_player` must be an active
/// player from the saved `playeringame` array. `gametic` is stored in the
/// returned state and its `SoundSystem` (the C format does not store it).
pub fn import_c_dsg(
    wad: &WadDirectory,
    resources: Resources,
    game_mode: GameMode,
    console_player: usize,
    gametic: i32,
    data: &[u8],
) -> Result<GameState, GameError> {
    import_inner(wad, resources, game_mode, console_player, gametic, data)
        .map_err(GameError::Invalid)
}

struct Header {
    description: String,
    skill: Skill,
    episode: u8,
    map: u8,
    player_in_game: [bool; MAXPLAYERS],
    leveltime: i32,
}

fn parse_header(data: &[u8]) -> Result<Header, String> {
    if data.len() > MAX_DSG_BYTES {
        return Err(format!(
            "save length {} exceeds limit {MAX_DSG_BYTES}",
            data.len()
        ));
    }
    if data.len() < HEADER_SIZE {
        return Err(format!(
            "C .dsg save shorter than {HEADER_SIZE}-byte header (got {} bytes)",
            data.len()
        ));
    }
    if &data[DESCRIPTION_SIZE..DESCRIPTION_SIZE + VERSION_SIZE] != VERSION_FIELD {
        return Err("not a version 110 C .dsg save".into());
    }
    let desc_bytes = &data[..DESCRIPTION_SIZE];
    let desc_len = desc_bytes
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(DESCRIPTION_SIZE);
    let description = String::from_utf8_lossy(&desc_bytes[..desc_len]).into_owned();

    let skill = match data[40] {
        0 => Skill::Baby,
        1 => Skill::Easy,
        2 => Skill::Medium,
        3 => Skill::Hard,
        4 => Skill::Nightmare,
        other => return Err(format!("invalid skill {other} in C .dsg save")),
    };
    let episode = data[41];
    if !(1..=4).contains(&episode) {
        return Err(format!("invalid episode {episode} in C .dsg save"));
    }
    let map = data[42];
    if !(1..=32).contains(&map) {
        return Err(format!("invalid map {map} in C .dsg save"));
    }
    let mut player_in_game = [false; MAXPLAYERS];
    for (i, slot) in player_in_game.iter_mut().enumerate() {
        *slot = match data[43 + i] {
            0 => false,
            1 => true,
            other => {
                return Err(format!(
                    "invalid playeringame[{i}] value {other} in C .dsg save"
                ));
            }
        };
    }
    if !player_in_game.iter().any(|&b| b) {
        return Err("C .dsg save has no active players".into());
    }
    let leveltime = (i32::from(data[47]) << 16) | (i32::from(data[48]) << 8) | i32::from(data[49]);
    Ok(Header {
        description,
        skill,
        episode,
        map,
        player_in_game,
        leveltime,
    })
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "C .dsg offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("unexpected end of C .dsg save".into());
        }
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    /// `PADSAVEP()`: skip to the next 4-byte boundary relative to the start
    /// of the save buffer (the C `savebuffer` is 4-byte aligned).
    fn pad4(&mut self) -> Result<(), String> {
        let pad = (4 - (self.pos & 3)) & 3;
        if pad != 0 {
            self.take(pad)?;
        }
        Ok(())
    }
}

fn read_i16(b: &[u8], off: usize) -> i16 {
    i16::from_le_bytes([b[off], b[off + 1]])
}

fn read_i32(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn fixed_from_map_short(v: i16) -> Fixed {
    i32::from(v) << FRACBITS
}

fn c_bool_i32(b: &[u8], off: usize, what: &str) -> Result<bool, String> {
    match read_i32(b, off) {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(format!("invalid boolean {other} for {what} in C .dsg")),
    }
}

fn validate_speed(v: Fixed, what: &str) -> Result<Fixed, String> {
    if v <= 0 || v > MAX_SPECIAL_SPEED {
        return Err(format!("invalid {what} speed {v} in C .dsg"));
    }
    Ok(v)
}

fn sector_index(b: &[u8], off: usize, sector_count: usize, what: &str) -> Result<SectorId, String> {
    let v = read_i32(b, off);
    if v < 0 || (v as usize) >= sector_count {
        return Err(format!(
            "invalid {what} sector index {v} in C .dsg (sectors {sector_count})"
        ));
    }
    Ok(SectorId(v as usize))
}

fn flat_index(raw: i16, flat_count: usize, what: &str) -> Result<usize, String> {
    if raw < 0 || (raw as usize) >= flat_count {
        return Err(format!(
            "invalid {what} flat id {raw} in C .dsg (flats {flat_count})"
        ));
    }
    Ok(raw as usize)
}

fn texture_index(raw: i16, texture_count: usize, what: &str) -> Result<usize, String> {
    if raw < 0 || (raw as usize) >= texture_count {
        return Err(format!(
            "invalid {what} texture id {raw} in C .dsg (textures {texture_count})"
        ));
    }
    Ok(raw as usize)
}

// player_t (280 bytes): mo 0, playerstate 4, cmd 8 (forward 8, side 9,
// angleturn 10, consistancy 12, chatchar 14, buttons 15), viewz 16,
// viewheight 20, deltaviewheight 24, bob 28, health 32, armorpoints 36,
// armortype 40, powers 44, cards 68, backpack 92, frags 96, readyweapon 112,
// pendingweapon 116, weaponowned 120, ammo 156, maxammo 172, attackdown 188,
// usedown 192, cheats 196, refire 200, killcount 204, itemcount 208,
// secretcount 212, message 216, damagecount 220, bonuscount 224, attacker 228,
// extralight 232, fixedcolormap 236, colormap 240, psprites 244 (2 * 16:
// state 0, tics 4, sx 8, sy 12), didsecret 276.
#[allow(clippy::field_reassign_with_default)]
fn parse_player(b: &[u8], max_colormaps: usize) -> Result<Player, String> {
    debug_assert_eq!(b.len(), PLAYER_SIZE);
    let mut p = Player::default();
    // mo (0), message (216), attacker (228) are raw pointers cleared by C.
    p.player_state = match read_i32(b, 4) {
        0 => PlayerState::Live,
        1 => PlayerState::Dead,
        2 => PlayerState::Reborn,
        other => return Err(format!("invalid player_state {other} in C .dsg")),
    };
    p.cmd = TicCmd {
        forward_move: b[8] as i8,
        side_move: b[9] as i8,
        angle_turn: read_i16(b, 10),
        consistancy: read_i16(b, 12),
        chat_char: b[14],
        buttons: b[15],
    };
    p.view_z = read_i32(b, 16);
    p.view_height = read_i32(b, 20);
    p.delta_view_height = read_i32(b, 24);
    p.bob = read_i32(b, 28);
    p.health = read_i32(b, 32);
    p.armor_points = read_i32(b, 36);
    p.armor_type = read_i32(b, 40);
    if !(0..=2).contains(&p.armor_type) {
        return Err(format!("invalid armor_type {} in C .dsg", p.armor_type));
    }
    for (i, v) in p.powers.iter_mut().enumerate() {
        *v = read_i32(b, 44 + i * 4);
    }
    for (i, v) in p.cards.iter_mut().enumerate() {
        *v = c_bool_i32(b, 68 + i * 4, "player card")?;
    }
    p.backpack = c_bool_i32(b, 92, "player backpack")?;
    for (i, v) in p.frags.iter_mut().enumerate() {
        *v = read_i32(b, 96 + i * 4);
    }
    let ready = read_i32(b, 112);
    if !(0..NUMWEAPONS as i32).contains(&ready) {
        return Err(format!("invalid readyweapon {ready} in C .dsg"));
    }
    p.ready_weapon = ready as usize;
    let pending = read_i32(b, 116);
    if !(0..NUMWEAPONS as i32).contains(&pending) && pending != WP_NOCHANGE as i32 {
        return Err(format!("invalid pendingweapon {pending} in C .dsg"));
    }
    p.pending_weapon = pending as usize;
    for (i, v) in p.weapon_owned.iter_mut().enumerate() {
        *v = c_bool_i32(b, 120 + i * 4, "player weaponowned")?;
    }
    for (i, v) in p.ammo.iter_mut().enumerate() {
        *v = read_i32(b, 156 + i * 4);
    }
    for (i, v) in p.max_ammo.iter_mut().enumerate() {
        *v = read_i32(b, 172 + i * 4);
    }
    p.attack_down = c_bool_i32(b, 188, "player attackdown")?;
    p.use_down = c_bool_i32(b, 192, "player usedown")?;
    p.cheats = read_i32(b, 196);
    p.refire = read_i32(b, 200);
    p.kill_count = read_i32(b, 204);
    p.item_count = read_i32(b, 208);
    p.secret_count = read_i32(b, 212);
    p.message = None;
    p.damage_count = read_i32(b, 220);
    p.bonus_count = read_i32(b, 224);
    p.attacker = None;
    p.extra_light = read_i32(b, 232);
    p.fixed_colormap = read_i32(b, 236);
    if p.fixed_colormap < 0 || (p.fixed_colormap as usize) >= max_colormaps {
        return Err(format!(
            "invalid fixedcolormap {} in C .dsg (colormaps {max_colormaps})",
            p.fixed_colormap
        ));
    }
    p.colormap = read_i32(b, 240);
    if !(0..=3).contains(&p.colormap) {
        return Err(format!("invalid colormap {} in C .dsg", p.colormap));
    }
    for (i, ps) in p.psprites.iter_mut().enumerate() {
        let base = 244 + i * 16;
        let state = read_i32(b, base);
        ps.state = match state {
            0 => None,
            s if s > 0 && (s as usize) < NUMSTATES => Some(s as usize),
            s => return Err(format!("invalid psprite state index {s} in C .dsg")),
        };
        ps.tics = read_i32(b, base + 4);
        ps.sx = read_i32(b, base + 8);
        ps.sy = read_i32(b, base + 12);
    }
    p.did_secret = c_bool_i32(b, 276, "player didsecret")?;
    Ok(p)
}

// mobj_t (156 bytes): thinker 0, x 12, y 16, z 20, snext 24, sprev 28,
// angle 32, sprite 36, frame 40, bnext 44, bprev 48, subsector 52,
// floorz 56, ceilingz 60, radius 64, height 68, momx 72, momy 76, momz 80,
// validcount 84, type 88, info 92, tics 96, state 100, flags 104, health 108,
// movedir 112, movecount 116, target 120, reactiontime 124, threshold 128,
// player 132, lastlook 136, spawnpoint 140 (mapthing_t 10 bytes), padding
// 150, tracer 152.
fn parse_mobj(b: &[u8]) -> Result<Mobj, String> {
    debug_assert_eq!(b.len(), MOBJ_SIZE);
    let sprite = read_i32(b, 36);
    if !(0..NUMSPRITES as i32).contains(&sprite) {
        return Err(format!("invalid mobj sprite {sprite} in C .dsg"));
    }
    let mobj_type = read_i32(b, 88);
    if !(0..NUMMOBJTYPES as i32).contains(&mobj_type) {
        return Err(format!("invalid mobj type {mobj_type} in C .dsg"));
    }
    let state = read_i32(b, 100);
    if !(0..NUMSTATES as i32).contains(&state) {
        return Err(format!("invalid mobj state {state} in C .dsg"));
    }
    let movedir = read_i32(b, 112);
    if !(0..=8).contains(&movedir) {
        return Err(format!("invalid mobj movedir {movedir} in C .dsg"));
    }
    let lastlook = read_i32(b, 136);
    if !(0..=3).contains(&lastlook) {
        return Err(format!("invalid mobj lastlook {lastlook} in C .dsg"));
    }
    let player_raw = read_i32(b, 132);
    let player = match player_raw {
        0 => None,
        p if p > 0 && (p as usize) <= MAXPLAYERS => Some(p as usize - 1),
        p => return Err(format!("invalid mobj player index {p} in C .dsg")),
    };
    let spawnpoint = MapThing {
        x: read_i16(b, 140),
        y: read_i16(b, 142),
        angle: read_i16(b, 144),
        thing_type: read_i16(b, 146),
        options: read_i16(b, 148),
    };
    Ok(Mobj {
        x: read_i32(b, 12),
        y: read_i32(b, 16),
        z: read_i32(b, 20),
        angle: read_u32(b, 32),
        sprite: sprite as usize,
        frame: read_i32(b, 40),
        // Recomputed by P_SetThingPosition-equivalent link_thing().
        subsector: crate::ids::SubSectorId(0),
        // Recomputed from the restored sector heights after linking.
        floorz: 0,
        ceilingz: 0,
        radius: read_i32(b, 64),
        height: read_i32(b, 68),
        momx: read_i32(b, 72),
        momy: read_i32(b, 76),
        momz: read_i32(b, 80),
        valid_count: read_i32(b, 84),
        mobj_type: mobj_type as usize,
        tics: read_i32(b, 96),
        state: state as usize,
        flags: read_i32(b, 104) as u32,
        health: read_i32(b, 108),
        movedir,
        movecount: read_i32(b, 116),
        // C resets target to NULL in P_UnArchiveThinkers.
        target: None,
        reactiontime: read_i32(b, 124),
        threshold: read_i32(b, 128),
        player,
        lastlook,
        spawnpoint,
        // C leaves the raw stale pointer; reset deterministically.
        tracer: None,
        removed: false,
    })
}

// ceiling_t (48): thinker 0, type 12, sector 16, bottomheight 20,
// topheight 24, speed 28, crush 32, direction 36, tag 40, olddirection 44.
fn parse_ceiling(b: &[u8], sector_count: usize) -> Result<CeilingMove, String> {
    debug_assert_eq!(b.len(), CEILING_SIZE);
    let kind = read_i32(b, 12);
    if !(0..=5).contains(&kind) {
        return Err(format!("invalid ceiling type {kind} in C .dsg"));
    }
    let sector = sector_index(b, 16, sector_count, "ceiling")?;
    let speed = validate_speed(read_i32(b, 28), "ceiling")?;
    let crush = c_bool_i32(b, 32, "ceiling crush")?;
    let direction = read_i32(b, 36);
    if !(-1..=1).contains(&direction) {
        return Err(format!("invalid ceiling direction {direction} in C .dsg"));
    }
    let old_direction = read_i32(b, 44);
    if !(-1..=1).contains(&old_direction) {
        return Err(format!(
            "invalid ceiling olddirection {old_direction} in C .dsg"
        ));
    }
    Ok(CeilingMove {
        sector,
        kind,
        bottom_height: read_i32(b, 20),
        top_height: read_i32(b, 24),
        speed,
        crush,
        direction,
        tag: read_i32(b, 40),
        old_direction,
        removed: false,
    })
}

// vldoor_t (40): thinker 0, type 12, sector 16, topheight 20, speed 24,
// direction 28, topwait 32, topcountdown 36.
fn parse_door(b: &[u8], sector_count: usize) -> Result<VerticalDoor, String> {
    debug_assert_eq!(b.len(), DOOR_SIZE);
    let kind = read_i32(b, 12);
    if !(0..=7).contains(&kind) {
        return Err(format!("invalid door type {kind} in C .dsg"));
    }
    let sector = sector_index(b, 16, sector_count, "door")?;
    let speed = validate_speed(read_i32(b, 24), "door")?;
    let direction = read_i32(b, 28);
    if !(-1..=2).contains(&direction) {
        return Err(format!("invalid door direction {direction} in C .dsg"));
    }
    Ok(VerticalDoor {
        sector,
        kind,
        top_height: read_i32(b, 20),
        speed,
        direction,
        top_wait: read_i32(b, 32),
        top_countdown: read_i32(b, 36),
        removed: false,
    })
}

// floormove_t (44): thinker 0, type 12, crush 16, sector 20, direction 24,
// newspecial 28, texture i16 32, padding 34, floordestheight 36, speed 40.
fn parse_floor(b: &[u8], sector_count: usize, flat_count: usize) -> Result<FloorMove, String> {
    debug_assert_eq!(b.len(), FLOOR_SIZE);
    let kind = read_i32(b, 12);
    if !(0..=12).contains(&kind) {
        return Err(format!("invalid floor type {kind} in C .dsg"));
    }
    let crush = c_bool_i32(b, 16, "floor crush")?;
    let sector = sector_index(b, 20, sector_count, "floor")?;
    let direction = read_i32(b, 24);
    if !(-1..=1).contains(&direction) {
        return Err(format!("invalid floor direction {direction} in C .dsg"));
    }
    let newspecial_raw = read_i32(b, 28);
    let newspecial = i16::try_from(newspecial_raw)
        .map_err(|_| format!("invalid floor newspecial {newspecial_raw} in C .dsg"))?;
    let texture = flat_index(read_i16(b, 32), flat_count, "floor")?;
    let speed = validate_speed(read_i32(b, 40), "floor")?;
    Ok(FloorMove {
        sector,
        kind,
        crush,
        direction,
        newspecial,
        texture,
        dest_height: read_i32(b, 36),
        speed,
        removed: false,
    })
}

// plat_t (56): thinker 0, sector 12, speed 16, low 20, high 24, wait 28,
// count 32, status 36, oldstatus 40, crush 44, tag 48, type 52.
fn parse_plat(b: &[u8], sector_count: usize) -> Result<(Plat, i32), String> {
    debug_assert_eq!(b.len(), PLAT_SIZE);
    let sector = sector_index(b, 12, sector_count, "plat")?;
    let speed = validate_speed(read_i32(b, 16), "plat")?;
    let status = read_i32(b, 36);
    if !(0..=3).contains(&status) {
        return Err(format!("invalid plat status {status} in C .dsg"));
    }
    let old_status = read_i32(b, 40);
    if !(0..=3).contains(&old_status) {
        return Err(format!("invalid plat oldstatus {old_status} in C .dsg"));
    }
    let crush = c_bool_i32(b, 44, "plat crush")?;
    let kind = read_i32(b, 52);
    if !(0..=4).contains(&kind) {
        return Err(format!("invalid plat type {kind} in C .dsg"));
    }
    Ok((
        Plat {
            sector,
            kind,
            speed,
            low: read_i32(b, 20),
            high: read_i32(b, 24),
            wait: read_i32(b, 28),
            count: read_i32(b, 32),
            status,
            crush,
            tag: read_i32(b, 48),
            removed: false,
        },
        old_status,
    ))
}

// lightflash_t (36): thinker 0, sector 12, count 16, maxlight 20,
// minlight 24, maxtime 28, mintime 32.
fn parse_light_flash(b: &[u8], sector_count: usize) -> Result<LightThinker, String> {
    debug_assert_eq!(b.len(), LIGHT_FLASH_SIZE);
    Ok(LightThinker {
        sector: sector_index(b, 12, sector_count, "light flash")?,
        kind: LIGHT_KIND_FLASH,
        count: read_i32(b, 16),
        max_light: read_i32(b, 20),
        min_light: read_i32(b, 24),
        maxtime: read_i32(b, 28),
        mintime: read_i32(b, 32),
        darktime: 0,
        brighttime: 0,
        direction: 0,
        removed: false,
    })
}

// strobe_t (36): thinker 0, sector 12, count 16, minlight 20, maxlight 24,
// darktime 28, brighttime 32.
fn parse_strobe(b: &[u8], sector_count: usize) -> Result<LightThinker, String> {
    debug_assert_eq!(b.len(), STROBE_SIZE);
    Ok(LightThinker {
        sector: sector_index(b, 12, sector_count, "strobe")?,
        kind: LIGHT_KIND_STROBE,
        count: read_i32(b, 16),
        max_light: read_i32(b, 24),
        min_light: read_i32(b, 20),
        maxtime: 0,
        mintime: 0,
        darktime: read_i32(b, 28),
        brighttime: read_i32(b, 32),
        direction: 0,
        removed: false,
    })
}

// glow_t (28): thinker 0, sector 12, minlight 16, maxlight 20, direction 24.
fn parse_glow(b: &[u8], sector_count: usize) -> Result<LightThinker, String> {
    debug_assert_eq!(b.len(), GLOW_SIZE);
    let direction = read_i32(b, 24);
    if !(-1..=1).contains(&direction) {
        return Err(format!("invalid glow direction {direction} in C .dsg"));
    }
    Ok(LightThinker {
        sector: sector_index(b, 12, sector_count, "glow")?,
        kind: LIGHT_KIND_GLOW,
        count: 0,
        max_light: read_i32(b, 20),
        min_light: read_i32(b, 16),
        maxtime: 0,
        mintime: 0,
        darktime: 0,
        brighttime: 0,
        direction,
        removed: false,
    })
}

fn special_data_token(kind: u8, index: usize) -> usize {
    ((kind as usize) << 24) | (index & 0x00ff_ffff)
}

fn set_sector_special_data(state: &mut GameState, sector: SectorId, kind: u8, index: usize) {
    if let Some(level) = state.level.as_mut() {
        level.sectors[sector.index()].special_data = Some(special_data_token(kind, index));
    }
}

fn parse_world(r: &mut Reader<'_>, state: &mut GameState) -> Result<(), String> {
    let flat_count = state.resources.flats.len();
    let texture_count = state.resources.textures.len();
    let line_count = state.level.as_ref().map_or(0, |level| level.lines.len());

    let level = state
        .level
        .as_mut()
        .ok_or_else(|| "level missing while importing C .dsg".to_string())?;
    for sector in &mut level.sectors {
        let floor_height = fixed_from_map_short(r.i16()?);
        let ceiling_height = fixed_from_map_short(r.i16()?);
        let floor_raw = r.i16()?;
        let ceiling_raw = r.i16()?;
        let floor_pic = flat_index(floor_raw, flat_count, "sector floor")?;
        let ceiling_pic = flat_index(ceiling_raw, flat_count, "sector ceiling")?;
        let light_level = r.i16()?;
        let special = r.i16()?;
        let tag = r.i16()?;
        sector.floor_height = floor_height;
        sector.ceiling_height = ceiling_height;
        sector.floor_pic = floor_pic;
        sector.ceiling_pic = ceiling_pic;
        sector.light_level = light_level;
        sector.special = special;
        sector.tag = tag;
        sector.special_data = None;
        sector.sound_target = None;
    }

    for i in 0..line_count {
        let flags = r.i16()? as u16;
        let special = r.i16()?;
        let tag = r.i16()?;
        level.lines[i].flags = flags;
        level.lines[i].special = special;
        level.lines[i].tag = tag;
        for j in 0..2 {
            let side_num = level.lines[i].side_num[j];
            if side_num == -1 {
                continue;
            }
            let side_index = usize::try_from(side_num)
                .ok()
                .filter(|&idx| idx < level.sides.len())
                .ok_or_else(|| format!("invalid line {i} side {side_num} in level"))?;
            let texture_offset = fixed_from_map_short(r.i16()?);
            let row_offset = fixed_from_map_short(r.i16()?);
            let top_raw = r.i16()?;
            let bottom_raw = r.i16()?;
            let mid_raw = r.i16()?;
            let top_texture = texture_index(top_raw, texture_count, "side top")?;
            let bottom_texture = texture_index(bottom_raw, texture_count, "side bottom")?;
            let mid_texture = texture_index(mid_raw, texture_count, "side mid")?;
            let side = &mut level.sides[side_index];
            side.texture_offset = texture_offset;
            side.row_offset = row_offset;
            side.top_texture = top_texture;
            side.bottom_texture = bottom_texture;
            side.mid_texture = mid_texture;
        }
    }
    Ok(())
}

/// `P_UnArchiveThinkers` removes all freshly spawned map thinkers before
/// reading saved ones. For map items `P_RemoveMobj` enqueues them in the
/// item respawn queue with the saved `leveltime`; mirror that observable
/// side effect (the queue itself is not stored in `.dsg`).
fn enqueue_discarded_map_items(state: &mut GameState, saved_leveltime: i32) {
    let mut queued = Vec::new();
    for entry in &state.thinkers {
        if let ThinkerKind::Mobj(id) = entry.kind {
            let mo = &state.mobjs[id.index()];
            if !mo.removed
                && mo.flags & MF_SPECIAL != 0
                && mo.flags & MF_DROPPED == 0
                && mo.mobj_type != MT_INV
                && mo.mobj_type != MT_INS
            {
                queued.push(mo.spawnpoint);
            }
        }
    }
    for thing in queued {
        state.ique[state.ique_head] = Some((thing, saved_leveltime));
        state.ique_head = (state.ique_head + 1) & (ITEM_QUEUE_SIZE - 1);
        if state.ique_head == state.ique_tail {
            state.ique_tail = (state.ique_tail + 1) & (ITEM_QUEUE_SIZE - 1);
        }
    }
}

fn import_inner(
    wad: &WadDirectory,
    resources: Resources,
    game_mode: GameMode,
    console_player: usize,
    gametic: i32,
    data: &[u8],
) -> Result<GameState, String> {
    let header = parse_header(data)?;
    match game_mode {
        GameMode::Retail => {}
        GameMode::Shareware => {
            if header.episode != 1 {
                return Err(format!(
                    "invalid shareware episode {} in C .dsg",
                    header.episode
                ));
            }
        }
        GameMode::Registered | GameMode::Commercial | GameMode::Indetermined => {
            if header.episode > 3 {
                return Err(format!(
                    "invalid episode {} for {game_mode:?} in C .dsg",
                    header.episode
                ));
            }
        }
    }
    if game_mode == GameMode::Commercial {
        if header.map > 32 {
            return Err(format!("invalid commercial map {} in C .dsg", header.map));
        }
    } else if header.map > 9 {
        return Err(format!(
            "invalid non-commercial map {} in C .dsg",
            header.map
        ));
    }
    if console_player >= MAXPLAYERS || !header.player_in_game[console_player] {
        return Err(format!(
            "console_player {console_player} is not active in C .dsg playeringame"
        ));
    }
    let map_name = if game_mode == GameMode::Commercial {
        format!("MAP{:02}", header.map)
    } else {
        format!("E{}M{}", header.episode, header.map)
    };

    let mut state = GameState::new(resources, game_mode, header.skill);
    state.player_in_game = header.player_in_game;
    state.console_player = console_player;
    state.deathmatch = 0;
    state.netgame = false;
    state.nomonsters = false;
    state.respawn_parm = false;
    state.fast_parm = false;
    state
        .load_level(wad, &map_name)
        .map_err(|err| format!("failed to load saved map {map_name} for C .dsg: {err}"))?;
    // G_DoLoadGame assigns gameepisode/gamemap from the header before/through
    // G_InitNew; for the validated ranges these match the loaded level.
    state.gameepisode = i32::from(header.episode);
    state.gamemap = i32::from(header.map);
    state.leveltime = header.leveltime;
    for player in &mut state.players {
        player.mo = None;
    }

    let mut r = Reader::new(data, HEADER_SIZE);
    let max_colormaps = (state.resources.colormap.len() / 256).max(1);
    for i in 0..MAXPLAYERS {
        if !header.player_in_game[i] {
            continue;
        }
        r.pad4()?;
        let raw = r.take(PLAYER_SIZE)?;
        let player = parse_player(raw, max_colormaps)?;
        state.players[i] = player;
    }

    parse_world(&mut r, &mut state)?;

    // P_UnArchiveThinkers first removes every base-level thinker. The base
    // `load_level` state, sectors and links are then replaced wholesale.
    enqueue_discarded_map_items(&mut state, header.leveltime);
    state.mobjs.clear();
    state.thinkers.clear();
    state.doors.clear();
    state.plats.clear();
    state.floors.clear();
    state.ceilings.clear();
    state.lights.clear();
    state.buttons.clear();
    state.plat_old_status.clear();
    if let Some(level) = state.level.as_mut() {
        for sector in &mut level.sectors {
            sector.thing_list.clear();
            sector.special_data = None;
            sector.sound_target = None;
        }
        for links in &mut level.blockmap.block_links {
            links.clear();
        }
    }

    loop {
        let tag = r.u8()?;
        match tag {
            TC_END => break,
            TC_MOBJ => {
                r.pad4()?;
                let raw = r.take(MOBJ_SIZE)?;
                let mobj = parse_mobj(raw)?;
                let id = MobjId(state.mobjs.len());
                let player = mobj.player;
                state.mobjs.push(mobj);
                if let Some(pi) = player {
                    state.players[pi].mo = Some(id);
                }
                state.link_thing(id);
                let (floorz, ceilingz) = {
                    let mo = &state.mobjs[id.index()];
                    let level = state.level.as_ref().expect("level exists");
                    let sector =
                        &level.sectors[level.subsectors[mo.subsector.index()].sector.index()];
                    (sector.floor_height, sector.ceiling_height)
                };
                {
                    let mo = &mut state.mobjs[id.index()];
                    mo.floorz = floorz;
                    mo.ceilingz = ceilingz;
                }
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Mobj(id),
                });
            }
            other => {
                return Err(format!("unknown thinker class {other} in C .dsg save"));
            }
        }
    }

    let sector_count = state.level.as_ref().map_or(0, |level| level.sectors.len());
    let flat_count = state.resources.flats.len();
    loop {
        let tag = r.u8()?;
        match tag {
            TC_END_SPECIALS => break,
            TC_CEILING => {
                r.pad4()?;
                let raw = r.take(CEILING_SIZE)?;
                let ceiling = parse_ceiling(raw, sector_count)?;
                let sector = ceiling.sector;
                let idx = state.ceilings.len();
                state.ceilings.push(ceiling);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Ceiling(CeilingId(idx)),
                });
                set_sector_special_data(&mut state, sector, SPECIAL_DATA_CEILING, idx);
            }
            TC_DOOR => {
                r.pad4()?;
                let raw = r.take(DOOR_SIZE)?;
                let door = parse_door(raw, sector_count)?;
                let sector = door.sector;
                let idx = state.doors.len();
                state.doors.push(door);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Door(DoorId(idx)),
                });
                set_sector_special_data(&mut state, sector, SPECIAL_DATA_DOOR, idx);
            }
            TC_FLOOR => {
                r.pad4()?;
                let raw = r.take(FLOOR_SIZE)?;
                let floor = parse_floor(raw, sector_count, flat_count)?;
                let sector = floor.sector;
                let idx = state.floors.len();
                state.floors.push(floor);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Floor(FloorId(idx)),
                });
                set_sector_special_data(&mut state, sector, SPECIAL_DATA_FLOOR, idx);
            }
            TC_PLAT => {
                r.pad4()?;
                let raw = r.take(PLAT_SIZE)?;
                let (plat, old_status) = parse_plat(raw, sector_count)?;
                let sector = plat.sector;
                let idx = state.plats.len();
                state.plats.push(plat);
                state.plat_old_status.push(old_status);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Plat(PlatId(idx)),
                });
                set_sector_special_data(&mut state, sector, SPECIAL_DATA_PLAT, idx);
            }
            TC_FLASH => {
                r.pad4()?;
                let raw = r.take(LIGHT_FLASH_SIZE)?;
                let light = parse_light_flash(raw, sector_count)?;
                let idx = state.lights.len();
                state.lights.push(light);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Light(LightId(idx)),
                });
            }
            TC_STROBE => {
                r.pad4()?;
                let raw = r.take(STROBE_SIZE)?;
                let light = parse_strobe(raw, sector_count)?;
                let idx = state.lights.len();
                state.lights.push(light);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Light(LightId(idx)),
                });
            }
            TC_GLOW => {
                r.pad4()?;
                let raw = r.take(GLOW_SIZE)?;
                let light = parse_glow(raw, sector_count)?;
                let idx = state.lights.len();
                state.lights.push(light);
                state.thinkers.push(ThinkerEntry {
                    kind: ThinkerKind::Light(LightId(idx)),
                });
            }
            other => {
                return Err(format!("unknown special class {other} in C .dsg save"));
            }
        }
    }

    if r.u8()? != TERMINATOR {
        return Err("bad C .dsg terminator (expected 0x1d)".into());
    }
    if r.remaining() != 0 {
        return Err(format!(
            "trailing {} bytes after C .dsg terminator",
            r.remaining()
        ));
    }

    state.gametic = gametic;
    state.sound.gametic = gametic;
    Ok(state)
}
