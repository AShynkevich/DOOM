// SPDX-License-Identifier: GPL-2.0-only

//! Versioned Rust-native savegames and deterministic state trace hashing.
//! Legacy C `.dsg` raw-struct saves are imported through [`crate::c_dsg`].
//!
//! `RDOOMSV2` adds save-menu metadata (description, skill, episode, map,
//! leveltime), a CRC32 trailer, sound state, level starts, line flags/tags
//! and the global `valid_count`; `RDOOMSV1` saves remain loadable. New V2
//! saves append a `FASTHIST` trailer carrying the repeated-`G_InitNew`
//! fast/Nightmare table history (`G_InitNew`'s state-speed mutations), while
//! legacy V2 payloads without the trailer still load with fresh defaults.

use doom_core::fixed::{FRACUNIT, Fixed};
use doom_core::info::{NUMMOBJTYPES, NUMSPRITES, NUMSTATES, S_SARG_PAIN2, S_SARG_RUN1, STATES};
use doom_core::map::MapThing;
use doom_core::sounds::NUMMUSIC;
use doom_core::wad::WadDirectory;

use crate::demo::parse_level_episode_map;
use crate::game::{
    GameError, GameMode, GameState, MAXPLAYERS, NUMWEAPONS, Player, PlayerState, Skill,
    ThinkerEntry, ThinkerKind, TicCmd, WP_NOCHANGE,
};
use crate::ids::*;
use crate::resources::Resources;
use crate::sound::{MAX_VOLUME, MIX_CHANNELS, SoundOrigin, map_number_from_name, music_for_level};
use crate::spec::{Button, CeilingMove, FloorMove, LightThinker, Plat, VerticalDoor};

const MAGIC_V1: &[u8; 8] = b"RDOOMSV1";
const MAGIC_V2: &[u8; 8] = b"RDOOMSV2";
const V2_FAST_TRAILER: &[u8; 8] = b"FASTHIST";
const SARG_TIC_STATES: usize = S_SARG_PAIN2 - S_SARG_RUN1 + 1;
const MAX_SARG_TICS: i32 = 1_000_000;
/// Inert pointer-like markers (`sector_t::specialdata` / `line_t::specialdata`)
/// are never dereferenced by the Rust simulation; cap them at a 24-bit token.
const MAX_SPECIAL_DATA: usize = 0x00ff_ffff;
const MAX_SAVE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DESCRIPTION_BYTES: usize = 1024;
const MAX_STRING_BYTES: usize = 4096;
const MAX_MOBJS: usize = 500_000;
const MAX_THINKERS: usize = 1_000_000;
const MAX_SPECIALS: usize = 100_000;
const MAX_LINKS: usize = 1_000_000;

struct Writer(Vec<u8>);
impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn fixed(&mut self, v: Fixed) {
        self.i32(v);
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }
    fn opt_str(&mut self, s: &Option<String>) {
        match s {
            Some(v) => {
                self.bool(true);
                self.str(v);
            }
            None => self.bool(false),
        }
    }
    fn opt_mobj(&mut self, v: Option<MobjId>) {
        self.i32(v.map_or(-1, |id| id.0 as i32));
    }
    fn opt_usize(&mut self, v: Option<usize>) {
        self.i32(v.map_or(-1, |x| x as i32));
    }
    fn map_thing(&mut self, thing: &MapThing) {
        self.i16(thing.x);
        self.i16(thing.y);
        self.i16(thing.angle);
        self.i16(thing.thing_type);
        self.i16(thing.options);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "save offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("unexpected end of save".into());
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, String> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid boolean byte {other} in save")),
        }
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn fixed(&mut self) -> Result<Fixed, String> {
        self.i32()
    }
    fn str(&mut self, max_len: usize, what: &str) -> Result<String, String> {
        let n = self.u32()? as usize;
        if n > max_len {
            return Err(format!("save {what} length {n} exceeds limit {max_len}"));
        }
        let b = self.take(n)?;
        std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| format!("bad utf8 in save {what}"))
    }
    fn opt_str(&mut self, max_len: usize, what: &str) -> Result<Option<String>, String> {
        if self.bool()? {
            Ok(Some(self.str(max_len, what)?))
        } else {
            Ok(None)
        }
    }
    fn opt_index(&mut self) -> Result<Option<usize>, String> {
        let v = self.i32()?;
        Ok(if v < 0 { None } else { Some(v as usize) })
    }
    fn opt_mobj_checked(
        &mut self,
        mobj_count: usize,
        what: &str,
    ) -> Result<Option<MobjId>, String> {
        match self.opt_index()? {
            Some(idx) if idx < mobj_count => Ok(Some(MobjId(idx))),
            Some(idx) => Err(format!(
                "save {what} mobj id {idx} out of range 0..{mobj_count}"
            )),
            None => Ok(None),
        }
    }
    fn opt_usize(&mut self) -> Result<Option<usize>, String> {
        match self.opt_index()? {
            Some(v) if v > MAX_SPECIAL_DATA => Err(format!(
                "special_data value {v} exceeds limit {MAX_SPECIAL_DATA} in save"
            )),
            other => Ok(other),
        }
    }
    fn count(&mut self, max: usize, what: &str) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(format!("save {what} count {n} exceeds limit {max}"));
        }
        if n > self.remaining() {
            return Err(format!(
                "save {what} count {n} exceeds remaining {} bytes",
                self.remaining()
            ));
        }
        Ok(n)
    }
    fn map_thing(&mut self) -> Result<MapThing, String> {
        Ok(MapThing {
            x: self.i16()?,
            y: self.i16()?,
            angle: self.i16()?,
            thing_type: self.i16()?,
            options: self.i16()?,
        })
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn game_mode_from_byte(byte: u8) -> Result<GameMode, String> {
    match byte {
        0 => Ok(GameMode::Shareware),
        1 => Ok(GameMode::Registered),
        2 => Ok(GameMode::Commercial),
        3 => Ok(GameMode::Retail),
        4 => Ok(GameMode::Indetermined),
        _ => Err(format!("invalid game mode {byte} in save")),
    }
}

fn game_mode_byte(mode: GameMode) -> u8 {
    match mode {
        GameMode::Shareware => 0,
        GameMode::Registered => 1,
        GameMode::Commercial => 2,
        GameMode::Retail => 3,
        GameMode::Indetermined => 4,
    }
}

fn skill_from_byte(byte: u8) -> Result<Skill, String> {
    match byte {
        0 => Ok(Skill::Baby),
        1 => Ok(Skill::Easy),
        2 => Ok(Skill::Medium),
        3 => Ok(Skill::Hard),
        4 => Ok(Skill::Nightmare),
        _ => Err(format!("invalid skill {byte} in save")),
    }
}

fn skill_byte(skill: Skill) -> u8 {
    match skill {
        Skill::Baby => 0,
        Skill::Easy => 1,
        Skill::Medium => 2,
        Skill::Hard => 3,
        Skill::Nightmare => 4,
    }
}

fn vec_capacity(count: usize) -> usize {
    count.min(4096)
}

/// Save-menu metadata returned by [`load_save_meta`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveMeta {
    pub description: String,
    pub skill: Skill,
    pub episode: u32,
    pub map: u32,
    /// Level time in 35 Hz tics (`leveltime`).
    pub time: i32,
}

struct MetaPrefix {
    description: String,
    skill: Skill,
    episode: u32,
    map: u32,
    time: i32,
}

fn read_meta_prefix(r: &mut Reader<'_>) -> Result<MetaPrefix, String> {
    let description = r.str(MAX_DESCRIPTION_BYTES, "description")?;
    let skill = skill_from_byte(r.u8()?)?;
    let episode = u32::from(r.u8()?);
    let map = u32::from(r.u8()?);
    if !(1..=4).contains(&episode) || !(1..=32).contains(&map) {
        return Err(format!("invalid save metadata episode/map {episode}/{map}"));
    }
    let time = r.i32()?;
    if time < 0 {
        return Err(format!("invalid negative leveltime {time} in save"));
    }
    Ok(MetaPrefix {
        description,
        skill,
        episode,
        map,
        time,
    })
}

impl GameState {
    /// Deterministic FNV-1a hash of simulation state for regression traces.
    pub fn trace_hash(&self) -> u64 {
        self.trace_hash_inner(true)
    }

    /// Like [`GameState::trace_hash`], but excludes the presentation-only
    /// `M_Random` index (status bar/sound pitch), which can legitimately
    /// differ between network clients with different local listeners.
    /// Gameplay RNG (`P_Random`), players, mobjs and world state are included.
    pub fn gameplay_hash(&self) -> u64 {
        self.trace_hash_inner(false)
    }

    fn trace_hash_inner(&self, include_m_random: bool) -> u64 {
        fn mix(h: &mut u64, v: u64) {
            for b in v.to_le_bytes() {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        mix(&mut h, self.leveltime as u32 as u64);
        if include_m_random {
            mix(&mut h, self.rng.rnd_index() as u64);
        }
        mix(&mut h, self.rng.prnd_index() as u64);
        mix(&mut h, self.totalkills as u32 as u64);
        mix(&mut h, self.totalitems as u32 as u64);
        mix(&mut h, self.totalsecret as u32 as u64);
        for i in 0..MAXPLAYERS {
            let p = &self.players[i];
            mix(&mut h, self.player_in_game[i] as u64);
            mix(&mut h, p.player_state as u64);
            mix(&mut h, p.health as u32 as u64);
            mix(&mut h, p.armor_points as u32 as u64);
            mix(&mut h, p.armor_type as u32 as u64);
            for a in p.ammo {
                mix(&mut h, a as u32 as u64);
            }
            for w in p.weapon_owned {
                mix(&mut h, w as u64);
            }
            mix(&mut h, p.ready_weapon as u64);
            mix(&mut h, p.pending_weapon as u64);
            mix(&mut h, p.kill_count as u32 as u64);
            mix(&mut h, p.item_count as u32 as u64);
            mix(&mut h, p.secret_count as u32 as u64);
            if let Some(id) = p.mo {
                mix(&mut h, self.mobjs[id.index()].x as u32 as u64);
                mix(&mut h, self.mobjs[id.index()].y as u32 as u64);
                mix(&mut h, self.mobjs[id.index()].z as u32 as u64);
                mix(&mut h, self.mobjs[id.index()].angle as u64);
                mix(&mut h, self.mobjs[id.index()].state as u64);
            }
        }
        for mo in &self.mobjs {
            mix(&mut h, mo.removed as u64);
            mix(&mut h, mo.mobj_type as u64);
            mix(&mut h, mo.x as u32 as u64);
            mix(&mut h, mo.y as u32 as u64);
            mix(&mut h, mo.z as u32 as u64);
            mix(&mut h, mo.angle as u64);
            mix(&mut h, mo.state as u64);
            mix(&mut h, mo.tics as u32 as u64);
            mix(&mut h, mo.health as u32 as u64);
            mix(&mut h, mo.flags as u64);
            mix(&mut h, mo.momx as u32 as u64);
            mix(&mut h, mo.momy as u32 as u64);
            mix(&mut h, mo.momz as u32 as u64);
        }
        if let Some(level) = &self.level {
            for s in &level.sectors {
                mix(&mut h, s.floor_height as u32 as u64);
                mix(&mut h, s.ceiling_height as u32 as u64);
                mix(&mut h, s.floor_pic as u64);
                mix(&mut h, s.ceiling_pic as u64);
                mix(&mut h, s.light_level as u16 as u64);
                mix(&mut h, s.special as u16 as u64);
            }
            for l in &level.lines {
                mix(&mut h, l.special as u16 as u64);
                mix(&mut h, l.dx as u32 as u64);
                mix(&mut h, l.dy as u32 as u64);
            }
            for sd in &level.sides {
                mix(&mut h, sd.top_texture as u64);
                mix(&mut h, sd.mid_texture as u64);
                mix(&mut h, sd.bottom_texture as u64);
                mix(&mut h, sd.texture_offset as u32 as u64);
                mix(&mut h, sd.row_offset as u32 as u64);
            }
        }
        h
    }

    /// Serialize the full dynamic game state as `RDOOMSV2` with an empty
    /// description.
    pub fn save_to_bytes(&self) -> Result<Vec<u8>, GameError> {
        self.save_to_bytes_with_description("")
    }

    /// Serialize the full dynamic game state as `RDOOMSV2` with save-menu
    /// description metadata.
    pub fn save_to_bytes_with_description(&self, description: &str) -> Result<Vec<u8>, GameError> {
        let level = self
            .level
            .as_ref()
            .ok_or_else(|| GameError::Invalid("no level to save".into()))?;
        if description.len() > MAX_DESCRIPTION_BYTES {
            return Err(GameError::Invalid(format!(
                "save description length {} exceeds limit {MAX_DESCRIPTION_BYTES}",
                description.len()
            )));
        }
        let (episode, map) = parse_level_episode_map(&level.name).ok_or_else(|| {
            GameError::Invalid(format!(
                "cannot derive save metadata episode/map from level name {}",
                level.name
            ))
        })?;
        if !(1..=4).contains(&episode) || !(1..=32).contains(&map) {
            return Err(GameError::Invalid(format!(
                "unsupported level metadata episode/map {episode}/{map} for {}",
                level.name
            )));
        }
        if self.leveltime < 0 {
            return Err(GameError::Invalid(format!(
                "cannot save negative leveltime {}",
                self.leveltime
            )));
        }
        let mut w = Writer(Vec::new());
        w.0.extend_from_slice(MAGIC_V2);
        w.str(description);
        w.u8(skill_byte(self.skill));
        w.u8(episode);
        w.u8(map);
        w.i32(self.leveltime);
        self.write_core_payload(&mut w, level);
        self.write_v2_extras(&mut w, level);
        let checksum = crc32(&w.0);
        w.u32(checksum);
        Ok(w.0)
    }

    /// Pre-V2 writer used only by tests to verify `RDOOMSV1` load
    /// compatibility.
    #[cfg(test)]
    fn save_to_bytes_v1(&self) -> Result<Vec<u8>, GameError> {
        let level = self
            .level
            .as_ref()
            .ok_or_else(|| GameError::Invalid("no level to save".into()))?;
        let mut w = Writer(Vec::new());
        w.0.extend_from_slice(MAGIC_V1);
        self.write_core_payload(&mut w, level);
        Ok(w.0)
    }

    fn write_core_payload(&self, w: &mut Writer, level: &crate::level::Level) {
        w.str(&level.name);
        w.u8(game_mode_byte(self.game_mode));
        w.u8(skill_byte(self.skill));
        w.i32(self.deathmatch);
        w.bool(self.netgame);
        w.bool(self.nomonsters);
        w.bool(self.respawn_parm);
        w.bool(self.fast_parm);
        w.bool(self.respawn_monsters);
        w.bool(self.paused);
        w.bool(self.level_completed);
        w.bool(self.secret_exit);
        w.bool(self.on_ground);
        w.u8(self.console_player as u8);
        for &b in &self.player_in_game {
            w.bool(b);
        }
        w.i32(self.leveltime);
        w.i32(self.totalkills);
        w.i32(self.totalitems);
        w.i32(self.totalsecret);
        w.u8(self.rng.rnd_index());
        w.u8(self.rng.prnd_index());
        for p in &self.players {
            w.opt_mobj(p.mo);
            w.u8(match p.player_state {
                PlayerState::Live => 0,
                PlayerState::Dead => 1,
                PlayerState::Reborn => 2,
            });
            w.u8(p.cmd.forward_move as u8);
            w.u8(p.cmd.side_move as u8);
            w.i16(p.cmd.angle_turn);
            w.i16(p.cmd.consistancy);
            w.u8(p.cmd.chat_char);
            w.u8(p.cmd.buttons);
            w.fixed(p.view_z);
            w.fixed(p.view_height);
            w.fixed(p.delta_view_height);
            w.fixed(p.bob);
            w.i32(p.health);
            w.i32(p.armor_points);
            w.i32(p.armor_type);
            for v in p.powers {
                w.i32(v);
            }
            for v in p.cards {
                w.bool(v);
            }
            w.bool(p.backpack);
            for v in p.frags {
                w.i32(v);
            }
            w.u8(p.ready_weapon as u8);
            w.u8(p.pending_weapon as u8);
            for v in p.weapon_owned {
                w.bool(v);
            }
            for v in p.ammo {
                w.i32(v);
            }
            for v in p.max_ammo {
                w.i32(v);
            }
            w.bool(p.attack_down);
            w.bool(p.use_down);
            w.i32(p.cheats);
            w.i32(p.refire);
            w.i32(p.kill_count);
            w.i32(p.item_count);
            w.i32(p.secret_count);
            w.opt_str(&p.message);
            w.i32(p.damage_count);
            w.i32(p.bonus_count);
            w.opt_mobj(p.attacker);
            w.i32(p.extra_light);
            w.i32(p.fixed_colormap);
            w.i32(p.colormap);
            for ps in p.psprites {
                w.opt_usize(ps.state);
                w.i32(ps.tics);
                w.fixed(ps.sx);
                w.fixed(ps.sy);
            }
            w.bool(p.did_secret);
        }
        w.u32(self.mobjs.len() as u32);
        for mo in &self.mobjs {
            w.fixed(mo.x);
            w.fixed(mo.y);
            w.fixed(mo.z);
            w.u32(mo.angle);
            w.u32(mo.sprite as u32);
            w.i32(mo.frame);
            w.u32(mo.subsector.0 as u32);
            w.fixed(mo.floorz);
            w.fixed(mo.ceilingz);
            w.fixed(mo.radius);
            w.fixed(mo.height);
            w.fixed(mo.momx);
            w.fixed(mo.momy);
            w.fixed(mo.momz);
            w.i32(mo.valid_count);
            w.u32(mo.mobj_type as u32);
            w.u32(mo.state as u32);
            w.i32(mo.tics);
            w.u32(mo.flags);
            w.i32(mo.health);
            w.i32(mo.movedir);
            w.i32(mo.movecount);
            w.opt_mobj(mo.target);
            w.i32(mo.reactiontime);
            w.i32(mo.threshold);
            w.opt_usize(mo.player);
            w.i32(mo.lastlook);
            w.map_thing(&mo.spawnpoint);
            w.opt_mobj(mo.tracer);
            w.bool(mo.removed);
        }
        w.u32(self.thinkers.len() as u32);
        for t in &self.thinkers {
            match t.kind {
                ThinkerKind::Mobj(id) => {
                    w.u8(0);
                    w.u32(id.0 as u32);
                }
                ThinkerKind::Door(id) => {
                    w.u8(1);
                    w.u32(id.0 as u32);
                }
                ThinkerKind::Plat(id) => {
                    w.u8(2);
                    w.u32(id.0 as u32);
                }
                ThinkerKind::Floor(id) => {
                    w.u8(3);
                    w.u32(id.0 as u32);
                }
                ThinkerKind::Ceiling(id) => {
                    w.u8(4);
                    w.u32(id.0 as u32);
                }
                ThinkerKind::Light(id) => {
                    w.u8(5);
                    w.u32(id.0 as u32);
                }
            }
        }
        w.u32(self.doors.len() as u32);
        for d in &self.doors {
            w.u32(d.sector.0 as u32);
            w.i32(d.kind);
            w.fixed(d.top_height);
            w.fixed(d.speed);
            w.i32(d.direction);
            w.i32(d.top_wait);
            w.i32(d.top_countdown);
            w.bool(d.removed);
        }
        w.u32(self.plats.len() as u32);
        for p in &self.plats {
            w.u32(p.sector.0 as u32);
            w.i32(p.kind);
            w.fixed(p.speed);
            w.fixed(p.low);
            w.fixed(p.high);
            w.i32(p.wait);
            w.i32(p.count);
            w.i32(p.status);
            w.bool(p.crush);
            w.i32(p.tag);
            w.bool(p.removed);
        }
        w.u32(self.floors.len() as u32);
        for f in &self.floors {
            w.u32(f.sector.0 as u32);
            w.i32(f.kind);
            w.bool(f.crush);
            w.i32(f.direction);
            w.i16(f.newspecial);
            w.u32(f.texture as u32);
            w.fixed(f.dest_height);
            w.fixed(f.speed);
            w.bool(f.removed);
        }
        w.u32(self.ceilings.len() as u32);
        for c in &self.ceilings {
            w.u32(c.sector.0 as u32);
            w.i32(c.kind);
            w.fixed(c.bottom_height);
            w.fixed(c.top_height);
            w.fixed(c.speed);
            w.bool(c.crush);
            w.i32(c.direction);
            w.i32(c.tag);
            w.i32(c.old_direction);
            w.bool(c.removed);
        }
        w.u32(self.lights.len() as u32);
        for l in &self.lights {
            w.u32(l.sector.0 as u32);
            w.i32(l.kind);
            w.i32(l.count);
            w.i32(l.max_light);
            w.i32(l.min_light);
            w.i32(l.maxtime);
            w.i32(l.mintime);
            w.i32(l.darktime);
            w.i32(l.brighttime);
            w.i32(l.direction);
            w.bool(l.removed);
        }
        w.u32(self.buttons.len() as u32);
        for b in &self.buttons {
            w.u32(b.slot as u32);
            w.u32(b.line.0 as u32);
            w.u8(b.where_);
            w.u32(b.btexture as u32);
            w.i32(b.timer);
            match b.sound_org {
                Some(SoundOrigin::Sector(id)) => {
                    w.bool(true);
                    w.u32(id.0 as u32);
                }
                _ => w.bool(false),
            }
        }
        for s in &level.sectors {
            w.fixed(s.floor_height);
            w.fixed(s.ceiling_height);
            w.u32(s.floor_pic as u32);
            w.u32(s.ceiling_pic as u32);
            w.i16(s.light_level);
            w.i16(s.special);
            w.i16(s.tag);
            w.i32(s.sound_traversed);
            w.opt_mobj(s.sound_target);
            w.i32(s.valid_count);
            w.u32(s.thing_list.len() as u32);
            for id in &s.thing_list {
                w.u32(id.0 as u32);
            }
            w.opt_usize(s.special_data);
        }
        for l in &level.lines {
            w.i16(l.special);
            w.i32(l.valid_count);
        }
        for sd in &level.sides {
            w.fixed(sd.texture_offset);
            w.fixed(sd.row_offset);
            w.u32(sd.top_texture as u32);
            w.u32(sd.bottom_texture as u32);
            w.u32(sd.mid_texture as u32);
        }
        for list in &level.blockmap.block_links {
            w.u32(list.len() as u32);
            for id in list {
                w.u32(id.0 as u32);
            }
        }
        w.u32(self.ique_head as u32);
        w.u32(self.ique_tail as u32);
        for q in &self.ique {
            match q {
                Some((mt, t)) => {
                    w.bool(true);
                    w.map_thing(mt);
                    w.i32(*t);
                }
                None => w.bool(false),
            }
        }
    }

    fn write_v2_extras(&self, w: &mut Writer, level: &crate::level::Level) {
        w.i32(self.sound.map_number);
        w.i32(self.sound.gametic);
        w.i32(self.sound.sfx_volume);
        w.i32(self.sound.music_volume);
        w.u32(self.sound.num_channels as u32);
        w.i32(self.sound.mus_playing.map_or(-1, |id| id as i32));
        w.bool(self.sound.mus_paused);
        w.i32(self.valid_count);
        for start in &self.player_starts {
            match start {
                Some(mt) => {
                    w.bool(true);
                    w.map_thing(mt);
                }
                None => w.bool(false),
            }
        }
        w.u32(self.deathmatch_starts.len() as u32);
        for mt in &self.deathmatch_starts {
            w.map_thing(mt);
        }
        for l in &level.lines {
            w.u16(l.flags);
            w.i16(l.tag);
            w.opt_usize(l.special_data);
        }
        w.i32(self.gametic);
        w.i32(self.gameepisode);
        w.i32(self.gamemap);
        w.u32(self.braintargets.len() as u32);
        for id in &self.braintargets {
            w.u32(id.0 as u32);
        }
        w.u32(self.braintargeton as u32);
        w.bool(self.brain_spit_easy);
        w.u32(self.line_specials.len() as u32);
        for id in &self.line_specials {
            w.u32(id.0 as u32);
        }
        w.u32(self.plat_old_status.len() as u32);
        for &status in &self.plat_old_status {
            w.i32(status);
        }
        self.write_v2_fast_history(w);
    }

    fn write_v2_fast_history(&self, w: &mut Writer) {
        w.0.extend_from_slice(V2_FAST_TRAILER);
        let sarg = self.sarg_state_tics_slice();
        w.u32(sarg.len() as u32);
        for &tics in sarg {
            w.i32(tics);
        }
        for speed in self.shot_speeds_array() {
            w.fixed(speed);
        }
        w.u8(skill_byte(self.init_new_skill_value()));
        w.bool(self.fast_init_pending_value());
    }

    /// Restore a save produced by [`GameState::save_to_bytes`] (V1 or V2)
    /// using the same IWAD/resources. Legacy C `.dsg` saves are intentionally
    /// rejected here; use [`GameState::load_save_with_mode`] to dispatch both
    /// formats (or [`crate::c_dsg::import_c_dsg`] directly).
    pub fn load_save(
        wad: &WadDirectory,
        resources: Resources,
        data: &[u8],
    ) -> Result<GameState, GameError> {
        Self::load_save_inner(wad, resources, data).map_err(GameError::Invalid)
    }

    /// Load a save, dispatching `RDOOMSV1`/`RDOOMSV2` and legacy C
    /// `.dsg` files.
    ///
    /// For Rust saves the extra parameters are ignored (the payload stores
    /// its own mode, console player and gametic). For C `.dsg` files the
    /// format has no mode/console-player/gametic fields, so `game_mode`,
    /// `console_player` and `gametic` are supplied by the caller; see
    /// [`crate::c_dsg::import_c_dsg`] for the complete list of state the C
    /// format does not store.
    pub fn load_save_with_mode(
        wad: &WadDirectory,
        resources: Resources,
        data: &[u8],
        game_mode: GameMode,
        console_player: usize,
        gametic: i32,
    ) -> Result<GameState, GameError> {
        if data.len() >= 8 && (&data[..8] == MAGIC_V1 || &data[..8] == MAGIC_V2) {
            Self::load_save(wad, resources, data)
        } else if crate::c_dsg::is_c_dsg(data) {
            crate::c_dsg::import_c_dsg(wad, resources, game_mode, console_player, gametic, data)
        } else {
            Err(GameError::Invalid(
                "not a RDOOMSV1/RDOOMSV2/C .dsg save".into(),
            ))
        }
    }

    #[allow(clippy::field_reassign_with_default, clippy::needless_range_loop)]
    fn load_save_inner(
        wad: &WadDirectory,
        resources: Resources,
        data: &[u8],
    ) -> Result<GameState, String> {
        if data.len() < 8 {
            return Err("save shorter than 8-byte magic".into());
        }
        if data.len() > MAX_SAVE_BYTES {
            return Err(format!(
                "save length {} exceeds limit {MAX_SAVE_BYTES}",
                data.len()
            ));
        }
        match &data[..8] {
            magic if magic == MAGIC_V1 => {
                let mut r = Reader::new(data);
                r.take(8)?;
                let mut state = read_core_payload(&mut r, wad, resources, None)?;
                if r.remaining() != 0 {
                    return Err(format!(
                        "trailing {} bytes after RDOOMSV1 save",
                        r.remaining()
                    ));
                }
                // V1 predates sound/start/valid_count serialization. Rebuild
                // the missing state from the loaded map and reset transient
                // valid_count markers so they cannot collide with the new
                // global counter.
                let (level_name, mode) = {
                    let level = state
                        .level
                        .as_ref()
                        .ok_or_else(|| "save missing level".to_string())?;
                    (level.name.clone(), state.game_mode)
                };
                state.sound.map_number = map_number_from_name(&level_name);
                state.sound.start_level();
                state
                    .sound
                    .change_music(music_for_level(mode, &level_name), true);
                reconstruct_level_starts(&mut state);
                reconstruct_v1_extras(&mut state);
                reset_valid_counts(&mut state);
                Ok(state)
            }
            magic if magic == MAGIC_V2 => {
                let body_len = data
                    .len()
                    .checked_sub(4)
                    .ok_or_else(|| "RDOOMSV2 save too short for checksum".to_string())?;
                if body_len < 8 {
                    return Err("RDOOMSV2 save too short for checksum".into());
                }
                let body = &data[..body_len];
                let expected = u32::from_le_bytes([
                    data[body_len],
                    data[body_len + 1],
                    data[body_len + 2],
                    data[body_len + 3],
                ]);
                let actual = crc32(body);
                if actual != expected {
                    return Err(format!(
                        "RDOOMSV2 checksum mismatch (stored {expected:#010x}, computed {actual:#010x})"
                    ));
                }
                let mut r = Reader::new(body);
                r.take(8)?;
                let meta = read_meta_prefix(&mut r)?;
                let mut state = read_core_payload(&mut r, wad, resources, Some(&meta))?;
                read_v2_extras(&mut r, &mut state)?;
                if r.remaining() != 0 {
                    return Err(format!(
                        "trailing {} bytes after RDOOMSV2 save",
                        r.remaining()
                    ));
                }
                verify_meta_matches(&state, &meta)?;
                Ok(state)
            }
            _ => Err("not a RDOOMSV1/RDOOMSV2 save".into()),
        }
    }
}

fn reconstruct_level_starts(state: &mut GameState) {
    let Some(level) = &state.level else {
        return;
    };
    let mut player_starts = [None; MAXPLAYERS];
    let mut deathmatch_starts = Vec::new();
    for thing in &level.map_things {
        if thing.thing_type == 11 {
            if deathmatch_starts.len() < crate::game::MAX_DEATHMATCH_STARTS {
                deathmatch_starts.push(*thing);
            }
        } else if (1..=4).contains(&thing.thing_type) {
            player_starts[(thing.thing_type - 1) as usize] = Some(*thing);
        }
    }
    state.player_starts = player_starts;
    state.deathmatch_starts = deathmatch_starts;
}

fn reconstruct_v1_extras(state: &mut GameState) {
    let Some(level) = state.level.as_ref() else {
        return;
    };
    if let Some((episode, map)) = parse_level_episode_map(&level.name) {
        state.gameepisode = i32::from(episode);
        state.gamemap = i32::from(map);
    }
    state.line_specials = level
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.special == 48)
        .map(|(i, _)| LineId(i))
        .collect();
    state.plat_old_status = state.plats.iter().map(|p| p.status).collect();
}

fn reset_valid_counts(state: &mut GameState) {
    state.valid_count = 1;
    for mo in &mut state.mobjs {
        mo.valid_count = 0;
    }
    if let Some(level) = state.level.as_mut() {
        for line in &mut level.lines {
            line.valid_count = 0;
        }
        for sector in &mut level.sectors {
            sector.valid_count = 0;
        }
    }
}

fn verify_meta_matches(state: &GameState, meta: &MetaPrefix) -> Result<(), String> {
    let level = state
        .level
        .as_ref()
        .ok_or_else(|| "save missing level".to_string())?;
    let (episode, map) = parse_level_episode_map(&level.name)
        .ok_or_else(|| format!("save level name {} is not E#M#/MAP##", level.name))?;
    if meta.episode != u32::from(episode) || meta.map != u32::from(map) {
        return Err(format!(
            "save metadata level {}/{} does not match map {}",
            meta.episode, meta.map, level.name
        ));
    }
    if state.skill != meta.skill {
        return Err("save metadata skill does not match payload".into());
    }
    if state.leveltime != meta.time {
        return Err("save metadata time does not match payload".into());
    }
    Ok(())
}

#[allow(clippy::field_reassign_with_default, clippy::needless_range_loop)]
fn read_core_payload(
    r: &mut Reader<'_>,
    wad: &WadDirectory,
    resources: Resources,
    meta: Option<&MetaPrefix>,
) -> Result<GameState, String> {
    let map_name = r.str(MAX_STRING_BYTES, "map name")?;
    if map_name.is_empty() {
        return Err("empty map name in save".into());
    }
    let mode = game_mode_from_byte(r.u8()?)?;
    let skill = skill_from_byte(r.u8()?)?;
    if let Some(meta) = meta
        && meta.skill != skill
    {
        return Err("save metadata skill does not match payload".into());
    }
    let mut state = GameState::new(resources, mode, skill);
    let mut level = crate::level::Level::load(wad, &state.resources, &map_name)
        .map_err(|e| format!("failed to load saved map {map_name}: {e}"))?;
    let sector_count = level.sectors.len();
    let line_count = level.lines.len();
    let flat_count = state.resources.flats.len();
    let texture_count = state.resources.textures.len();

    state.deathmatch = r.i32()?;
    if !(0..=2).contains(&state.deathmatch) {
        return Err(format!(
            "invalid deathmatch value {} in save",
            state.deathmatch
        ));
    }
    state.netgame = r.bool()?;
    state.nomonsters = r.bool()?;
    state.respawn_parm = r.bool()?;
    state.fast_parm = r.bool()?;
    state.respawn_monsters = r.bool()?;
    state.paused = r.bool()?;
    state.level_completed = r.bool()?;
    state.secret_exit = r.bool()?;
    state.on_ground = r.bool()?;
    state.console_player = usize::from(r.u8()?);
    if state.console_player >= MAXPLAYERS {
        return Err(format!(
            "invalid console_player {} in save",
            state.console_player
        ));
    }
    for b in &mut state.player_in_game {
        *b = r.bool()?;
    }
    if !state.player_in_game[state.console_player] {
        return Err("save console_player is not in player_in_game".into());
    }
    state.leveltime = r.i32()?;
    if state.leveltime < 0 {
        return Err(format!(
            "invalid negative leveltime {} in save",
            state.leveltime
        ));
    }
    state.totalkills = r.i32()?;
    state.totalitems = r.i32()?;
    state.totalsecret = r.i32()?;
    if state.totalkills < 0 || state.totalitems < 0 || state.totalsecret < 0 {
        return Err("negative level totals in save".into());
    }
    let rnd = r.u8()?;
    let prnd = r.u8()?;
    state.rng.clear();
    for _ in 0..prnd {
        let _ = state.rng.p_random();
    }
    for _ in 0..rnd {
        let _ = state.rng.m_random();
    }

    for i in 0..MAXPLAYERS {
        let mut p = Player::default();
        p.mo = r.opt_index()?.map(MobjId);
        p.player_state = match r.u8()? {
            0 => PlayerState::Live,
            1 => PlayerState::Dead,
            2 => PlayerState::Reborn,
            other => return Err(format!("invalid player_state {other} in save")),
        };
        p.cmd = TicCmd {
            forward_move: r.u8()? as i8,
            side_move: r.u8()? as i8,
            angle_turn: r.i16()?,
            consistancy: r.i16()?,
            chat_char: r.u8()?,
            buttons: r.u8()?,
        };
        p.view_z = r.fixed()?;
        p.view_height = r.fixed()?;
        p.delta_view_height = r.fixed()?;
        p.bob = r.fixed()?;
        p.health = r.i32()?;
        p.armor_points = r.i32()?;
        p.armor_type = r.i32()?;
        for v in &mut p.powers {
            *v = r.i32()?;
        }
        for v in &mut p.cards {
            *v = r.bool()?;
        }
        p.backpack = r.bool()?;
        for v in &mut p.frags {
            *v = r.i32()?;
        }
        p.ready_weapon = usize::from(r.u8()?);
        if p.ready_weapon >= NUMWEAPONS {
            return Err(format!("invalid ready_weapon {} in save", p.ready_weapon));
        }
        p.pending_weapon = usize::from(r.u8()?);
        if p.pending_weapon >= NUMWEAPONS && p.pending_weapon != WP_NOCHANGE {
            return Err(format!(
                "invalid pending_weapon {} in save",
                p.pending_weapon
            ));
        }
        for v in &mut p.weapon_owned {
            *v = r.bool()?;
        }
        for v in &mut p.ammo {
            *v = r.i32()?;
        }
        for v in &mut p.max_ammo {
            *v = r.i32()?;
        }
        p.attack_down = r.bool()?;
        p.use_down = r.bool()?;
        p.cheats = r.i32()?;
        p.refire = r.i32()?;
        p.kill_count = r.i32()?;
        p.item_count = r.i32()?;
        p.secret_count = r.i32()?;
        p.message = r.opt_str(MAX_STRING_BYTES, "player message")?;
        p.damage_count = r.i32()?;
        p.bonus_count = r.i32()?;
        p.attacker = r.opt_index()?.map(MobjId);
        p.extra_light = r.i32()?;
        p.fixed_colormap = r.i32()?;
        p.colormap = r.i32()?;
        for ps in &mut p.psprites {
            ps.state = match r.opt_index()? {
                Some(idx) if idx < NUMSTATES => Some(idx),
                Some(idx) => return Err(format!("invalid psprite state {idx} in save")),
                None => None,
            };
            ps.tics = r.i32()?;
            ps.sx = r.fixed()?;
            ps.sy = r.fixed()?;
        }
        p.did_secret = r.bool()?;
        state.players[i] = p;
    }

    let mobj_count = r.count(MAX_MOBJS, "mobj")?;
    for p in &state.players {
        if let Some(id) = p.mo
            && id.index() >= mobj_count
        {
            return Err(format!("save player mo id {} out of range", id.index()));
        }
        if let Some(id) = p.attacker
            && id.index() >= mobj_count
        {
            return Err(format!(
                "save player attacker id {} out of range",
                id.index()
            ));
        }
    }
    state.mobjs = Vec::with_capacity(vec_capacity(mobj_count));
    let subsector_count = level.subsectors.len();
    for _ in 0..mobj_count {
        let x = r.fixed()?;
        let y = r.fixed()?;
        let z = r.fixed()?;
        let angle = r.u32()?;
        let sprite = r.u32()? as usize;
        if sprite >= NUMSPRITES {
            return Err(format!("invalid mobj sprite {sprite} in save"));
        }
        let frame = r.i32()?;
        let subsector = SubSectorId(r.u32()? as usize);
        if subsector.index() >= subsector_count {
            return Err(format!(
                "invalid mobj subsector {} in save",
                subsector.index()
            ));
        }
        let floorz = r.fixed()?;
        let ceilingz = r.fixed()?;
        let radius = r.fixed()?;
        let height = r.fixed()?;
        let momx = r.fixed()?;
        let momy = r.fixed()?;
        let momz = r.fixed()?;
        let valid_count = r.i32()?;
        let mobj_type = r.u32()? as usize;
        if mobj_type >= NUMMOBJTYPES {
            return Err(format!("invalid mobj_type {mobj_type} in save"));
        }
        let mobj_state = r.u32()? as usize;
        if mobj_state >= NUMSTATES {
            return Err(format!("invalid mobj state {mobj_state} in save"));
        }
        let tics = r.i32()?;
        let flags = r.u32()?;
        let health = r.i32()?;
        let movedir = r.i32()?;
        if !(0..=8).contains(&movedir) {
            return Err(format!("invalid mobj movedir {movedir} in save"));
        }
        let movecount = r.i32()?;
        let target = r.opt_mobj_checked(mobj_count, "mobj target")?;
        let reactiontime = r.i32()?;
        let threshold = r.i32()?;
        let player = match r.opt_index()? {
            Some(idx) if idx < MAXPLAYERS => Some(idx),
            Some(idx) => return Err(format!("invalid mobj player index {idx} in save")),
            None => None,
        };
        let lastlook = r.i32()?;
        if !(0..=3).contains(&lastlook) {
            return Err(format!("invalid mobj lastlook {lastlook} in save"));
        }
        let spawnpoint = r.map_thing()?;
        let tracer = r.opt_mobj_checked(mobj_count, "mobj tracer")?;
        let removed = r.bool()?;
        state.mobjs.push(crate::game::Mobj {
            x,
            y,
            z,
            angle,
            sprite,
            frame,
            subsector,
            floorz,
            ceilingz,
            radius,
            height,
            momx,
            momy,
            momz,
            valid_count,
            mobj_type,
            state: mobj_state,
            tics,
            flags,
            health,
            movedir,
            movecount,
            target,
            reactiontime,
            threshold,
            player,
            lastlook,
            spawnpoint,
            tracer,
            removed,
        });
    }

    let thinker_count = r.count(MAX_THINKERS, "thinker")?;
    let mut raw_thinkers = Vec::with_capacity(vec_capacity(thinker_count));
    for _ in 0..thinker_count {
        let tag = r.u8()?;
        if tag > 5 {
            return Err(format!("invalid thinker tag {tag} in save"));
        }
        let idx = r.u32()? as usize;
        raw_thinkers.push((tag, idx));
    }

    let door_count = r.count(MAX_SPECIALS, "door")?;
    state.doors = Vec::with_capacity(vec_capacity(door_count));
    for _ in 0..door_count {
        let sector = SectorId(r.u32()? as usize);
        if sector.index() >= sector_count {
            return Err(format!("invalid door sector {} in save", sector.index()));
        }
        let kind = r.i32()?;
        if !(0..=7).contains(&kind) {
            return Err(format!("invalid door kind {kind} in save"));
        }
        let top_height = r.fixed()?;
        let speed = r.fixed()?;
        let direction = r.i32()?;
        if !(-1..=2).contains(&direction) {
            return Err(format!("invalid door direction {direction} in save"));
        }
        let top_wait = r.i32()?;
        let top_countdown = r.i32()?;
        let removed = r.bool()?;
        state.doors.push(VerticalDoor {
            sector,
            kind,
            top_height,
            speed,
            direction,
            top_wait,
            top_countdown,
            removed,
        });
    }

    let plat_count = r.count(MAX_SPECIALS, "plat")?;
    state.plats = Vec::with_capacity(vec_capacity(plat_count));
    for _ in 0..plat_count {
        let sector = SectorId(r.u32()? as usize);
        if sector.index() >= sector_count {
            return Err(format!("invalid plat sector {} in save", sector.index()));
        }
        let kind = r.i32()?;
        if !(0..=4).contains(&kind) {
            return Err(format!("invalid plat kind {kind} in save"));
        }
        let speed = r.fixed()?;
        let low = r.fixed()?;
        let high = r.fixed()?;
        let wait = r.i32()?;
        let count = r.i32()?;
        let status = r.i32()?;
        if !(0..=3).contains(&status) {
            return Err(format!("invalid plat status {status} in save"));
        }
        let crush = r.bool()?;
        let tag = r.i32()?;
        let removed = r.bool()?;
        state.plats.push(Plat {
            sector,
            kind,
            speed,
            low,
            high,
            wait,
            count,
            status,
            crush,
            tag,
            removed,
        });
    }

    let floor_count = r.count(MAX_SPECIALS, "floor")?;
    state.floors = Vec::with_capacity(vec_capacity(floor_count));
    for _ in 0..floor_count {
        let sector = SectorId(r.u32()? as usize);
        if sector.index() >= sector_count {
            return Err(format!("invalid floor sector {} in save", sector.index()));
        }
        let kind = r.i32()?;
        if !(0..=12).contains(&kind) {
            return Err(format!("invalid floor kind {kind} in save"));
        }
        let crush = r.bool()?;
        let direction = r.i32()?;
        if !(-1..=1).contains(&direction) {
            return Err(format!("invalid floor direction {direction} in save"));
        }
        let newspecial = r.i16()?;
        let texture = r.u32()? as usize;
        if texture >= flat_count {
            return Err(format!("invalid floor texture {texture} in save"));
        }
        let dest_height = r.fixed()?;
        let speed = r.fixed()?;
        let removed = r.bool()?;
        state.floors.push(FloorMove {
            sector,
            kind,
            crush,
            direction,
            newspecial,
            texture,
            dest_height,
            speed,
            removed,
        });
    }

    let ceil_count = r.count(MAX_SPECIALS, "ceiling")?;
    state.ceilings = Vec::with_capacity(vec_capacity(ceil_count));
    for _ in 0..ceil_count {
        let sector = SectorId(r.u32()? as usize);
        if sector.index() >= sector_count {
            return Err(format!("invalid ceiling sector {} in save", sector.index()));
        }
        let kind = r.i32()?;
        if !(0..=5).contains(&kind) {
            return Err(format!("invalid ceiling kind {kind} in save"));
        }
        let bottom_height = r.fixed()?;
        let top_height = r.fixed()?;
        let speed = r.fixed()?;
        let crush = r.bool()?;
        let direction = r.i32()?;
        if !(-1..=1).contains(&direction) {
            return Err(format!("invalid ceiling direction {direction} in save"));
        }
        let tag = r.i32()?;
        let old_direction = r.i32()?;
        if !(-1..=1).contains(&old_direction) {
            return Err(format!(
                "invalid ceiling old_direction {old_direction} in save"
            ));
        }
        let removed = r.bool()?;
        state.ceilings.push(CeilingMove {
            sector,
            kind,
            bottom_height,
            top_height,
            speed,
            crush,
            direction,
            tag,
            old_direction,
            removed,
        });
    }

    let light_count = r.count(MAX_SPECIALS, "light")?;
    state.lights = Vec::with_capacity(vec_capacity(light_count));
    for _ in 0..light_count {
        let sector = SectorId(r.u32()? as usize);
        if sector.index() >= sector_count {
            return Err(format!("invalid light sector {} in save", sector.index()));
        }
        let kind = r.i32()?;
        if !(0..=3).contains(&kind) {
            return Err(format!("invalid light kind {kind} in save"));
        }
        let count = r.i32()?;
        let max_light = r.i32()?;
        let min_light = r.i32()?;
        let maxtime = r.i32()?;
        let mintime = r.i32()?;
        let darktime = r.i32()?;
        let brighttime = r.i32()?;
        let direction = r.i32()?;
        if !(-1..=1).contains(&direction) {
            return Err(format!("invalid light direction {direction} in save"));
        }
        let removed = r.bool()?;
        state.lights.push(LightThinker {
            sector,
            kind,
            count,
            max_light,
            min_light,
            maxtime,
            mintime,
            darktime,
            brighttime,
            direction,
            removed,
        });
    }

    let button_count = r.count(MAX_SPECIALS, "button")?;
    state.buttons = Vec::with_capacity(vec_capacity(button_count));
    for _ in 0..button_count {
        let slot = r.u32()? as usize;
        if slot >= crate::game::MAXBUTTONS {
            return Err(format!("invalid button slot {slot} in save"));
        }
        if state.buttons.iter().any(|b: &Button| b.slot == slot) {
            return Err(format!("duplicate button slot {slot} in save"));
        }
        let line = LineId(r.u32()? as usize);
        if line.index() >= line_count {
            return Err(format!("invalid button line {} in save", line.index()));
        }
        let where_ = r.u8()?;
        if where_ > 2 {
            return Err(format!("invalid button where_ {where_} in save"));
        }
        let btexture = r.u32()? as usize;
        if btexture >= texture_count {
            return Err(format!("invalid button texture {btexture} in save"));
        }
        let timer = r.i32()?;
        if timer < 0 {
            return Err(format!("invalid button timer {timer} in save"));
        }
        let sound_org = if r.bool()? {
            let sector = SectorId(r.u32()? as usize);
            if sector.index() >= sector_count {
                return Err(format!(
                    "invalid button sound sector {} in save",
                    sector.index()
                ));
            }
            Some(SoundOrigin::Sector(sector))
        } else {
            None
        };
        state.buttons.push(Button {
            slot,
            line,
            where_,
            btexture,
            timer,
            sound_org,
        });
    }

    state.thinkers = Vec::with_capacity(vec_capacity(raw_thinkers.len()));
    for (tag, idx) in raw_thinkers {
        let kind = match tag {
            0 => {
                if idx >= mobj_count {
                    return Err(format!("invalid mobj thinker id {idx} in save"));
                }
                ThinkerKind::Mobj(MobjId(idx))
            }
            1 => {
                if idx >= state.doors.len() {
                    return Err(format!("invalid door thinker id {idx} in save"));
                }
                ThinkerKind::Door(DoorId(idx))
            }
            2 => {
                if idx >= state.plats.len() {
                    return Err(format!("invalid plat thinker id {idx} in save"));
                }
                ThinkerKind::Plat(PlatId(idx))
            }
            3 => {
                if idx >= state.floors.len() {
                    return Err(format!("invalid floor thinker id {idx} in save"));
                }
                ThinkerKind::Floor(FloorId(idx))
            }
            4 => {
                if idx >= state.ceilings.len() {
                    return Err(format!("invalid ceiling thinker id {idx} in save"));
                }
                ThinkerKind::Ceiling(CeilingId(idx))
            }
            _ => {
                if idx >= state.lights.len() {
                    return Err(format!("invalid light thinker id {idx} in save"));
                }
                ThinkerKind::Light(LightId(idx))
            }
        };
        state.thinkers.push(ThinkerEntry { kind });
    }

    for s in &mut level.sectors {
        s.floor_height = r.fixed()?;
        s.ceiling_height = r.fixed()?;
        s.floor_pic = r.u32()? as usize;
        if s.floor_pic >= flat_count {
            return Err(format!("invalid sector floor_pic {} in save", s.floor_pic));
        }
        s.ceiling_pic = r.u32()? as usize;
        if s.ceiling_pic >= flat_count {
            return Err(format!(
                "invalid sector ceiling_pic {} in save",
                s.ceiling_pic
            ));
        }
        s.light_level = r.i16()?;
        s.special = r.i16()?;
        s.tag = r.i16()?;
        s.sound_traversed = r.i32()?;
        s.sound_target = r.opt_mobj_checked(mobj_count, "sector sound_target")?;
        s.valid_count = r.i32()?;
        let n = r.count(MAX_LINKS, "sector thing")?;
        let mut thing_list = Vec::with_capacity(vec_capacity(n));
        for _ in 0..n {
            let id = r.u32()? as usize;
            if id >= mobj_count {
                return Err(format!("invalid sector thing id {id} in save"));
            }
            thing_list.push(MobjId(id));
        }
        s.thing_list = thing_list;
        s.special_data = r.opt_usize()?;
    }
    for l in &mut level.lines {
        l.special = r.i16()?;
        l.valid_count = r.i32()?;
    }
    for sd in &mut level.sides {
        sd.texture_offset = r.fixed()?;
        sd.row_offset = r.fixed()?;
        sd.top_texture = r.u32()? as usize;
        if sd.top_texture >= texture_count {
            return Err(format!(
                "invalid side top_texture {} in save",
                sd.top_texture
            ));
        }
        sd.bottom_texture = r.u32()? as usize;
        if sd.bottom_texture >= texture_count {
            return Err(format!(
                "invalid side bottom_texture {} in save",
                sd.bottom_texture
            ));
        }
        sd.mid_texture = r.u32()? as usize;
        if sd.mid_texture >= texture_count {
            return Err(format!(
                "invalid side mid_texture {} in save",
                sd.mid_texture
            ));
        }
    }
    for list in &mut level.blockmap.block_links {
        let n = r.count(MAX_LINKS, "block link")?;
        let mut links = Vec::with_capacity(vec_capacity(n));
        for _ in 0..n {
            let id = r.u32()? as usize;
            if id >= mobj_count {
                return Err(format!("invalid block link mobj id {id} in save"));
            }
            links.push(MobjId(id));
        }
        *list = links;
    }
    // V1 did not store line flags/tag/special_data; keep the map defaults
    // until V2 extras are read.
    state.level = Some(level);
    state.ique_head = r.u32()? as usize;
    if state.ique_head >= state.ique.len() {
        return Err(format!("invalid ique_head {} in save", state.ique_head));
    }
    state.ique_tail = r.u32()? as usize;
    if state.ique_tail >= state.ique.len() {
        return Err(format!("invalid ique_tail {} in save", state.ique_tail));
    }
    for q in &mut state.ique {
        *q = if r.bool()? {
            Some((r.map_thing()?, r.i32()?))
        } else {
            None
        };
    }
    Ok(state)
}

fn read_v2_extras(r: &mut Reader<'_>, state: &mut GameState) -> Result<(), String> {
    let map_number = r.i32()?;
    if map_number < 0 {
        return Err(format!("invalid sound map_number {map_number} in save"));
    }
    let gametic = r.i32()?;
    let sfx_volume = r.i32()?;
    if !(0..=MAX_VOLUME).contains(&sfx_volume) {
        return Err(format!("invalid sfx_volume {sfx_volume} in save"));
    }
    let music_volume = r.i32()?;
    if !(0..=MAX_VOLUME).contains(&music_volume) {
        return Err(format!("invalid music_volume {music_volume} in save"));
    }
    let num_channels = r.u32()? as usize;
    if !(1..=MIX_CHANNELS).contains(&num_channels) {
        return Err(format!("invalid sound num_channels {num_channels} in save"));
    }
    let mus_playing_raw = r.i32()?;
    let mus_playing = match mus_playing_raw {
        -1 => None,
        0 => return Err("invalid music id 0 in save".into()),
        id if id > 0 && (id as usize) < NUMMUSIC => Some(id as usize),
        id => return Err(format!("invalid music id {id} in save")),
    };
    let mus_paused = r.bool()?;
    state.valid_count = r.i32()?;
    let mut player_starts = [None; MAXPLAYERS];
    for start in &mut player_starts {
        if r.bool()? {
            let mt = r.map_thing()?;
            if !(1..=4).contains(&mt.thing_type) {
                return Err(format!(
                    "invalid player start thing_type {} in save",
                    mt.thing_type
                ));
            }
            *start = Some(mt);
        }
    }
    state.player_starts = player_starts;
    let dm_count = r.count(crate::game::MAX_DEATHMATCH_STARTS, "deathmatch start")?;
    let mut deathmatch_starts = Vec::with_capacity(vec_capacity(dm_count));
    for _ in 0..dm_count {
        deathmatch_starts.push(r.map_thing()?);
    }
    state.deathmatch_starts = deathmatch_starts;
    {
        let level = state
            .level
            .as_mut()
            .ok_or_else(|| "save missing level".to_string())?;
        for line in &mut level.lines {
            line.flags = r.u16()?;
            line.tag = r.i16()?;
            line.special_data = r.opt_usize()?;
        }
    }
    state.gametic = r.i32()?;
    if state.gametic < 0 {
        return Err(format!(
            "invalid negative gametic {} in save",
            state.gametic
        ));
    }
    state.gameepisode = r.i32()?;
    state.gamemap = r.i32()?;
    if !(1..=4).contains(&state.gameepisode) || !(1..=32).contains(&state.gamemap) {
        return Err(format!(
            "invalid gameepisode/gamemap {}/{} in save",
            state.gameepisode, state.gamemap
        ));
    }
    let mobj_count = state.mobjs.len();
    let target_count = r.count(MAX_MOBJS, "brain target")?;
    let mut braintargets = Vec::with_capacity(vec_capacity(target_count));
    for _ in 0..target_count {
        let id = r.u32()? as usize;
        if id >= mobj_count {
            return Err(format!("invalid brain target mobj id {id} in save"));
        }
        braintargets.push(MobjId(id));
    }
    state.braintargeton = r.u32()? as usize;
    if (braintargets.is_empty() && state.braintargeton != 0)
        || (!braintargets.is_empty() && state.braintargeton >= braintargets.len())
    {
        return Err(format!(
            "invalid braintargeton {} for {} targets in save",
            state.braintargeton,
            braintargets.len()
        ));
    }
    state.braintargets = braintargets;
    state.brain_spit_easy = r.bool()?;
    let line_count = state.level.as_ref().map_or(0, |level| level.lines.len());
    let special_count = r.count(MAX_LINKS, "line special")?;
    let mut line_specials = Vec::with_capacity(vec_capacity(special_count));
    for _ in 0..special_count {
        let id = r.u32()? as usize;
        if id >= line_count {
            return Err(format!("invalid line special line id {id} in save"));
        }
        line_specials.push(LineId(id));
    }
    state.line_specials = line_specials;
    let old_status_count = r.count(MAX_SPECIALS, "plat old status")?;
    if old_status_count > state.plats.len() {
        return Err(format!(
            "plat old status count {old_status_count} exceeds plat count {} in save",
            state.plats.len()
        ));
    }
    let mut plat_old_status = Vec::with_capacity(vec_capacity(old_status_count));
    for _ in 0..old_status_count {
        let status = r.i32()?;
        if !(0..=3).contains(&status) {
            return Err(format!("invalid plat old status {status} in save"));
        }
        plat_old_status.push(status);
    }
    state.plat_old_status = plat_old_status;
    state.sound.set_num_channels(num_channels);
    state
        .sound
        .set_sfx_volume(sfx_volume)
        .map_err(|e| e.to_string())?;
    state
        .sound
        .set_music_volume(music_volume)
        .map_err(|e| e.to_string())?;
    state.sound.map_number = map_number;
    state.sound.gametic = gametic;
    state.sound.start_level();
    if let Some(music_id) = mus_playing {
        state.sound.change_music(music_id, true);
    }
    // Public music state is restored exactly even for unusual combinations
    // (e.g. S_StopMusic while paused); start_level resets the logical mixer
    // channels first as S_Start would on level load.
    state.sound.mus_paused = mus_paused;
    read_v2_fast_history(r, state)?;
    Ok(())
}

fn read_v2_fast_history(r: &mut Reader<'_>, state: &mut GameState) -> Result<(), String> {
    // Payloads written before the trailer was introduced end exactly here;
    // keep the fresh GameState defaults for those saves.
    if r.remaining() == 0 {
        return Ok(());
    }
    let marker = r.take(V2_FAST_TRAILER.len())?;
    if marker != V2_FAST_TRAILER {
        return Err("invalid RDOOMSV2 trailer marker".into());
    }
    let count = r.u32()? as usize;
    if count != SARG_TIC_STATES {
        return Err(format!(
            "invalid fast-history state count {count} in save (expected {SARG_TIC_STATES})"
        ));
    }
    let expected_len = state.sarg_state_tics_slice().len();
    if count != expected_len {
        return Err("fast-history state count does not match engine".into());
    }
    let mut sarg = vec![0i32; count];
    for (i, slot) in sarg.iter_mut().enumerate() {
        let tics = r.i32()?;
        let base = STATES[S_SARG_RUN1 + i].tics;
        let max = MAX_SARG_TICS.min(base.max(0));
        if !(0..=max).contains(&tics) {
            return Err(format!(
                "invalid fast-history state tics {tics} at index {i} in save"
            ));
        }
        *slot = tics;
    }
    let mut shot_speeds = [0; 3];
    for slot in &mut shot_speeds {
        *slot = r.fixed()?;
    }
    if shot_speeds != [20 * FRACUNIT; 3]
        && shot_speeds != [15 * FRACUNIT, 10 * FRACUNIT, 10 * FRACUNIT]
    {
        return Err(format!(
            "invalid fast-history shot speeds {shot_speeds:?} in save"
        ));
    }
    let init_new_skill = skill_from_byte(r.u8()?)?;
    let fast_init_pending = r.bool()?;
    state.set_fast_history(&sarg, shot_speeds, init_new_skill, fast_init_pending);
    Ok(())
}

/// Convenience free-function form of
/// [`GameState::save_to_bytes_with_description`].
pub fn save_to_bytes_with_description(
    state: &GameState,
    description: &str,
) -> Result<Vec<u8>, GameError> {
    state.save_to_bytes_with_description(description)
}

/// Parse save-menu metadata without needing the IWAD/resources. Supports
/// `RDOOMSV2` (description + metadata, CRC verified), `RDOOMSV1` (empty
/// description fallback) and legacy C `.dsg` headers (24-byte description,
/// skill/episode/map/playeringame/leveltime; see [`crate::c_dsg`]).
pub fn load_save_meta(data: &[u8]) -> Result<SaveMeta, GameError> {
    load_save_meta_inner(data).map_err(GameError::Invalid)
}

fn load_save_meta_inner(data: &[u8]) -> Result<SaveMeta, String> {
    if data.len() < 8 {
        return Err("save shorter than 8-byte magic".into());
    }
    if data.len() > MAX_SAVE_BYTES {
        return Err(format!(
            "save length {} exceeds limit {MAX_SAVE_BYTES}",
            data.len()
        ));
    }
    if crate::c_dsg::is_c_dsg(data) {
        return crate::c_dsg::c_dsg_meta(data).map_err(|err| err.to_string());
    }
    match &data[..8] {
        magic if magic == MAGIC_V2 => {
            let body_len = data
                .len()
                .checked_sub(4)
                .ok_or_else(|| "RDOOMSV2 save too short for checksum".to_string())?;
            if body_len < 8 {
                return Err("RDOOMSV2 save too short for checksum".into());
            }
            let body = &data[..body_len];
            let expected = u32::from_le_bytes([
                data[body_len],
                data[body_len + 1],
                data[body_len + 2],
                data[body_len + 3],
            ]);
            let actual = crc32(body);
            if actual != expected {
                return Err(format!(
                    "RDOOMSV2 checksum mismatch (stored {expected:#010x}, computed {actual:#010x})"
                ));
            }
            let mut r = Reader::new(body);
            r.take(8)?;
            let meta = read_meta_prefix(&mut r)?;
            Ok(SaveMeta {
                description: meta.description,
                skill: meta.skill,
                episode: meta.episode,
                map: meta.map,
                time: meta.time,
            })
        }
        magic if magic == MAGIC_V1 => {
            let mut r = Reader::new(data);
            r.take(8)?;
            let map_name = r.str(MAX_STRING_BYTES, "map name")?;
            let _mode = game_mode_from_byte(r.u8()?)?;
            let skill = skill_from_byte(r.u8()?)?;
            let _deathmatch = r.i32()?;
            // netgame, nomonsters, respawn_parm, fast_parm, respawn_monsters,
            // paused, level_completed, secret_exit, on_ground
            for _ in 0..9 {
                let _ = r.bool()?;
            }
            let _console_player = r.u8()?;
            for _ in 0..MAXPLAYERS {
                let _ = r.bool()?;
            }
            let time = r.i32()?;
            if time < 0 {
                return Err(format!("invalid negative leveltime {time} in save"));
            }
            let (episode, map) = parse_level_episode_map(&map_name)
                .ok_or_else(|| format!("save level name {map_name} is not E#M#/MAP##"))?;
            Ok(SaveMeta {
                description: String::new(),
                skill,
                episode: u32::from(episode),
                map: u32::from(map),
                time,
            })
        }
        _ => Err("not a RDOOMSV1/RDOOMSV2 save".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{GameMode, GameState, Skill};
    use crate::resources::Resources;
    use crate::sound::{map_number_from_name, music_for_level};
    use doom_core::wad::WadDirectory;
    use std::env;
    use std::path::{Path, PathBuf};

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

    fn load_wad() -> Option<WadDirectory> {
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
        let path = wads.into_iter().next()?;
        let mut wad = WadDirectory::new();
        wad.add_file(&path).ok()?;
        Some(wad)
    }

    fn has_map(wad: &WadDirectory, name: &str) -> bool {
        wad.check_num_for_name(name).is_some()
    }

    fn dirty_state(wad: &WadDirectory) -> Option<GameState> {
        let map = if has_map(wad, "E1M1") {
            "E1M1"
        } else if has_map(wad, "MAP01") {
            "MAP01"
        } else {
            return None;
        };
        let resources = Resources::load(wad).ok()?;
        let mode = if map == "MAP01" {
            GameMode::Commercial
        } else {
            GameMode::Registered
        };
        let mut state = GameState::new(resources, mode, Skill::Medium);
        state.load_level(wad, map).ok()?;
        state.players[0].cmd.forward_move = 25;
        for _ in 0..15 {
            state.tick();
        }
        state.players[0].cmd.forward_move = 0;
        state.players[0].cmd.buttons = 1;
        for _ in 0..5 {
            state.tick();
        }
        Some(state)
    }

    #[test]
    fn v1_save_load_compatibility_and_meta() {
        let Some(wad) = load_wad() else { return };
        let Some(mut state) = dirty_state(&wad) else {
            return;
        };
        let level_name = state.level.as_ref().unwrap().name.clone();
        let saved_leveltime = state.leveltime;
        let bytes = state.save_to_bytes_v1().expect("v1 save");
        assert!(bytes.starts_with(MAGIC_V1));
        let resources = Resources::load(&wad).unwrap();
        let mut loaded = GameState::load_save(&wad, resources, &bytes).expect("load v1");
        assert_eq!(state.trace_hash(), loaded.trace_hash());
        assert_eq!(loaded.sound.map_number, map_number_from_name(&level_name));
        assert_eq!(
            loaded.sound.mus_playing,
            Some(music_for_level(state.game_mode, &level_name))
        );
        assert!(loaded.player_starts.iter().any(Option::is_some));
        assert!(!loaded.deathmatch_starts.is_empty());
        for _ in 0..25 {
            state.tick();
            loaded.tick();
            assert_eq!(state.trace_hash(), loaded.trace_hash());
        }
        let meta = load_save_meta(&bytes).expect("v1 meta");
        assert_eq!(meta.description, "");
        assert_eq!(meta.skill, state.skill);
        assert_eq!(meta.time, saved_leveltime);
        assert!(meta.episode >= 1 && meta.map >= 1);

        // Upgrade to V2 by saving the loaded state and verify canonical bytes.
        let v2 = loaded.save_to_bytes_with_description("upgraded").unwrap();
        let meta2 = load_save_meta(&v2).unwrap();
        assert_eq!(meta2.description, "upgraded");
        let loaded2 =
            GameState::load_save(&wad, Resources::load(&wad).unwrap(), &v2).expect("load v2");
        let v2_again = loaded2.save_to_bytes_with_description("upgraded").unwrap();
        assert_eq!(v2, v2_again, "canonical V2 bytes changed after roundtrip");
    }

    #[test]
    fn v1_corrupt_and_truncated_inputs_do_not_panic() {
        let Some(wad) = load_wad() else { return };
        let Some(state) = dirty_state(&wad) else {
            return;
        };
        let bytes = state.save_to_bytes_v1().expect("v1 save");
        // Explicit enum corruption at known offsets (map name "E1M1"/"MAP01").
        let name_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let mode_off = 8 + 4 + name_len;
        let mut bad_mode = bytes.clone();
        bad_mode[mode_off] = 99;
        assert!(
            GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bad_mode).is_err(),
            "invalid game mode should be rejected"
        );
        let mut bad_skill = bytes.clone();
        bad_skill[mode_off + 1] = 99;
        assert!(
            GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bad_skill).is_err(),
            "invalid skill should be rejected"
        );

        // Truncations at deterministic sample points (including all early
        // header/meta lengths) must return GameError::Invalid, never panic.
        let mut lengths: Vec<usize> = (0..bytes.len().min(160)).collect();
        for i in 0..40 {
            lengths.push(bytes.len() * i / 40);
        }
        for cut in lengths {
            if cut >= bytes.len() {
                continue;
            }
            match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes[..cut]) {
                Ok(_) => panic!("truncated save at {cut} bytes unexpectedly loaded"),
                Err(err) => assert!(matches!(err, GameError::Invalid(_))),
            }
        }

        // Deterministic mutation sweep over the V1 payload: every mutated
        // input must either load safely or return GameError::Invalid.
        let mut seed = 0x1234_5678u32;
        for i in 0..120 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let pos = 8 + (seed as usize % (bytes.len() - 8));
            let mut mutated = bytes.clone();
            mutated[pos] ^= 1 << (i % 8);
            match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &mutated) {
                Ok(_) | Err(GameError::Invalid(_)) => {}
                Err(other) => panic!("unexpected load error kind: {other}"),
            }
        }
    }

    #[test]
    fn v2_fast_history_trailer_roundtrips_exact_fields() {
        let Some(wad) = load_wad() else { return };
        let Some(mut state) = dirty_state(&wad) else {
            return;
        };
        let base = state.sarg_state_tics_slice().to_vec();
        let sarg: Vec<i32> = base
            .iter()
            .enumerate()
            .map(|(i, &t)| if i % 2 == 0 { t / 2 } else { t })
            .collect();
        let shots = [20 * FRACUNIT; 3];
        state.set_fast_history(&sarg, shots, Skill::Nightmare, true);
        let bytes = state
            .save_to_bytes_with_description("fast history")
            .unwrap();
        let loaded = GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes).unwrap();
        assert_eq!(loaded.sarg_state_tics_slice(), sarg.as_slice());
        assert_eq!(loaded.shot_speeds_array(), shots);
        assert_eq!(loaded.init_new_skill_value(), Skill::Nightmare);
        assert!(loaded.fast_init_pending_value());
        assert_eq!(
            bytes,
            loaded
                .save_to_bytes_with_description("fast history")
                .unwrap(),
            "V2 fast-history trailer changed on canonical rewrite"
        );
    }

    #[test]
    fn v2_meta_checksum_and_validation_errors() {
        let Some(wad) = load_wad() else { return };
        let Some(state) = dirty_state(&wad) else {
            return;
        };
        let bytes = state.save_to_bytes_with_description("Slot 1").unwrap();
        assert!(bytes.starts_with(MAGIC_V2));
        let meta = load_save_meta(&bytes).unwrap();
        assert_eq!(meta.description, "Slot 1");
        assert_eq!(meta.skill, state.skill);
        assert_eq!(meta.time, state.leveltime);

        // Any flipped payload byte must fail CRC validation.
        let mut flipped = bytes.clone();
        flipped[20] ^= 0x80;
        match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &flipped) {
            Ok(_) => panic!("flipped checksum save unexpectedly loaded"),
            Err(err) => assert!(matches!(err, GameError::Invalid(_))),
        }
        assert!(load_save_meta(&flipped).is_err());

        // Truncation (including last checksum bytes) must fail safely.
        for cut in [0usize, 7, 8, 12, 20, bytes.len() - 1, bytes.len() - 4] {
            assert!(load_save_meta(&bytes[..cut]).is_err());
            assert!(
                GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bytes[..cut]).is_err()
            );
        }

        // Trailing byte with a recomputed checksum must be rejected by the
        // payload reader as trailing bytes.
        let mut extended = bytes[..bytes.len() - 4].to_vec();
        extended.push(0xaa);
        let checksum = crc32(&extended);
        extended.extend_from_slice(&checksum.to_le_bytes());
        match GameState::load_save(&wad, Resources::load(&wad).unwrap(), &extended) {
            Ok(_) => panic!("save with trailing payload bytes unexpectedly loaded"),
            Err(err) => assert!(matches!(err, GameError::Invalid(_))),
        }

        // Invalid magic / oversized save.
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(GameState::load_save(&wad, Resources::load(&wad).unwrap(), &bad_magic).is_err());
        assert!(load_save_meta(&vec![0u8; MAX_SAVE_BYTES + 1]).is_err());
    }
}
