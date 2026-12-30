// SPDX-License-Identifier: GPL-2.0-only

//! Monster AI and action functions (`p_enemy.c`).

use doom_core::angle::{ANG90, ANG180, ANG270};
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{
    Action, MF_AMBUSH, MF_CORPSE, MF_FLOAT, MF_INFLOAT, MF_JUSTATTACKED, MF_JUSTHIT, MF_SHADOW,
    MF_SHOOTABLE, MF_SKULLFLY, MF_SOLID, MT_ARACHPLAZ, MT_BABY, MT_BOSSTARGET, MT_BRUISER,
    MT_BRUISERSHOT, MT_CYBORG, MT_FATSHOT, MT_FATSO, MT_FIRE, MT_HEAD, MT_HEADSHOT, MT_KNIGHT,
    MT_PAIN, MT_ROCKET, MT_SERGEANT, MT_SHADOWS, MT_SKULL, MT_SMOKE, MT_SPAWNFIRE, MT_SPAWNSHOT,
    MT_SPIDER, MT_TRACER, MT_TROOP, MT_TROOPSHOT, MT_UNDEAD, MT_VILE, S_BRAINEXPLODE1, S_NULL,
    S_VILE_HEAL1, STATES,
};
use doom_core::sounds::{
    SFX_BAREXP, SFX_BGDTH1, SFX_BGDTH2, SFX_BGSIT1, SFX_BGSIT2, SFX_BOSCUB, SFX_BOSDTH, SFX_BOSPIT,
    SFX_BOSPN, SFX_BOSSIT, SFX_BSPWLK, SFX_CLAW, SFX_FLAME, SFX_FLAMST, SFX_HOOF, SFX_MANATK,
    SFX_METAL, SFX_NONE, SFX_PDIEHI, SFX_PISTOL, SFX_PLDETH, SFX_PODTH1, SFX_PODTH2, SFX_PODTH3,
    SFX_POSIT1, SFX_POSIT2, SFX_POSIT3, SFX_SHOTGN, SFX_SKEPCH, SFX_SKESWG, SFX_SLOP, SFX_TELEPT,
    SFX_VILATK,
};
use doom_core::tables::ANGLETOFINESHIFT;

use crate::attack::{MELEERANGE, MISSILERANGE};
use crate::game::{GameMode, GameState, MAXPLAYERS, Skill};
use crate::ids::{MobjId, SectorId};
use crate::level::{ML_SOUNDBLOCK, ML_TWOSIDED};
use crate::maputl::{
    aprox_distance, fine_angle_cos, fine_angle_sin, line_opening, point_to_angle2,
};
use crate::sound::SoundOrigin;
use crate::spec::{DOOR_BLAZEOPEN, DOOR_OPEN, FLOOR_LOWERFLOORTOLOWEST, FLOOR_RAISETOTEXTURE};

const DI_EAST: i32 = 0;
const DI_NORTH: i32 = 2;
const DI_WEST: i32 = 4;
const DI_SOUTH: i32 = 6;
const DI_NODIR: i32 = 8;
const DI_NORTHWEST: i32 = 3;
const DI_NORTHEAST: i32 = 1;
const DI_SOUTHWEST: i32 = 5;
const DI_SOUTHEAST: i32 = 7;

const OPPOSITE: [i32; 9] = [
    DI_WEST,
    DI_SOUTHWEST,
    DI_SOUTH,
    DI_SOUTHEAST,
    DI_EAST,
    DI_NORTHEAST,
    DI_NORTH,
    DI_NORTHWEST,
    DI_NODIR,
];
const DIAGS: [i32; 4] = [DI_NORTHWEST, DI_NORTHEAST, DI_SOUTHWEST, DI_SOUTHEAST];
const XSPEED: [Fixed; 8] = [FRACUNIT, 47_000, 0, -47_000, -FRACUNIT, -47_000, 0, 47_000];
const YSPEED: [Fixed; 8] = [0, 47_000, FRACUNIT, 47_000, 0, -47_000, -FRACUNIT, -47_000];
const FATSPREAD: u32 = ANG90 / 8;
const SKULLSPEED: Fixed = 20 * FRACUNIT;
const TRACEANGLE: u32 = 0x0C00_0000;

impl GameState {
    /// Dispatch mobj actions from `info.c` states.
    pub fn run_mobj_action(&mut self, id: MobjId, action: Action) {
        match action {
            Action::Look => self.action_look(id),
            Action::Chase => self.action_chase(id),
            Action::FaceTarget => self.face_target(id),
            Action::PosAttack => self.action_pos_attack(id),
            Action::SPosAttack => self.action_spos_attack(id),
            Action::CPosAttack => self.action_cpos_attack(id),
            Action::CPosRefire => self.action_refire(id, 40),
            Action::SpidRefire => self.action_refire(id, 10),
            Action::BspiAttack => self.action_bspi_attack(id),
            Action::TroopAttack => self.action_troop_attack(id),
            Action::SargAttack => self.action_sarg_attack(id),
            Action::HeadAttack => self.action_head_attack(id),
            Action::CyberAttack => self.action_cyber_attack(id),
            Action::BruisAttack => self.action_bruis_attack(id),
            Action::SkelWhoosh => self.action_skel_whoosh(id),
            Action::SkelFist => self.action_skel_fist(id),
            Action::SkelMissile => self.action_skel_missile(id),
            Action::FatRaise => self.action_fat_raise(id),
            Action::FatAttack1 => self.action_fat_attack(id, 1),
            Action::FatAttack2 => self.action_fat_attack(id, 2),
            Action::FatAttack3 => self.action_fat_attack(id, 3),
            Action::SkullAttack => self.action_skull_attack(id),
            Action::PainAttack => self.action_pain_attack(id),
            Action::PainDie => self.action_pain_die(id),
            Action::Tracer => self.action_tracer(id),
            Action::BFGSpray => self.action_bfg_spray(id),
            Action::VileChase => self.action_vile_chase(id),
            Action::VileStart => self.action_vile_start(id),
            Action::VileTarget => self.action_vile_target(id),
            Action::VileAttack => self.action_vile_attack(id),
            Action::KeenDie => self.action_keen_die(id),
            Action::BossDeath => self.action_boss_death(id),
            Action::BrainDie => self.action_brain_die(id),
            Action::BrainExplode => self.action_brain_explode(id),
            Action::SpawnFly => self.action_spawn_fly(id),
            Action::StartFire => {
                self.start_sound(Some(SoundOrigin::Mobj(id)), SFX_FLAMST);
                self.action_vile_fire(id);
            }
            Action::Fire => self.action_vile_fire(id),
            Action::FireCrackle => {
                self.start_sound(Some(SoundOrigin::Mobj(id)), SFX_FLAME);
                self.action_vile_fire(id);
            }
            Action::BrainPain => self.start_sound(None, SFX_BOSPN),
            Action::BrainScream => self.action_brain_scream(id),
            Action::BrainAwake => self.action_brain_awake(id),
            Action::BrainSpit => self.action_brain_spit(id),
            Action::SpawnSound => self.action_spawn_sound(id),
            Action::Scream => self.action_scream(id),
            Action::XScream => self.start_sound(Some(SoundOrigin::Mobj(id)), SFX_SLOP),
            Action::Pain => self.action_pain(id),
            Action::PlayerScream => self.action_player_scream(id),
            Action::Fall => {
                self.mobjs[id.index()].flags &= !MF_SOLID;
            }
            Action::Explode => {
                let source = self.mobjs[id.index()].target;
                self.radius_attack(id, source, 128);
            }
            Action::Hoof => self.action_hoof(id),
            Action::Metal => self.action_metal(id),
            Action::BabyMetal => self.action_baby_metal(id),
            _ => {}
        }
    }

    /// `P_NoiseAlert`.
    pub fn noise_alert(&mut self, target: MobjId, emitter: MobjId) {
        let subsec = self.mobjs[emitter.index()].subsector;
        let sector = self.level.as_ref().unwrap().subsectors[subsec.index()].sector;
        self.valid_count = self.valid_count.wrapping_add(1);
        self.recursive_sound(sector, 0, target);
    }

    fn recursive_sound(&mut self, sector: SectorId, sound_blocks: i32, target: MobjId) {
        let (seen, traversed) = {
            let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
            (sec.valid_count == self.valid_count, sec.sound_traversed)
        };
        if seen && traversed <= sound_blocks + 1 {
            return;
        }
        {
            let sec = &mut self.level.as_mut().unwrap().sectors[sector.index()];
            sec.valid_count = self.valid_count;
            sec.sound_traversed = sound_blocks + 1;
            sec.sound_target = Some(target);
        }
        let lines = self.level.as_ref().unwrap().sectors[sector.index()]
            .lines
            .clone();
        for line_id in lines {
            let (twosided, flags, side_sectors) = {
                let level = self.level.as_ref().unwrap();
                let line = &level.lines[line_id.index()];
                (
                    line.flags & ML_TWOSIDED != 0,
                    line.flags,
                    (line.side_num[0], line.side_num[1]),
                )
            };
            if !twosided {
                continue;
            }
            let opening = line_opening(self.level.as_ref().unwrap(), line_id);
            if opening.open_range <= 0 {
                continue;
            }
            let other = {
                let level = self.level.as_ref().unwrap();
                let s0 = usize::try_from(side_sectors.0)
                    .ok()
                    .map(|i| level.sides[i].sector);
                let s1 = usize::try_from(side_sectors.1)
                    .ok()
                    .map(|i| level.sides[i].sector);
                if s0 == Some(sector) {
                    match s1 {
                        Some(v) => v,
                        None => continue,
                    }
                } else {
                    match s0 {
                        Some(v) => v,
                        None => continue,
                    }
                }
            };
            if flags & ML_SOUNDBLOCK != 0 {
                if sound_blocks == 0 {
                    self.recursive_sound(other, 1, target);
                }
            } else {
                self.recursive_sound(other, sound_blocks, target);
            }
        }
    }

    /// `P_LookForPlayers`.
    fn look_for_players(&mut self, actor: MobjId, all_around: bool) -> bool {
        let stop = (self.mobjs[actor.index()].lastlook - 1) & 3;
        let mut c = 0;
        loop {
            let look = self.mobjs[actor.index()].lastlook;
            if !self.player_in_game[look as usize] {
                self.mobjs[actor.index()].lastlook = (look + 1) & 3;
                continue;
            }
            if c == 2 || look == stop {
                return false;
            }
            c += 1;
            let target = self.players[look as usize].mo;
            if self.players[look as usize].health <= 0 || target.is_none() {
                self.mobjs[actor.index()].lastlook = (look + 1) & 3;
                continue;
            }
            let target = target.unwrap();
            if !self.check_sight(actor, target) {
                self.mobjs[actor.index()].lastlook = (look + 1) & 3;
                continue;
            }
            if !all_around {
                let (ax, ay, aangle) = {
                    let a = &self.mobjs[actor.index()];
                    (a.x, a.y, a.angle)
                };
                let (tx, ty) = {
                    let t = &self.mobjs[target.index()];
                    (t.x, t.y)
                };
                let an = point_to_angle2(ax, ay, tx, ty).wrapping_sub(aangle);
                if an > ANG90 && an < ANG270 {
                    let dist = aprox_distance(tx.wrapping_sub(ax), ty.wrapping_sub(ay));
                    if dist > MELEERANGE {
                        self.mobjs[actor.index()].lastlook = (look + 1) & 3;
                        continue;
                    }
                }
            }
            self.mobjs[actor.index()].target = Some(target);
            return true;
        }
    }

    /// `P_CheckMeleeRange`.
    fn check_melee_range(&mut self, actor: MobjId) -> bool {
        let Some(target) = self.mobjs[actor.index()].target else {
            return false;
        };
        let (ax, ay) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y)
        };
        let (tx, ty, radius) = {
            let t = &self.mobjs[target.index()];
            (t.x, t.y, t.radius)
        };
        let dist = aprox_distance(tx.wrapping_sub(ax), ty.wrapping_sub(ay));
        if dist >= MELEERANGE - 20 * FRACUNIT + radius {
            return false;
        }
        self.check_sight(actor, target)
    }

    /// `P_CheckMissileRange`.
    fn check_missile_range(&mut self, actor: MobjId) -> bool {
        let Some(target) = self.mobjs[actor.index()].target else {
            return false;
        };
        if !self.check_sight(actor, target) {
            return false;
        }
        if self.mobjs[actor.index()].flags & MF_JUSTHIT != 0 {
            self.mobjs[actor.index()].flags &= !MF_JUSTHIT;
            return true;
        }
        if self.mobjs[actor.index()].reactiontime != 0 {
            return false;
        }
        let (ax, ay, atype, melee_state) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.mobj_type, a.info().melee_state)
        };
        let (tx, ty) = {
            let t = &self.mobjs[target.index()];
            (t.x, t.y)
        };
        let mut dist =
            aprox_distance(ax.wrapping_sub(tx), ay.wrapping_sub(ty)).wrapping_sub(64 * FRACUNIT);
        if melee_state == S_NULL {
            dist = dist.wrapping_sub(128 * FRACUNIT);
        }
        dist >>= 16;
        if atype == MT_VILE && dist > 14 * 64 {
            return false;
        }
        if atype == doom_core::info::MT_UNDEAD {
            if dist < 196 {
                return false;
            }
            dist >>= 1;
        }
        if atype == MT_CYBORG || atype == MT_SPIDER || atype == MT_SKULL {
            dist >>= 1;
        }
        if dist > 200 {
            dist = 200;
        }
        if atype == MT_CYBORG && dist > 160 {
            dist = 160;
        }
        !(self.rng.p_random() < dist)
    }

    /// `P_Move`.
    fn move_actor(&mut self, actor: MobjId) -> bool {
        let (movedir, speed, flags) = {
            let a = &self.mobjs[actor.index()];
            (a.movedir, a.info().speed, a.flags)
        };
        if movedir == DI_NODIR {
            return false;
        }
        if !(0..8).contains(&movedir) {
            return false;
        }
        let (x, y) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y)
        };
        let tryx = x.wrapping_add(Fixed::from(speed).wrapping_mul(XSPEED[movedir as usize]));
        let tryy = y.wrapping_add(Fixed::from(speed).wrapping_mul(YSPEED[movedir as usize]));
        if !self.try_move(actor, tryx, tryy) {
            if flags & MF_FLOAT != 0 && self.float_ok {
                if self.mobjs[actor.index()].z < self.tm_floor_z {
                    self.mobjs[actor.index()].z += doom_engine_float_speed();
                } else {
                    self.mobjs[actor.index()].z -= doom_engine_float_speed();
                }
                self.mobjs[actor.index()].flags |= MF_INFLOAT;
                return true;
            }
            if self.special_hits.is_empty() {
                return false;
            }
            self.mobjs[actor.index()].movedir = DI_NODIR;
            let hits = self.special_hits.clone();
            let mut good = false;
            for line_id in hits.iter().rev() {
                if self.use_special_line(actor, *line_id, 0) {
                    good = true;
                }
            }
            return good;
        }
        self.mobjs[actor.index()].flags &= !MF_INFLOAT;
        if flags & MF_FLOAT == 0 {
            let floor = self.mobjs[actor.index()].floorz;
            self.mobjs[actor.index()].z = floor;
        }
        true
    }

    fn try_walk(&mut self, actor: MobjId) -> bool {
        if !self.move_actor(actor) {
            return false;
        }
        let r = self.rng.p_random() & 15;
        self.mobjs[actor.index()].movecount = r;
        true
    }

    /// `P_NewChaseDir`.
    fn new_chase_dir(&mut self, actor: MobjId) {
        let Some(target) = self.mobjs[actor.index()].target else {
            return;
        };
        let (ax, ay, olddir) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.movedir)
        };
        let (tx, ty) = {
            let t = &self.mobjs[target.index()];
            (t.x, t.y)
        };
        let turnaround = OPPOSITE.get(olddir as usize).copied().unwrap_or(DI_NODIR);
        let deltax = tx.wrapping_sub(ax);
        let deltay = ty.wrapping_sub(ay);
        let mut d = [DI_NODIR; 3];
        if deltax > 10 * FRACUNIT {
            d[1] = DI_EAST;
        } else if deltax < -10 * FRACUNIT {
            d[1] = DI_WEST;
        }
        if deltay < -10 * FRACUNIT {
            d[2] = DI_SOUTH;
        } else if deltay > 10 * FRACUNIT {
            d[2] = DI_NORTH;
        }
        if d[1] != DI_NODIR && d[2] != DI_NODIR {
            let mut idx = usize::from(deltay < 0) << 1;
            if deltax > 0 {
                idx |= 1;
            }
            self.mobjs[actor.index()].movedir = DIAGS[idx];
            if self.mobjs[actor.index()].movedir != turnaround && self.try_walk(actor) {
                return;
            }
        }
        let r = self.rng.p_random();
        if r > 200 || deltay.abs() > deltax.abs() {
            d.swap(1, 2);
        }
        if d[1] == turnaround {
            d[1] = DI_NODIR;
        }
        if d[2] == turnaround {
            d[2] = DI_NODIR;
        }
        if d[1] != DI_NODIR {
            self.mobjs[actor.index()].movedir = d[1];
            if self.try_walk(actor) {
                return;
            }
        }
        if d[2] != DI_NODIR {
            self.mobjs[actor.index()].movedir = d[2];
            if self.try_walk(actor) {
                return;
            }
        }
        if olddir != DI_NODIR {
            self.mobjs[actor.index()].movedir = olddir;
            if self.try_walk(actor) {
                return;
            }
        }
        if self.rng.p_random() & 1 != 0 {
            for tdir in DI_EAST..=DI_SOUTHEAST {
                if tdir != turnaround {
                    self.mobjs[actor.index()].movedir = tdir;
                    if self.try_walk(actor) {
                        return;
                    }
                }
            }
        } else {
            let mut tdir = DI_SOUTHEAST;
            while tdir >= DI_EAST {
                if tdir != turnaround {
                    self.mobjs[actor.index()].movedir = tdir;
                    if self.try_walk(actor) {
                        return;
                    }
                }
                tdir -= 1;
            }
        }
        if turnaround != DI_NODIR {
            self.mobjs[actor.index()].movedir = turnaround;
            if self.try_walk(actor) {
                return;
            }
        }
        self.mobjs[actor.index()].movedir = DI_NODIR;
    }

    /// `A_Look`.
    fn action_look(&mut self, actor: MobjId) {
        self.mobjs[actor.index()].threshold = 0;
        let subsec = self.mobjs[actor.index()].subsector;
        let sector = self.level.as_ref().unwrap().subsectors[subsec.index()].sector;
        let sound_target = self.level.as_ref().unwrap().sectors[sector.index()].sound_target;
        let mut seeyou = false;
        if let Some(targ) = sound_target
            && self.mobjs[targ.index()].flags & MF_SHOOTABLE != 0
        {
            self.mobjs[actor.index()].target = Some(targ);
            if self.mobjs[actor.index()].flags & MF_AMBUSH != 0 {
                if self.check_sight(actor, targ) {
                    seeyou = true;
                }
            } else {
                seeyou = true;
            }
        }
        if !seeyou && !self.look_for_players(actor, false) {
            return;
        }
        let see_sound = self.mobjs[actor.index()].info().see_sound;
        if see_sound != SFX_NONE {
            let mut sound = see_sound;
            if see_sound == SFX_POSIT1 || see_sound == SFX_POSIT2 || see_sound == SFX_POSIT3 {
                sound = SFX_POSIT1 + (self.rng.p_random() % 3) as usize;
            } else if see_sound == SFX_BGSIT1 || see_sound == SFX_BGSIT2 {
                sound = SFX_BGSIT1 + (self.rng.p_random() % 2) as usize;
            }
            let mobj_type = self.mobjs[actor.index()].mobj_type;
            let origin = if mobj_type == MT_SPIDER || mobj_type == MT_CYBORG {
                None
            } else {
                Some(SoundOrigin::Mobj(actor))
            };
            self.start_sound(origin, sound);
        }
        let see_state = self.mobjs[actor.index()].info().see_state;
        let _ = self.set_mobj_state(actor, see_state);
    }

    /// `A_Chase`.
    fn action_chase(&mut self, actor: MobjId) {
        let reaction = self.mobjs[actor.index()].reactiontime;
        if reaction != 0 {
            self.mobjs[actor.index()].reactiontime = reaction - 1;
        }
        if self.mobjs[actor.index()].threshold != 0 {
            let target_dead = self.mobjs[actor.index()]
                .target
                .is_none_or(|t| self.mobjs[t.index()].health <= 0);
            if target_dead {
                self.mobjs[actor.index()].threshold = 0;
            } else {
                self.mobjs[actor.index()].threshold -= 1;
            }
        }
        let movedir = self.mobjs[actor.index()].movedir;
        if movedir < 8 {
            let angle = self.mobjs[actor.index()].angle & (7 << 29);
            let delta = angle.wrapping_sub((movedir as u32) << 29) as i32;
            if delta > 0 {
                self.mobjs[actor.index()].angle = angle.wrapping_sub(ANG90 / 2);
            } else if delta < 0 {
                self.mobjs[actor.index()].angle = angle.wrapping_add(ANG90 / 2);
            } else {
                self.mobjs[actor.index()].angle = angle;
            }
        }
        let target = self.mobjs[actor.index()].target;
        let target_valid = target.is_some_and(|t| self.mobjs[t.index()].flags & MF_SHOOTABLE != 0);
        if !target_valid {
            if self.look_for_players(actor, true) {
                return;
            }
            let spawn_state = self.mobjs[actor.index()].info().spawn_state;
            let _ = self.set_mobj_state(actor, spawn_state);
            return;
        }
        if self.mobjs[actor.index()].flags & MF_JUSTATTACKED != 0 {
            self.mobjs[actor.index()].flags &= !MF_JUSTATTACKED;
            if self.skill != crate::game::Skill::Nightmare && !self.fast_parm {
                self.new_chase_dir(actor);
            }
            return;
        }
        let (melee_state, missile_state, attack_sound) = {
            let info = self.mobjs[actor.index()].info();
            (info.melee_state, info.missile_state, info.attack_sound)
        };
        if melee_state != S_NULL && self.check_melee_range(actor) {
            if attack_sound != 0 {
                self.start_sound(Some(SoundOrigin::Mobj(actor)), attack_sound);
            }
            let _ = self.set_mobj_state(actor, melee_state);
            return;
        }
        if missile_state != S_NULL {
            let suppress = self.skill < crate::game::Skill::Nightmare
                && !self.fast_parm
                && self.mobjs[actor.index()].movecount != 0;
            if !suppress && self.check_missile_range(actor) {
                let _ = self.set_mobj_state(actor, missile_state);
                self.mobjs[actor.index()].flags |= MF_JUSTATTACKED;
                return;
            }
        }
        if self.netgame && self.mobjs[actor.index()].threshold == 0 {
            let target = self.mobjs[actor.index()].target.unwrap();
            if !self.check_sight(actor, target) && self.look_for_players(actor, true) {
                return;
            }
        }
        let movecount = self.mobjs[actor.index()].movecount - 1;
        self.mobjs[actor.index()].movecount = movecount;
        if movecount < 0 || !self.move_actor(actor) {
            self.new_chase_dir(actor);
        }
        let active_sound = self.mobjs[actor.index()].info().active_sound;
        if active_sound != 0 && self.rng.p_random() < 3 {
            self.start_sound(Some(SoundOrigin::Mobj(actor)), active_sound);
        }
    }

    /// `A_FaceTarget`.
    fn face_target(&mut self, actor: MobjId) {
        let Some(target) = self.mobjs[actor.index()].target else {
            return;
        };
        self.mobjs[actor.index()].flags &= !MF_AMBUSH;
        let (ax, ay) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y)
        };
        let (tx, ty, tflags) = {
            let t = &self.mobjs[target.index()];
            (t.x, t.y, t.flags)
        };
        let mut angle = point_to_angle2(ax, ay, tx, ty);
        if tflags & MF_SHADOW != 0 {
            angle = angle.wrapping_add(
                ((self.rng.p_random() - self.rng.p_random()).wrapping_shl(21)) as u32,
            );
        }
        self.mobjs[actor.index()].angle = angle;
    }

    fn has_target(&self, actor: MobjId) -> Option<MobjId> {
        self.mobjs[actor.index()].target
    }

    fn action_pos_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        let mut angle = self.mobjs[actor.index()].angle;
        let slope = self.aim_line_attack(actor, angle, MISSILERANGE);
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_PISTOL);
        angle = angle
            .wrapping_add(((self.rng.p_random() - self.rng.p_random()).wrapping_shl(20)) as u32);
        let damage = ((self.rng.p_random() % 5) + 1) * 3;
        self.line_attack(actor, angle, MISSILERANGE, slope, damage);
    }

    fn action_spos_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_SHOTGN);
        self.face_target(actor);
        let bangle = self.mobjs[actor.index()].angle;
        let slope = self.aim_line_attack(actor, bangle, MISSILERANGE);
        for _ in 0..3 {
            let angle = bangle.wrapping_add(
                ((self.rng.p_random() - self.rng.p_random()).wrapping_shl(20)) as u32,
            );
            let damage = ((self.rng.p_random() % 5) + 1) * 3;
            self.line_attack(actor, angle, MISSILERANGE, slope, damage);
        }
    }

    fn action_cpos_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_SHOTGN);
        self.face_target(actor);
        let bangle = self.mobjs[actor.index()].angle;
        let slope = self.aim_line_attack(actor, bangle, MISSILERANGE);
        let angle = bangle
            .wrapping_add(((self.rng.p_random() - self.rng.p_random()).wrapping_shl(20)) as u32);
        let damage = ((self.rng.p_random() % 5) + 1) * 3;
        self.line_attack(actor, angle, MISSILERANGE, slope, damage);
    }

    fn action_refire(&mut self, actor: MobjId, threshold: i32) {
        self.face_target(actor);
        if self.rng.p_random() < threshold {
            return;
        }
        let invalid = self.mobjs[actor.index()]
            .target
            .is_none_or(|t| self.mobjs[t.index()].health <= 0 || !self.check_sight(actor, t));
        if invalid {
            let see_state = self.mobjs[actor.index()].info().see_state;
            let _ = self.set_mobj_state(actor, see_state);
        }
    }

    fn action_bspi_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if let Some(t) = self.has_target(actor) {
            let _ = self.spawn_missile(actor, t, MT_ARACHPLAZ);
        }
    }

    fn action_troop_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if self.check_melee_range(actor) {
            self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_CLAW);
            let damage = (self.rng.p_random() % 8 + 1) * 3;
            if let Some(t) = self.has_target(actor) {
                self.damage_mobj(t, Some(actor), Some(actor), damage);
            }
            return;
        }
        if let Some(t) = self.has_target(actor) {
            let _ = self.spawn_missile(actor, t, MT_TROOPSHOT);
        }
    }

    fn action_sarg_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if self.check_melee_range(actor) {
            let damage = (self.rng.p_random() % 10 + 1) * 4;
            if let Some(t) = self.has_target(actor) {
                self.damage_mobj(t, Some(actor), Some(actor), damage);
            }
        }
    }

    fn action_head_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if self.check_melee_range(actor) {
            let damage = (self.rng.p_random() % 6 + 1) * 10;
            if let Some(t) = self.has_target(actor) {
                self.damage_mobj(t, Some(actor), Some(actor), damage);
            }
            return;
        }
        if let Some(t) = self.has_target(actor) {
            let _ = self.spawn_missile(actor, t, MT_HEADSHOT);
        }
    }

    fn action_cyber_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if let Some(t) = self.has_target(actor) {
            let _ = self.spawn_missile(actor, t, MT_ROCKET);
        }
    }

    fn action_bruis_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        if self.check_melee_range(actor) {
            self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_CLAW);
            let damage = (self.rng.p_random() % 8 + 1) * 10;
            if let Some(t) = self.has_target(actor) {
                self.damage_mobj(t, Some(actor), Some(actor), damage);
            }
            return;
        }
        if let Some(t) = self.has_target(actor) {
            let _ = self.spawn_missile(actor, t, MT_BRUISERSHOT);
        }
    }

    fn action_skel_fist(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        if self.check_melee_range(actor) {
            let damage = (self.rng.p_random() % 10 + 1) * 6;
            self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_SKEPCH);
            if let Some(t) = self.has_target(actor) {
                self.damage_mobj(t, Some(actor), Some(actor), damage);
            }
        }
    }

    fn action_skel_whoosh(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_SKESWG);
    }

    fn action_fat_raise(&mut self, actor: MobjId) {
        self.face_target(actor);
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_MANATK);
    }

    fn action_skel_missile(&mut self, actor: MobjId) {
        let Some(target) = self.has_target(actor) else {
            return;
        };
        self.face_target(actor);
        self.mobjs[actor.index()].z += 16 * FRACUNIT;
        if let Some(th) = self.spawn_missile(actor, target, MT_TRACER) {
            self.mobjs[actor.index()].z -= 16 * FRACUNIT;
            let (mx, my) = {
                let m = &self.mobjs[th.index()];
                (m.x + m.momx, m.y + m.momy)
            };
            let m = &mut self.mobjs[th.index()];
            m.x = mx;
            m.y = my;
            m.tracer = Some(target);
        } else {
            self.mobjs[actor.index()].z -= 16 * FRACUNIT;
        }
    }

    fn action_fat_attack(&mut self, actor: MobjId, variant: i32) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        let Some(target) = self.has_target(actor) else {
            return;
        };
        match variant {
            1 => {
                self.mobjs[actor.index()].angle =
                    self.mobjs[actor.index()].angle.wrapping_add(FATSPREAD);
                if let Some(th) = self.spawn_missile(actor, target, MT_FATSHOT) {
                    let angle = self.mobjs[th.index()].angle.wrapping_add(FATSPREAD);
                    let fine = (angle >> ANGLETOFINESHIFT) as usize;
                    let speed = self.mobjs[th.index()].info().speed;
                    let m = &mut self.mobjs[th.index()];
                    m.angle = angle;
                    m.momx = fixed_mul(speed, fine_angle_cos(fine));
                    m.momy = fixed_mul(speed, fine_angle_sin(fine));
                }
            }
            2 => {
                self.mobjs[actor.index()].angle =
                    self.mobjs[actor.index()].angle.wrapping_sub(FATSPREAD);
                if let Some(th) = self.spawn_missile(actor, target, MT_FATSHOT) {
                    let angle = self.mobjs[th.index()].angle.wrapping_sub(FATSPREAD * 2);
                    let fine = (angle >> ANGLETOFINESHIFT) as usize;
                    let speed = self.mobjs[th.index()].info().speed;
                    let m = &mut self.mobjs[th.index()];
                    m.angle = angle;
                    m.momx = fixed_mul(speed, fine_angle_cos(fine));
                    m.momy = fixed_mul(speed, fine_angle_sin(fine));
                }
            }
            _ => {
                let spread = (FATSPREAD / 2) as i32;
                for delta in [-spread, spread] {
                    if let Some(th) = self.spawn_missile(actor, target, MT_FATSHOT) {
                        let angle = self.mobjs[th.index()].angle.wrapping_add(delta as u32);
                        let fine = (angle >> ANGLETOFINESHIFT) as usize;
                        let speed = self.mobjs[th.index()].info().speed;
                        let m = &mut self.mobjs[th.index()];
                        m.angle = angle;
                        m.momx = fixed_mul(speed, fine_angle_cos(fine));
                        m.momy = fixed_mul(speed, fine_angle_sin(fine));
                    }
                }
            }
        }
    }

    fn action_skull_attack(&mut self, actor: MobjId) {
        let Some(dest) = self.has_target(actor) else {
            return;
        };
        self.mobjs[actor.index()].flags |= MF_SKULLFLY;
        let attack_sound = self.mobjs[actor.index()].info().attack_sound;
        self.start_sound(Some(SoundOrigin::Mobj(actor)), attack_sound);
        self.face_target(actor);
        let angle = self.mobjs[actor.index()].angle;
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let (dx, dy, dz, dh) = {
            let d = &self.mobjs[dest.index()];
            (d.x, d.y, d.z, d.height)
        };
        let (ax, ay, az) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.z)
        };
        let mut dist = aprox_distance(dx.wrapping_sub(ax), dy.wrapping_sub(ay)) / SKULLSPEED;
        if dist < 1 {
            dist = 1;
        }
        let a = &mut self.mobjs[actor.index()];
        a.momx = fixed_mul(SKULLSPEED, fine_angle_cos(fine));
        a.momy = fixed_mul(SKULLSPEED, fine_angle_sin(fine));
        a.momz = dz.wrapping_add(dh >> 1).wrapping_sub(az) / dist;
    }

    fn action_pain_shoot_skull(&mut self, actor: MobjId, angle: u32) {
        let skull_count = self
            .mobjs
            .iter()
            .filter(|m| !m.removed && m.mobj_type == MT_SKULL)
            .count();
        if skull_count > 20 {
            return;
        }
        let Some(target) = self.has_target(actor) else {
            return;
        };
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let (ax, ay, az, radius) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.z, a.radius)
        };
        let skull_radius = doom_core::info::MOBJ_INFO[MT_SKULL].radius;
        let prestep = 4 * FRACUNIT + 3 * (radius + skull_radius) / 2;
        let x = ax.wrapping_add(fixed_mul(prestep, fine_angle_cos(fine)));
        let y = ay.wrapping_add(fixed_mul(prestep, fine_angle_sin(fine)));
        let z = az.wrapping_add(8 * FRACUNIT);
        if let Ok(newmobj) = self.spawn_mobj(x, y, z, MT_SKULL) {
            let (nx, ny) = {
                let m = &self.mobjs[newmobj.index()];
                (m.x, m.y)
            };
            if !self.try_move(newmobj, nx, ny) {
                self.damage_mobj(newmobj, Some(actor), Some(actor), 10000);
                return;
            }
            self.mobjs[newmobj.index()].target = Some(target);
            self.action_skull_attack(newmobj);
        }
    }

    fn action_pain_attack(&mut self, actor: MobjId) {
        if self.has_target(actor).is_none() {
            return;
        }
        self.face_target(actor);
        let angle = self.mobjs[actor.index()].angle;
        self.action_pain_shoot_skull(actor, angle);
    }

    fn action_pain_die(&mut self, actor: MobjId) {
        self.mobjs[actor.index()].flags &= !MF_SOLID;
        let angle = self.mobjs[actor.index()].angle;
        for off in [ANG90, ANG180, ANG270] {
            self.action_pain_shoot_skull(actor, angle.wrapping_add(off));
        }
    }

    fn action_tracer(&mut self, actor: MobjId) {
        if self.gametic & 3 != 0 {
            return;
        }
        let (x, y, z, momx, momy) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.z, a.momx, a.momy)
        };
        self.spawn_puff(x, y, z);
        if let Ok(smoke) = self.spawn_mobj(x.wrapping_sub(momx), y.wrapping_sub(momy), z, MT_SMOKE)
        {
            self.mobjs[smoke.index()].momz = FRACUNIT;
            let r = self.rng.p_random() & 3;
            let tics = self.mobjs[smoke.index()].tics - r;
            self.mobjs[smoke.index()].tics = if tics < 1 { 1 } else { tics };
        }
        let Some(dest) = self.mobjs[actor.index()].tracer else {
            return;
        };
        if self.mobjs[dest.index()].health <= 0 {
            return;
        }
        let (dx, dy, dz) = {
            let d = &self.mobjs[dest.index()];
            (d.x, d.y, d.z)
        };
        let exact = point_to_angle2(x, y, dx, dy);
        let mut angle = self.mobjs[actor.index()].angle;
        if exact != angle {
            if exact.wrapping_sub(angle) > 0x8000_0000 {
                angle = angle.wrapping_sub(TRACEANGLE);
                if exact.wrapping_sub(angle) < 0x8000_0000 {
                    angle = exact;
                }
            } else {
                angle = angle.wrapping_add(TRACEANGLE);
                if exact.wrapping_sub(angle) > 0x8000_0000 {
                    angle = exact;
                }
            }
        }
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let speed = self.mobjs[actor.index()].info().speed;
        let mut dist = aprox_distance(dx.wrapping_sub(x), dy.wrapping_sub(y)) / speed;
        if dist < 1 {
            dist = 1;
        }
        let slope = dz.wrapping_add(40 * FRACUNIT).wrapping_sub(z) / dist;
        let m = &mut self.mobjs[actor.index()];
        m.angle = angle;
        m.momx = fixed_mul(speed, fine_angle_cos(fine));
        m.momy = fixed_mul(speed, fine_angle_sin(fine));
        if slope < m.momz {
            m.momz -= FRACUNIT / 8;
        } else {
            m.momz += FRACUNIT / 8;
        }
    }

    /// `A_KeenDie` (Doom II map 32 tag 666).
    fn action_keen_die(&mut self, actor: MobjId) {
        self.mobjs[actor.index()].flags &= !MF_SOLID;
        let keen_type = self.mobjs[actor.index()].mobj_type;
        let any_alive = self.mobjs.iter().enumerate().any(|(i, m)| {
            MobjId(i) != actor && !m.removed && m.mobj_type == keen_type && m.health > 0
        });
        if any_alive {
            return;
        }
        self.ev_do_door_tag_value(666, DOOR_OPEN);
    }

    /// `A_BossDeath`.
    fn action_boss_death(&mut self, actor: MobjId) {
        let mo_type = self.mobjs[actor.index()].mobj_type;
        if self.game_mode == GameMode::Commercial {
            if self.gamemap != 7 {
                return;
            }
            if mo_type != MT_FATSO && mo_type != MT_BABY {
                return;
            }
        } else {
            match self.gameepisode {
                1 => {
                    if self.gamemap != 8 || mo_type != MT_BRUISER {
                        return;
                    }
                }
                2 => {
                    if self.gamemap != 8 || mo_type != MT_CYBORG {
                        return;
                    }
                }
                3 => {
                    if self.gamemap != 8 || mo_type != MT_SPIDER {
                        return;
                    }
                }
                4 => match self.gamemap {
                    6 => {
                        if mo_type != MT_CYBORG {
                            return;
                        }
                    }
                    8 => {
                        if mo_type != MT_SPIDER {
                            return;
                        }
                    }
                    _ => return,
                },
                _ => {
                    if self.gamemap != 8 {
                        return;
                    }
                }
            }
        }
        let mut someone_alive = false;
        for i in 0..MAXPLAYERS {
            if self.player_in_game[i] && self.players[i].health > 0 {
                someone_alive = true;
                break;
            }
        }
        if !someone_alive {
            return;
        }
        let other_alive = self.mobjs.iter().enumerate().any(|(i, m)| {
            MobjId(i) != actor && !m.removed && m.mobj_type == mo_type && m.health > 0
        });
        if other_alive {
            return;
        }
        if self.game_mode == GameMode::Commercial {
            if self.gamemap == 7 {
                if mo_type == MT_FATSO {
                    self.ev_do_floor_tag_value(666, FLOOR_LOWERFLOORTOLOWEST, None);
                    return;
                }
                if mo_type == MT_BABY {
                    self.ev_do_floor_tag_value(667, FLOOR_RAISETOTEXTURE, None);
                    return;
                }
            }
        } else {
            match self.gameepisode {
                1 => {
                    self.ev_do_floor_tag_value(666, FLOOR_LOWERFLOORTOLOWEST, None);
                    return;
                }
                4 => match self.gamemap {
                    6 => {
                        self.ev_do_door_tag_value(666, DOOR_BLAZEOPEN);
                        return;
                    }
                    8 => {
                        self.ev_do_floor_tag_value(666, FLOOR_LOWERFLOORTOLOWEST, None);
                        return;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        self.level_completed = true;
        self.secret_exit = false;
    }

    /// `A_BrainAwake`.
    fn action_brain_awake(&mut self, _actor: MobjId) {
        self.braintargets.clear();
        self.braintargeton = 0;
        let mut targets = Vec::new();
        for (i, m) in self.mobjs.iter().enumerate() {
            if !m.removed && m.mobj_type == MT_BOSSTARGET {
                targets.push(MobjId(i));
            }
        }
        self.braintargets = targets;
        self.start_sound(None, SFX_BOSSIT);
    }

    /// `A_BrainScream`.
    fn action_brain_scream(&mut self, actor: MobjId) {
        let (mx, my) = {
            let m = &self.mobjs[actor.index()];
            (m.x, m.y)
        };
        let mut x = mx.wrapping_sub(196 * FRACUNIT);
        let limit = mx.wrapping_add(320 * FRACUNIT);
        let y = my.wrapping_sub(320 * FRACUNIT);
        while x < limit {
            let z = 128i32.wrapping_add(self.rng.p_random().wrapping_mul(2).wrapping_mul(FRACUNIT));
            if let Ok(th) = self.spawn_mobj(x, y, z, MT_ROCKET) {
                self.mobjs[th.index()].momz = self.rng.p_random().wrapping_mul(512);
                let _ = self.set_mobj_state(th, S_BRAINEXPLODE1);
                let r = self.rng.p_random() & 7;
                let tics = self.mobjs[th.index()].tics - r;
                self.mobjs[th.index()].tics = if tics < 1 { 1 } else { tics };
            }
            x = x.wrapping_add(8 * FRACUNIT);
        }
        self.start_sound(None, SFX_BOSDTH);
    }

    /// `A_BrainExplode`.
    fn action_brain_explode(&mut self, actor: MobjId) {
        let (mx, my) = {
            let m = &self.mobjs[actor.index()];
            (m.x, m.y)
        };
        let r1 = self.rng.p_random();
        let r2 = self.rng.p_random();
        let x = mx.wrapping_add(r1.wrapping_sub(r2).wrapping_mul(2048));
        let y = my;
        let z = 128i32.wrapping_add(self.rng.p_random().wrapping_mul(2).wrapping_mul(FRACUNIT));
        if let Ok(th) = self.spawn_mobj(x, y, z, MT_ROCKET) {
            self.mobjs[th.index()].momz = self.rng.p_random().wrapping_mul(512);
            let _ = self.set_mobj_state(th, S_BRAINEXPLODE1);
            let r = self.rng.p_random() & 7;
            let tics = self.mobjs[th.index()].tics - r;
            self.mobjs[th.index()].tics = if tics < 1 { 1 } else { tics };
        }
    }

    /// `A_BrainDie`.
    fn action_brain_die(&mut self, _actor: MobjId) {
        self.level_completed = true;
        self.secret_exit = false;
    }

    /// `A_BrainSpit`.
    fn action_brain_spit(&mut self, actor: MobjId) {
        self.brain_spit_easy = !self.brain_spit_easy;
        if self.skill <= Skill::Easy && !self.brain_spit_easy {
            return;
        }
        if self.braintargets.is_empty() {
            return;
        }
        let targ = self.braintargets[self.braintargeton % self.braintargets.len()];
        self.braintargeton = (self.braintargeton + 1) % self.braintargets.len();
        if let Some(newmobj) = self.spawn_missile(actor, targ, MT_SPAWNSHOT) {
            self.mobjs[newmobj.index()].target = Some(targ);
            let (targ_y, mo_y, momy) = {
                let t = &self.mobjs[targ.index()];
                let m = &self.mobjs[actor.index()];
                let n = &self.mobjs[newmobj.index()];
                (t.y, m.y, n.momy)
            };
            let state_tics = STATES[self.mobjs[newmobj.index()].state].tics;
            let reactiontime = if momy != 0 && state_tics != 0 {
                (targ_y.wrapping_sub(mo_y) / momy) / state_tics
            } else {
                0
            };
            self.mobjs[newmobj.index()].reactiontime = reactiontime;
        }
        self.start_sound(None, SFX_BOSPIT);
    }

    /// `A_SpawnSound`.
    fn action_spawn_sound(&mut self, actor: MobjId) {
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_BOSCUB);
        self.action_spawn_fly(actor);
    }

    /// `A_SpawnFly`.
    fn action_spawn_fly(&mut self, actor: MobjId) {
        let rt = self.mobjs[actor.index()].reactiontime - 1;
        self.mobjs[actor.index()].reactiontime = rt;
        if rt != 0 {
            return;
        }
        let Some(targ) = self.mobjs[actor.index()].target else {
            return;
        };
        let (tx, ty, tz) = {
            let t = &self.mobjs[targ.index()];
            (t.x, t.y, t.z)
        };
        if let Ok(fog) = self.spawn_mobj(tx, ty, tz, MT_SPAWNFIRE) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
        }
        let r = self.rng.p_random();
        let spawn_type = if r < 50 {
            MT_TROOP
        } else if r < 90 {
            MT_SERGEANT
        } else if r < 120 {
            MT_SHADOWS
        } else if r < 130 {
            MT_PAIN
        } else if r < 160 {
            MT_HEAD
        } else if r < 162 {
            MT_VILE
        } else if r < 172 {
            MT_UNDEAD
        } else if r < 192 {
            MT_BABY
        } else if r < 222 {
            MT_FATSO
        } else if r < 246 {
            MT_KNIGHT
        } else {
            MT_BRUISER
        };
        if let Ok(newmobj) = self.spawn_mobj(tx, ty, tz, spawn_type) {
            if self.look_for_players(newmobj, true) {
                let see_state = self.mobjs[newmobj.index()].info().see_state;
                let _ = self.set_mobj_state(newmobj, see_state);
            }
            let (nx, ny) = {
                let m = &self.mobjs[newmobj.index()];
                (m.x, m.y)
            };
            self.teleport_move(newmobj, nx, ny);
        }
        self.remove_mobj(actor);
    }

    fn action_vile_chase(&mut self, actor: MobjId) {
        let (ax, ay, movedir, speed) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.movedir, a.info().speed)
        };
        if movedir != DI_NODIR && (0..8).contains(&movedir) {
            let viletryx =
                ax.wrapping_add(Fixed::from(speed).wrapping_mul(XSPEED[movedir as usize]));
            let viletryy =
                ay.wrapping_add(Fixed::from(speed).wrapping_mul(YSPEED[movedir as usize]));
            let (origin_x, origin_y, width, height) = {
                let bm = &self.level.as_ref().unwrap().blockmap;
                (bm.origin_x, bm.origin_y, bm.width as i32, bm.height as i32)
            };
            let xl = viletryx
                .wrapping_sub(origin_x)
                .wrapping_sub(2 * crate::level::MAXRADIUS)
                >> crate::level::MAPBLOCKSHIFT;
            let xh = viletryx
                .wrapping_sub(origin_x)
                .wrapping_add(2 * crate::level::MAXRADIUS)
                >> crate::level::MAPBLOCKSHIFT;
            let yl = viletryy
                .wrapping_sub(origin_y)
                .wrapping_sub(2 * crate::level::MAXRADIUS)
                >> crate::level::MAPBLOCKSHIFT;
            let yh = viletryy
                .wrapping_sub(origin_y)
                .wrapping_add(2 * crate::level::MAXRADIUS)
                >> crate::level::MAPBLOCKSHIFT;
            let mut corpse = None;
            'outer: for bx in xl..=xh {
                for by in yl..=yh {
                    if bx < 0 || by < 0 || bx >= width || by >= height {
                        continue;
                    }
                    let block = by as usize * width as usize + bx as usize;
                    let ids = self.level.as_ref().unwrap().blockmap.block_links[block].clone();
                    for id in ids {
                        let m = &self.mobjs[id.index()];
                        if m.removed || m.flags & MF_CORPSE == 0 || m.tics != -1 {
                            continue;
                        }
                        let info = m.info();
                        if info.raise_state == S_NULL {
                            continue;
                        }
                        let maxdist = info.radius + doom_core::info::MOBJ_INFO[MT_VILE].radius;
                        if (m.x.wrapping_sub(viletryx)).wrapping_abs() > maxdist
                            || (m.y.wrapping_sub(viletryy)).wrapping_abs() > maxdist
                        {
                            continue;
                        }
                        let (cx, cy) = (m.x, m.y);
                        let old_height = m.height;
                        self.mobjs[id.index()].momx = 0;
                        self.mobjs[id.index()].momy = 0;
                        self.mobjs[id.index()].height = old_height << 2;
                        let check = self.check_position(id, cx, cy);
                        self.mobjs[id.index()].height = old_height;
                        if check {
                            corpse = Some(id);
                            break 'outer;
                        }
                    }
                }
            }
            if let Some(id) = corpse {
                let old_target = self.mobjs[actor.index()].target;
                self.mobjs[actor.index()].target = Some(id);
                self.face_target(actor);
                self.mobjs[actor.index()].target = old_target;
                let _ = self.set_mobj_state(actor, S_VILE_HEAL1);
                self.start_sound(Some(SoundOrigin::Mobj(id)), SFX_SLOP);
                let raise_state = self.mobjs[id.index()].info().raise_state;
                let spawn_health = self.mobjs[id.index()].info().spawn_health;
                let flags = self.mobjs[id.index()].info().flags;
                let _ = self.set_mobj_state(id, raise_state);
                {
                    let m = &mut self.mobjs[id.index()];
                    m.height <<= 2;
                    m.flags = flags;
                    m.health = spawn_health;
                    m.target = None;
                }
                return;
            }
        }
        self.action_chase(actor);
    }

    fn action_vile_start(&mut self, actor: MobjId) {
        self.face_target(actor);
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_VILATK);
    }

    fn action_vile_fire(&mut self, actor: MobjId) {
        let Some(dest_id) = self.mobjs[actor.index()].tracer else {
            return;
        };
        let Some(vile) = self.mobjs[actor.index()].target else {
            return;
        };
        if !self.check_sight(vile, dest_id) {
            return;
        }
        let (dx, dy, dz, dangle) = {
            let d = &self.mobjs[dest_id.index()];
            (d.x, d.y, d.z, d.angle)
        };
        let fine = (dangle >> ANGLETOFINESHIFT) as usize;
        let nx = dx.wrapping_add(fixed_mul(24 * FRACUNIT, fine_angle_cos(fine)));
        let ny = dy.wrapping_add(fixed_mul(24 * FRACUNIT, fine_angle_sin(fine)));
        self.unlink_thing(actor);
        {
            let m = &mut self.mobjs[actor.index()];
            m.x = nx;
            m.y = ny;
            m.z = dz;
        }
        self.link_thing(actor);
    }

    fn action_vile_target(&mut self, actor: MobjId) {
        let Some(target) = self.mobjs[actor.index()].target else {
            return;
        };
        self.face_target(actor);
        let (tx, tz) = {
            let t = &self.mobjs[target.index()];
            (t.x, t.z)
        };
        // Original C bug: uses target->x for both x and y.
        if let Ok(fog) = self.spawn_mobj(tx, tx, tz, MT_FIRE) {
            self.mobjs[actor.index()].tracer = Some(fog);
            self.mobjs[fog.index()].target = Some(actor);
            self.mobjs[fog.index()].tracer = Some(target);
            self.action_vile_fire(fog);
        }
    }

    fn action_vile_attack(&mut self, actor: MobjId) {
        let Some(target) = self.mobjs[actor.index()].target else {
            return;
        };
        self.face_target(actor);
        if !self.check_sight(actor, target) {
            return;
        }
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_BAREXP);
        self.damage_mobj(target, Some(actor), Some(actor), 20);
        let mass = self.mobjs[target.index()].info().mass;
        if mass != 0 {
            self.mobjs[target.index()].momz = (1000 * FRACUNIT) / mass;
        }
        let Some(fire) = self.mobjs[actor.index()].tracer else {
            return;
        };
        let (angle, tx, ty) = {
            let a = &self.mobjs[actor.index()];
            let t = &self.mobjs[target.index()];
            (a.angle, t.x, t.y)
        };
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let fx = tx.wrapping_sub(fixed_mul(24 * FRACUNIT, fine_angle_cos(fine)));
        let fy = ty.wrapping_sub(fixed_mul(24 * FRACUNIT, fine_angle_sin(fine)));
        {
            let f = &mut self.mobjs[fire.index()];
            f.x = fx;
            f.y = fy;
        }
        self.radius_attack(fire, Some(actor), 70);
    }

    fn action_bfg_spray(&mut self, actor: MobjId) {
        let Some(target) = self.mobjs[actor.index()].target else {
            return;
        };
        let (ax, ay, angle) = {
            let a = &self.mobjs[actor.index()];
            (a.x, a.y, a.angle)
        };
        let _ = (ax, ay);
        let target_angle = self.mobjs[target.index()].angle;
        let _ = target_angle;
        for i in 0..40u32 {
            let an = angle
                .wrapping_sub(ANG90 / 2)
                .wrapping_add((ANG90 / 40).wrapping_mul(i));
            self.aim_line_attack(target, an, 16 * 64 * FRACUNIT);
            let Some(hit) = self.line_target else {
                continue;
            };
            let (hx, hy, hz, hh) = {
                let h = &self.mobjs[hit.index()];
                (h.x, h.y, h.z, h.height)
            };
            let _ = self.spawn_mobj(
                hx,
                hy,
                hz.wrapping_add(hh >> 2),
                doom_core::info::MT_EXTRABFG,
            );
            let mut damage = 0;
            for _ in 0..15 {
                damage += (self.rng.p_random() & 7) + 1;
            }
            self.damage_mobj(hit, Some(target), Some(target), damage);
        }
    }

    fn action_scream(&mut self, actor: MobjId) {
        let (death_sound, mobj_type) = {
            let mo = &self.mobjs[actor.index()];
            (mo.info().death_sound, mo.mobj_type)
        };
        if death_sound == SFX_NONE {
            return;
        }
        let sound = if death_sound == SFX_PODTH1
            || death_sound == SFX_PODTH2
            || death_sound == SFX_PODTH3
        {
            SFX_PODTH1 + (self.rng.p_random() % 3) as usize
        } else if death_sound == SFX_BGDTH1 || death_sound == SFX_BGDTH2 {
            SFX_BGDTH1 + (self.rng.p_random() % 2) as usize
        } else {
            death_sound
        };
        let origin = if mobj_type == MT_SPIDER || mobj_type == MT_CYBORG {
            None
        } else {
            Some(SoundOrigin::Mobj(actor))
        };
        self.start_sound(origin, sound);
    }

    fn action_pain(&mut self, actor: MobjId) {
        let sound = self.mobjs[actor.index()].info().pain_sound;
        if sound != 0 {
            self.start_sound(Some(SoundOrigin::Mobj(actor)), sound);
        }
    }

    fn action_player_scream(&mut self, actor: MobjId) {
        let sound =
            if self.game_mode == GameMode::Commercial && self.mobjs[actor.index()].health < -50 {
                SFX_PDIEHI
            } else {
                SFX_PLDETH
            };
        self.start_sound(Some(SoundOrigin::Mobj(actor)), sound);
    }

    fn action_hoof(&mut self, actor: MobjId) {
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_HOOF);
        self.action_chase(actor);
    }

    fn action_metal(&mut self, actor: MobjId) {
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_METAL);
        self.action_chase(actor);
    }

    fn action_baby_metal(&mut self, actor: MobjId) {
        self.start_sound(Some(SoundOrigin::Mobj(actor)), SFX_BSPWLK);
        self.action_chase(actor);
    }

    fn radius_attack(&mut self, spot: MobjId, source: Option<MobjId>, damage: i32) {
        let (sx, sy) = {
            let s = &self.mobjs[spot.index()];
            (s.x, s.y)
        };
        let (origin_x, origin_y, width, height) = {
            let bm = &self.level.as_ref().unwrap().blockmap;
            (bm.origin_x, bm.origin_y, bm.width as i32, bm.height as i32)
        };
        let dist = (damage + crate::level::MAXRADIUS) << FRACBITS;
        let yh = sy.wrapping_add(dist).wrapping_sub(origin_y) >> crate::level::MAPBLOCKSHIFT;
        let yl = sy.wrapping_sub(dist).wrapping_sub(origin_y) >> crate::level::MAPBLOCKSHIFT;
        let xh = sx.wrapping_add(dist).wrapping_sub(origin_x) >> crate::level::MAPBLOCKSHIFT;
        let xl = sx.wrapping_sub(dist).wrapping_sub(origin_x) >> crate::level::MAPBLOCKSHIFT;
        for y in yl..=yh {
            for x in xl..=xh {
                if x < 0 || y < 0 || x >= width || y >= height {
                    continue;
                }
                let block = y as usize * width as usize + x as usize;
                let ids = self.level.as_ref().unwrap().blockmap.block_links[block].clone();
                for id in ids {
                    let (flags, typ, tx, ty, radius) = {
                        let t = &self.mobjs[id.index()];
                        (t.flags, t.mobj_type, t.x, t.y, t.radius)
                    };
                    if flags & MF_SHOOTABLE == 0
                        || typ == MT_CYBORG
                        || typ == MT_SPIDER
                        || self.mobjs[id.index()].removed
                    {
                        continue;
                    }
                    let dx = tx.wrapping_sub(sx).wrapping_abs();
                    let dy = ty.wrapping_sub(sy).wrapping_abs();
                    let d = dx.max(dy);
                    let mut d = (d.wrapping_sub(radius)) >> FRACBITS;
                    if d < 0 {
                        d = 0;
                    }
                    if d >= damage {
                        continue;
                    }
                    if self.check_sight(id, spot) {
                        self.damage_mobj(id, Some(spot), source, damage - d);
                    }
                }
            }
        }
    }
}

fn doom_engine_float_speed() -> Fixed {
    crate::game::FLOATSPEED
}
