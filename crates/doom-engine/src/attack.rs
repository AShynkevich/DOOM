// SPDX-License-Identifier: GPL-2.0-only

//! Hitscan/missile attacks and line use (`p_map.c` tails).

use doom_core::angle::Angle;
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_div, fixed_mul};
use doom_core::info::{
    MF_NOBLOOD, MF_SHADOW, MF_SHOOTABLE, MT_BLOOD, MT_PUFF, S_BLOOD2, S_BLOOD3, S_PUFF3,
};
use doom_core::sounds::SFX_NOWAY;
use doom_core::tables::ANGLETOFINESHIFT;

use crate::game::GameState;
use crate::ids::{LineId, MobjId};
use crate::level::ML_TWOSIDED;
use crate::maputl::{
    Intercept, InterceptKind, aprox_distance, fine_angle_cos, fine_angle_sin, line_opening,
    point_on_side, point_to_angle2,
};
use crate::movement::{PT_ADDLINES, PT_ADDTHINGS};
use crate::sound::SoundOrigin;

pub const USERANGE: Fixed = 64 * FRACUNIT;
pub const MELEERANGE: Fixed = 64 * FRACUNIT;
pub const MISSILERANGE: Fixed = 32 * 64 * FRACUNIT;

impl GameState {
    /// `P_AimLineAttack`.
    pub fn aim_line_attack(&mut self, t1: MobjId, mut angle: Angle, distance: Fixed) -> Fixed {
        let (x, y, z, height) = {
            let mo = &self.mobjs[t1.index()];
            (mo.x, mo.y, mo.z, mo.height)
        };
        angle >>= ANGLETOFINESHIFT;
        let fine = angle as usize;
        self.shoot_thing = Some(t1);
        let x2 = x.wrapping_add((distance >> FRACBITS).wrapping_mul(fine_angle_cos(fine)));
        let y2 = y.wrapping_add((distance >> FRACBITS).wrapping_mul(fine_angle_sin(fine)));
        self.shoot_z = z.wrapping_add(height >> 1).wrapping_add(8 * FRACUNIT);
        self.top_slope = 100 * FRACUNIT / 160;
        self.bottom_slope = -100 * FRACUNIT / 160;
        self.attack_range = distance;
        self.line_target = None;
        self.path_traverse(x, y, x2, y2, PT_ADDLINES | PT_ADDTHINGS);
        let intercepts = self.intercepts.clone();
        for intercept in intercepts {
            if !self.aim_traverse(&intercept) {
                break;
            }
        }
        if self.line_target.is_some() {
            self.aim_slope
        } else {
            0
        }
    }

    fn aim_traverse(&mut self, intercept: &Intercept) -> bool {
        match intercept.kind {
            InterceptKind::Line(line_id) => {
                let (twosided, front, back) = {
                    let level = self.level.as_ref().unwrap();
                    let line = &level.lines[line_id.index()];
                    (
                        line.flags & ML_TWOSIDED != 0,
                        line.front_sector,
                        line.back_sector,
                    )
                };
                if !twosided {
                    return false;
                }
                let opening = line_opening(self.level.as_ref().unwrap(), line_id);
                if opening.open_bottom >= opening.open_top {
                    return false;
                }
                let dist = fixed_mul(self.attack_range, intercept.frac);
                let (front_floor, front_ceil, back_floor, back_ceil) = {
                    let level = self.level.as_ref().unwrap();
                    let f = &level.sectors[front.unwrap().index()];
                    let b = &level.sectors[back.unwrap().index()];
                    (
                        f.floor_height,
                        f.ceiling_height,
                        b.floor_height,
                        b.ceiling_height,
                    )
                };
                if front_floor != back_floor {
                    let slope = fixed_div(opening.open_bottom.wrapping_sub(self.shoot_z), dist);
                    if slope > self.bottom_slope {
                        self.bottom_slope = slope;
                    }
                }
                if front_ceil != back_ceil {
                    let slope = fixed_div(opening.open_top.wrapping_sub(self.shoot_z), dist);
                    if slope < self.top_slope {
                        self.top_slope = slope;
                    }
                }
                self.top_slope > self.bottom_slope
            }
            InterceptKind::Thing(thing_id) => {
                if self.shoot_thing == Some(thing_id) {
                    return true;
                }
                let (flags, z, height) = {
                    let th = &self.mobjs[thing_id.index()];
                    (th.flags, th.z, th.height)
                };
                if flags & MF_SHOOTABLE == 0 {
                    return true;
                }
                let dist = fixed_mul(self.attack_range, intercept.frac);
                let thing_top = fixed_div(z.wrapping_add(height).wrapping_sub(self.shoot_z), dist);
                if thing_top < self.bottom_slope {
                    return true;
                }
                let thing_bottom = fixed_div(z.wrapping_sub(self.shoot_z), dist);
                if thing_bottom > self.top_slope {
                    return true;
                }
                let thing_top = thing_top.min(self.top_slope);
                let thing_bottom = thing_bottom.max(self.bottom_slope);
                self.aim_slope = thing_top.wrapping_add(thing_bottom) / 2;
                self.line_target = Some(thing_id);
                false
            }
        }
    }

    /// `P_LineAttack`.
    pub fn line_attack(
        &mut self,
        t1: MobjId,
        mut angle: Angle,
        distance: Fixed,
        slope: Fixed,
        damage: i32,
    ) {
        let (x, y, z, height) = {
            let mo = &self.mobjs[t1.index()];
            (mo.x, mo.y, mo.z, mo.height)
        };
        angle >>= ANGLETOFINESHIFT;
        let fine = angle as usize;
        self.shoot_thing = Some(t1);
        self.la_damage = damage;
        let x2 = x.wrapping_add((distance >> FRACBITS).wrapping_mul(fine_angle_cos(fine)));
        let y2 = y.wrapping_add((distance >> FRACBITS).wrapping_mul(fine_angle_sin(fine)));
        self.shoot_z = z.wrapping_add(height >> 1).wrapping_add(8 * FRACUNIT);
        self.attack_range = distance;
        self.aim_slope = slope;
        self.path_traverse(x, y, x2, y2, PT_ADDLINES | PT_ADDTHINGS);
        let intercepts = self.intercepts.clone();
        for intercept in intercepts {
            if !self.shoot_traverse(&intercept) {
                break;
            }
        }
    }

    fn shoot_traverse(&mut self, intercept: &Intercept) -> bool {
        let trace = self.trace;
        match intercept.kind {
            InterceptKind::Line(line_id) => {
                let (special, twosided, front, back) = {
                    let level = self.level.as_ref().unwrap();
                    let line = &level.lines[line_id.index()];
                    (
                        line.special,
                        line.flags & ML_TWOSIDED != 0,
                        line.front_sector,
                        line.back_sector,
                    )
                };
                if special != 0 {
                    self.shoot_special_line(line_id);
                }
                if twosided {
                    let opening = line_opening(self.level.as_ref().unwrap(), line_id);
                    let dist = fixed_mul(self.attack_range, intercept.frac);
                    let (ff, fc, bf, bc) = {
                        let level = self.level.as_ref().unwrap();
                        let f = &level.sectors[front.unwrap().index()];
                        let b = &level.sectors[back.unwrap().index()];
                        (
                            f.floor_height,
                            f.ceiling_height,
                            b.floor_height,
                            b.ceiling_height,
                        )
                    };
                    if ff != bf {
                        let slope = fixed_div(opening.open_bottom.wrapping_sub(self.shoot_z), dist);
                        if slope > self.aim_slope {
                            return self.hit_shoot_line(line_id, intercept.frac);
                        }
                    }
                    if fc != bc {
                        let slope = fixed_div(opening.open_top.wrapping_sub(self.shoot_z), dist);
                        if slope < self.aim_slope {
                            return self.hit_shoot_line(line_id, intercept.frac);
                        }
                    }
                    return true;
                }
                self.hit_shoot_line(line_id, intercept.frac)
            }
            InterceptKind::Thing(thing_id) => {
                if self.shoot_thing == Some(thing_id) {
                    return true;
                }
                let (flags, z, height) = {
                    let th = &self.mobjs[thing_id.index()];
                    (th.flags, th.z, th.height)
                };
                if flags & MF_SHOOTABLE == 0 {
                    return true;
                }
                let dist = fixed_mul(self.attack_range, intercept.frac);
                let thing_top = fixed_div(z.wrapping_add(height).wrapping_sub(self.shoot_z), dist);
                if thing_top < self.aim_slope {
                    return true;
                }
                let thing_bottom = fixed_div(z.wrapping_sub(self.shoot_z), dist);
                if thing_bottom > self.aim_slope {
                    return true;
                }
                if self.mouselook_active {
                    // Track the actually-hit target for melee sounds/aiming
                    // without altering the vanilla autoaim path.
                    self.line_target = Some(thing_id);
                }
                let frac = intercept
                    .frac
                    .wrapping_sub(fixed_div(10 * FRACUNIT, self.attack_range));
                let x = trace.x.wrapping_add(fixed_mul(trace.dx, frac));
                let y = trace.y.wrapping_add(fixed_mul(trace.dy, frac));
                let z = self.shoot_z.wrapping_add(fixed_mul(
                    self.aim_slope,
                    fixed_mul(frac, self.attack_range),
                ));
                if flags & MF_NOBLOOD != 0 {
                    self.spawn_puff(x, y, z);
                } else {
                    self.spawn_blood(x, y, z, self.la_damage);
                }
                if self.la_damage != 0 {
                    let shooter = self.shoot_thing;
                    self.damage_mobj(thing_id, shooter, shooter, self.la_damage);
                }
                false
            }
        }
    }

    fn hit_shoot_line(&mut self, line_id: LineId, in_frac: Fixed) -> bool {
        let trace = self.trace;
        let frac = in_frac.wrapping_sub(fixed_div(4 * FRACUNIT, self.attack_range));
        let x = trace.x.wrapping_add(fixed_mul(trace.dx, frac));
        let y = trace.y.wrapping_add(fixed_mul(trace.dy, frac));
        let z = self.shoot_z.wrapping_add(fixed_mul(
            self.aim_slope,
            fixed_mul(frac, self.attack_range),
        ));
        let (front, back) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.front_sector, line.back_sector)
        };
        let front_ceil_pic =
            self.level.as_ref().unwrap().sectors[front.unwrap().index()].ceiling_pic;
        if front_ceil_pic == self.resources.sky_flat {
            let front_ceil =
                self.level.as_ref().unwrap().sectors[front.unwrap().index()].ceiling_height;
            if z > front_ceil {
                return false;
            }
            if let Some(back) = back {
                let back_ceil_pic = self.level.as_ref().unwrap().sectors[back.index()].ceiling_pic;
                if back_ceil_pic == self.resources.sky_flat {
                    return false;
                }
            }
        }
        self.spawn_puff(x, y, z);
        false
    }

    /// `P_SpawnPuff`.
    pub fn spawn_puff(&mut self, x: Fixed, y: Fixed, mut z: Fixed) {
        z = z.wrapping_add((self.rng.p_random() - self.rng.p_random()).wrapping_shl(10));
        if let Ok(th) = self.spawn_mobj(x, y, z, MT_PUFF) {
            self.mobjs[th.index()].momz = FRACUNIT;
            let r = self.rng.p_random() & 3;
            let mo = &mut self.mobjs[th.index()];
            mo.tics -= r;
            if mo.tics < 1 {
                mo.tics = 1;
            }
            if self.attack_range == MELEERANGE {
                let _ = self.set_mobj_state(th, S_PUFF3);
            }
        }
    }

    /// `P_SpawnBlood`.
    pub fn spawn_blood(&mut self, x: Fixed, y: Fixed, mut z: Fixed, damage: i32) {
        z = z.wrapping_add((self.rng.p_random() - self.rng.p_random()).wrapping_shl(10));
        if let Ok(th) = self.spawn_mobj(x, y, z, MT_BLOOD) {
            self.mobjs[th.index()].momz = FRACUNIT * 2;
            let r = self.rng.p_random() & 3;
            let mo = &mut self.mobjs[th.index()];
            mo.tics -= r;
            if mo.tics < 1 {
                mo.tics = 1;
            }
            if (9..=12).contains(&damage) {
                let _ = self.set_mobj_state(th, S_BLOOD2);
            } else if damage < 9 {
                let _ = self.set_mobj_state(th, S_BLOOD3);
            }
        }
    }

    /// `P_SpawnMissile`.
    pub fn spawn_missile(
        &mut self,
        source: MobjId,
        dest: MobjId,
        mobj_type: usize,
    ) -> Option<MobjId> {
        let speed = self.mobj_speed(mobj_type);
        let (sx, sy, sz) = {
            let s = &self.mobjs[source.index()];
            (s.x, s.y, s.z)
        };
        let th = self
            .spawn_mobj(sx, sy, sz.wrapping_add(4 * 8 * FRACUNIT), mobj_type)
            .ok()?;
        let see_sound = self.mobjs[th.index()].info().see_sound;
        if see_sound != 0 {
            self.start_sound(Some(SoundOrigin::Mobj(th)), see_sound);
        }
        self.mobjs[th.index()].target = Some(source);
        let (dx, dy, dz, dest_flags) = {
            let d = &self.mobjs[dest.index()];
            (d.x, d.y, d.z, d.flags)
        };
        let mut an = point_to_angle2(sx, sy, dx, dy);
        if dest_flags & MF_SHADOW != 0 {
            an = an.wrapping_add(((self.rng.p_random() - self.rng.p_random()) << 20) as u32);
        }
        self.mobjs[th.index()].angle = an;
        let fine = (an >> ANGLETOFINESHIFT) as usize;
        self.mobjs[th.index()].momx = fixed_mul(speed, fine_angle_cos(fine));
        self.mobjs[th.index()].momy = fixed_mul(speed, fine_angle_sin(fine));
        let mut dist = aprox_distance(dx.wrapping_sub(sx), dy.wrapping_sub(sy)) / speed;
        if dist < 1 {
            dist = 1;
        }
        self.mobjs[th.index()].momz = dz.wrapping_sub(sz) / dist;
        self.check_missile_spawn(th);
        Some(th)
    }

    /// `P_SpawnPlayerMissile`.
    pub fn spawn_player_missile(&mut self, source: MobjId, mobj_type: usize) -> Option<MobjId> {
        let (sx, sy, sz, base_angle) = {
            let s = &self.mobjs[source.index()];
            (s.x, s.y, s.z, s.angle)
        };
        let (an, slope) = if self.mouselook_active {
            self.line_target = None;
            (base_angle, self.mouselook_slope)
        } else {
            let mut an = base_angle;
            let mut slope = self.aim_line_attack(source, an, 16 * 64 * FRACUNIT);
            if self.line_target.is_none() {
                an = an.wrapping_add(1 << 26);
                slope = self.aim_line_attack(source, an, 16 * 64 * FRACUNIT);
                if self.line_target.is_none() {
                    an = an.wrapping_sub(2 << 26);
                    slope = self.aim_line_attack(source, an, 16 * 64 * FRACUNIT);
                }
                if self.line_target.is_none() {
                    an = base_angle;
                    slope = 0;
                }
            }
            (an, slope)
        };
        let z = sz.wrapping_add(4 * 8 * FRACUNIT);
        let th = self.spawn_mobj(sx, sy, z, mobj_type).ok()?;
        let see_sound = self.mobjs[th.index()].info().see_sound;
        if see_sound != 0 {
            self.start_sound(Some(SoundOrigin::Mobj(th)), see_sound);
        }
        self.mobjs[th.index()].target = Some(source);
        self.mobjs[th.index()].angle = an;
        let speed = self.mobj_speed(mobj_type);
        let fine = (an >> ANGLETOFINESHIFT) as usize;
        self.mobjs[th.index()].momx = fixed_mul(speed, fine_angle_cos(fine));
        self.mobjs[th.index()].momy = fixed_mul(speed, fine_angle_sin(fine));
        self.mobjs[th.index()].momz = fixed_mul(speed, slope);
        self.check_missile_spawn(th);
        Some(th)
    }

    fn check_missile_spawn(&mut self, th: MobjId) {
        let r = self.rng.p_random() & 3;
        let (x, y, z, momx, momy, momz) = {
            let mo = &mut self.mobjs[th.index()];
            mo.tics -= r;
            if mo.tics < 1 {
                mo.tics = 1;
            }
            (mo.x, mo.y, mo.z, mo.momx, mo.momy, mo.momz)
        };
        let nx = x.wrapping_add(momx >> 1);
        let ny = y.wrapping_add(momy >> 1);
        let nz = z.wrapping_add(momz >> 1);
        {
            let mo = &mut self.mobjs[th.index()];
            mo.x = nx;
            mo.y = ny;
            mo.z = nz;
        }
        if !self.try_move(th, nx, ny) {
            self.explode_missile(th);
        }
    }

    /// `P_UseLines` + `PTR_UseTraverse`.
    pub fn use_lines(&mut self, player_index: usize) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        let (x1, y1, angle) = {
            let mo = &self.mobjs[mo_id.index()];
            (mo.x, mo.y, mo.angle)
        };
        self.use_thing = Some(mo_id);
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let x2 = x1.wrapping_add((USERANGE >> FRACBITS).wrapping_mul(fine_angle_cos(fine)));
        let y2 = y1.wrapping_add((USERANGE >> FRACBITS).wrapping_mul(fine_angle_sin(fine)));
        self.path_traverse(x1, y1, x2, y2, PT_ADDLINES);
        let intercepts = self.intercepts.clone();
        for intercept in intercepts {
            let InterceptKind::Line(line_id) = intercept.kind else {
                continue;
            };
            let special = self.level.as_ref().unwrap().lines[line_id.index()].special;
            if special == 0 {
                let opening = line_opening(self.level.as_ref().unwrap(), line_id);
                if opening.open_range <= 0 {
                    self.start_sound(Some(SoundOrigin::Mobj(mo_id)), SFX_NOWAY);
                    break;
                }
                continue;
            }
            let (ux, uy) = {
                let mo = &self.mobjs[mo_id.index()];
                (mo.x, mo.y)
            };
            let side =
                usize::from(point_on_side(self.level.as_ref().unwrap(), ux, uy, line_id) == 1);
            let _ = self.use_special_line(mo_id, line_id, side);
            break;
        }
    }
}
