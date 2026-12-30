// SPDX-License-Identifier: GPL-2.0-only

//! Versioned Rust-native savegames and deterministic state trace hashing.
//! (Legacy C `.dsg` raw-struct saves are intentionally not supported.)

use doom_core::fixed::Fixed;
use doom_core::map::MapThing;
use doom_core::wad::WadDirectory;

use crate::game::{
    GameError, GameMode, GameState, MAXPLAYERS, Player, PlayerState, Skill, ThinkerEntry,
    ThinkerKind, TicCmd,
};
use crate::ids::*;
use crate::resources::Resources;
use crate::spec::{Button, CeilingMove, FloorMove, LightThinker, Plat, VerticalDoor};

const MAGIC: &[u8; 8] = b"RDOOMSV1";

struct Writer(Vec<u8>);
impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    fn u64(&mut self, v: u64) {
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
    #[allow(dead_code)]
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
}
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.data.len() {
            return Err("unexpected end of save".into());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, String> {
        Ok(self.u8()? != 0)
    }
    #[allow(dead_code)]
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    #[allow(dead_code)]
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn fixed(&mut self) -> Result<Fixed, String> {
        self.i32()
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        let b = self.take(n)?;
        String::from_utf8(b.to_vec()).map_err(|_| "bad utf8 in save".into())
    }
    fn opt_str(&mut self) -> Result<Option<String>, String> {
        if self.bool()? {
            Ok(Some(self.str()?))
        } else {
            Ok(None)
        }
    }
    fn opt_mobj(&mut self) -> Result<Option<MobjId>, String> {
        let v = self.i32()?;
        Ok(if v < 0 {
            None
        } else {
            Some(MobjId(v as usize))
        })
    }
    fn opt_usize(&mut self) -> Result<Option<usize>, String> {
        let v = self.i32()?;
        Ok(if v < 0 { None } else { Some(v as usize) })
    }
    #[allow(dead_code)]
    fn bytes(&mut self) -> Result<Vec<u8>, String> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
}

impl GameState {
    /// Deterministic FNV-1a hash of simulation state for regression traces.
    pub fn trace_hash(&self) -> u64 {
        fn mix(h: &mut u64, v: u64) {
            for b in v.to_le_bytes() {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x100_0000_01b3);
            }
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        mix(&mut h, self.leveltime as u32 as u64);
        mix(&mut h, self.rng.rnd_index() as u64);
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

    /// Serialize the full dynamic game state (level identity + all mutable state).
    pub fn save_to_bytes(&self) -> Result<Vec<u8>, GameError> {
        let level = self
            .level
            .as_ref()
            .ok_or_else(|| GameError::Invalid("no level to save".into()))?;
        let mut w = Writer(Vec::new());
        w.0.extend_from_slice(MAGIC);
        w.str(&level.name);
        w.u8(match self.game_mode {
            GameMode::Shareware => 0,
            GameMode::Registered => 1,
            GameMode::Commercial => 2,
            GameMode::Retail => 3,
            GameMode::Indetermined => 4,
        });
        w.u8(match self.skill {
            Skill::Baby => 0,
            Skill::Easy => 1,
            Skill::Medium => 2,
            Skill::Hard => 3,
            Skill::Nightmare => 4,
        });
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
            w.i16(mo.spawnpoint.x);
            w.i16(mo.spawnpoint.y);
            w.i16(mo.spawnpoint.angle);
            w.i16(mo.spawnpoint.thing_type);
            w.i16(mo.spawnpoint.options);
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
            w.u32(b.line.0 as u32);
            w.u8(b.where_);
            w.u32(b.btexture as u32);
            w.i32(b.timer);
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
                    w.i16(mt.x);
                    w.i16(mt.y);
                    w.i16(mt.angle);
                    w.i16(mt.thing_type);
                    w.i16(mt.options);
                    w.i32(*t);
                }
                None => w.bool(false),
            }
        }
        Ok(w.0)
    }

    /// Restore a save produced by [`GameState::save_to_bytes`] using the same IWAD/resources.
    pub fn load_save(
        wad: &WadDirectory,
        resources: Resources,
        data: &[u8],
    ) -> Result<GameState, GameError> {
        Self::load_save_inner(wad, resources, data).map_err(GameError::Invalid)
    }

    #[allow(clippy::field_reassign_with_default, clippy::needless_range_loop)]
    fn load_save_inner(
        wad: &WadDirectory,
        resources: Resources,
        data: &[u8],
    ) -> Result<GameState, String> {
        let mut r = Reader { data, pos: 0 };
        if r.take(8)? != MAGIC {
            return Err("not a RDOOMSV1 save".into());
        }
        let map_name = r.str()?;
        let mode = match r.u8()? {
            0 => GameMode::Shareware,
            1 => GameMode::Registered,
            2 => GameMode::Commercial,
            3 => GameMode::Retail,
            _ => GameMode::Indetermined,
        };
        let skill = match r.u8()? {
            0 => Skill::Baby,
            1 => Skill::Easy,
            2 => Skill::Medium,
            3 => Skill::Hard,
            _ => Skill::Nightmare,
        };
        let mut state = GameState::new(resources, mode, skill);
        state.deathmatch = r.i32()?;
        state.netgame = r.bool()?;
        state.nomonsters = r.bool()?;
        state.respawn_parm = r.bool()?;
        state.fast_parm = r.bool()?;
        state.respawn_monsters = r.bool()?;
        state.paused = r.bool()?;
        state.level_completed = r.bool()?;
        state.secret_exit = r.bool()?;
        state.on_ground = r.bool()?;
        state.console_player = r.u8()? as usize;
        for b in &mut state.player_in_game {
            *b = r.bool()?;
        }
        state.leveltime = r.i32()?;
        state.totalkills = r.i32()?;
        state.totalitems = r.i32()?;
        state.totalsecret = r.i32()?;
        let rnd = r.u8()?;
        let prnd = r.u8()?;
        // Reset RNG then advance to saved indices via public sequence replay.
        state.rng.clear();
        for _ in 0..prnd {
            let _ = state.rng.p_random();
        }
        for _ in 0..rnd {
            let _ = state.rng.m_random();
        }
        for i in 0..MAXPLAYERS {
            let mut p = Player::default();
            p.mo = r.opt_mobj()?;
            p.player_state = match r.u8()? {
                0 => PlayerState::Live,
                1 => PlayerState::Dead,
                _ => PlayerState::Reborn,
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
            p.ready_weapon = r.u8()? as usize;
            p.pending_weapon = r.u8()? as usize;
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
            p.message = r.opt_str()?;
            p.damage_count = r.i32()?;
            p.bonus_count = r.i32()?;
            p.attacker = r.opt_mobj()?;
            p.extra_light = r.i32()?;
            p.fixed_colormap = r.i32()?;
            p.colormap = r.i32()?;
            for ps in &mut p.psprites {
                ps.state = r.opt_usize()?;
                ps.tics = r.i32()?;
                ps.sx = r.fixed()?;
                ps.sy = r.fixed()?;
            }
            p.did_secret = r.bool()?;
            state.players[i] = p;
        }
        let mobj_count = r.u32()? as usize;
        state.mobjs = Vec::with_capacity(mobj_count);
        for _ in 0..mobj_count {
            let mo = crate::game::Mobj {
                x: r.fixed()?,
                y: r.fixed()?,
                z: r.fixed()?,
                angle: r.u32()?,
                sprite: r.u32()? as usize,
                frame: r.i32()?,
                subsector: SubSectorId(r.u32()? as usize),
                floorz: r.fixed()?,
                ceilingz: r.fixed()?,
                radius: r.fixed()?,
                height: r.fixed()?,
                momx: r.fixed()?,
                momy: r.fixed()?,
                momz: r.fixed()?,
                valid_count: r.i32()?,
                mobj_type: r.u32()? as usize,
                state: r.u32()? as usize,
                tics: r.i32()?,
                flags: r.u32()?,
                health: r.i32()?,
                movedir: r.i32()?,
                movecount: r.i32()?,
                target: r.opt_mobj()?,
                reactiontime: r.i32()?,
                threshold: r.i32()?,
                player: r.opt_usize()?,
                lastlook: r.i32()?,
                spawnpoint: MapThing {
                    x: r.i16()?,
                    y: r.i16()?,
                    angle: r.i16()?,
                    thing_type: r.i16()?,
                    options: r.i16()?,
                },
                tracer: r.opt_mobj()?,
                removed: r.bool()?,
            };
            state.mobjs.push(mo);
        }
        let thinker_count = r.u32()? as usize;
        state.thinkers = Vec::with_capacity(thinker_count);
        for _ in 0..thinker_count {
            let tag = r.u8()?;
            let idx = r.u32()? as usize;
            let kind = match tag {
                0 => ThinkerKind::Mobj(MobjId(idx)),
                1 => ThinkerKind::Door(DoorId(idx)),
                2 => ThinkerKind::Plat(PlatId(idx)),
                3 => ThinkerKind::Floor(FloorId(idx)),
                4 => ThinkerKind::Ceiling(CeilingId(idx)),
                _ => ThinkerKind::Light(LightId(idx)),
            };
            state.thinkers.push(ThinkerEntry { kind });
        }
        let door_count = r.u32()? as usize;
        state.doors = Vec::with_capacity(door_count);
        for _ in 0..door_count {
            state.doors.push(VerticalDoor {
                sector: SectorId(r.u32()? as usize),
                kind: r.i32()?,
                top_height: r.fixed()?,
                speed: r.fixed()?,
                direction: r.i32()?,
                top_wait: r.i32()?,
                top_countdown: r.i32()?,
                removed: r.bool()?,
            });
        }
        let plat_count = r.u32()? as usize;
        state.plats = Vec::with_capacity(plat_count);
        for _ in 0..plat_count {
            state.plats.push(Plat {
                sector: SectorId(r.u32()? as usize),
                kind: r.i32()?,
                speed: r.fixed()?,
                low: r.fixed()?,
                high: r.fixed()?,
                wait: r.i32()?,
                count: r.i32()?,
                status: r.i32()?,
                crush: r.bool()?,
                tag: r.i32()?,
                removed: r.bool()?,
            });
        }
        let floor_count = r.u32()? as usize;
        state.floors = Vec::with_capacity(floor_count);
        for _ in 0..floor_count {
            state.floors.push(FloorMove {
                sector: SectorId(r.u32()? as usize),
                kind: r.i32()?,
                crush: r.bool()?,
                direction: r.i32()?,
                newspecial: r.i16()?,
                texture: r.u32()? as usize,
                dest_height: r.fixed()?,
                speed: r.fixed()?,
                removed: r.bool()?,
            });
        }
        let ceil_count = r.u32()? as usize;
        state.ceilings = Vec::with_capacity(ceil_count);
        for _ in 0..ceil_count {
            state.ceilings.push(CeilingMove {
                sector: SectorId(r.u32()? as usize),
                kind: r.i32()?,
                bottom_height: r.fixed()?,
                top_height: r.fixed()?,
                speed: r.fixed()?,
                crush: r.bool()?,
                direction: r.i32()?,
                tag: r.i32()?,
                old_direction: r.i32()?,
                removed: r.bool()?,
            });
        }
        let light_count = r.u32()? as usize;
        state.lights = Vec::with_capacity(light_count);
        for _ in 0..light_count {
            state.lights.push(LightThinker {
                sector: SectorId(r.u32()? as usize),
                kind: r.i32()?,
                count: r.i32()?,
                max_light: r.i32()?,
                min_light: r.i32()?,
                maxtime: r.i32()?,
                mintime: r.i32()?,
                darktime: r.i32()?,
                brighttime: r.i32()?,
                direction: r.i32()?,
                removed: r.bool()?,
            });
        }
        let button_count = r.u32()? as usize;
        state.buttons = Vec::with_capacity(button_count);
        for _ in 0..button_count {
            state.buttons.push(Button {
                line: LineId(r.u32()? as usize),
                where_: r.u8()?,
                btexture: r.u32()? as usize,
                timer: r.i32()?,
            });
        }
        let mut level = crate::level::Level::load(wad, &state.resources, &map_name)
            .map_err(|e| e.to_string())?;
        for s in &mut level.sectors {
            s.floor_height = r.fixed()?;
            s.ceiling_height = r.fixed()?;
            s.floor_pic = r.u32()? as usize;
            s.ceiling_pic = r.u32()? as usize;
            s.light_level = r.i16()?;
            s.special = r.i16()?;
            s.tag = r.i16()?;
            s.sound_traversed = r.i32()?;
            s.sound_target = r.opt_mobj()?;
            s.valid_count = r.i32()?;
            let n = r.u32()? as usize;
            s.thing_list = (0..n)
                .map(|_| r.u32().map(|v| MobjId(v as usize)))
                .collect::<Result<_, _>>()?;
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
            sd.bottom_texture = r.u32()? as usize;
            sd.mid_texture = r.u32()? as usize;
        }
        for list in &mut level.blockmap.block_links {
            let n = r.u32()? as usize;
            *list = (0..n)
                .map(|_| r.u32().map(|v| MobjId(v as usize)))
                .collect::<Result<_, _>>()?;
        }
        state.level = Some(level);
        state.ique_head = r.u32()? as usize;
        state.ique_tail = r.u32()? as usize;
        for q in &mut state.ique {
            *q = if r.bool()? {
                Some((
                    MapThing {
                        x: r.i16()?,
                        y: r.i16()?,
                        angle: r.i16()?,
                        thing_type: r.i16()?,
                        options: r.i16()?,
                    },
                    r.i32()?,
                ))
            } else {
                None
            };
        }
        Ok(state)
    }
}
