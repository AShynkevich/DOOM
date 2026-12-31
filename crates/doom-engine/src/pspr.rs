// SPDX-License-Identifier: GPL-2.0-only

//! Weapon overlay sprites and weapon actions (`p_pspr.c`).

use doom_core::angle::FINEMASK;
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{
    Action, MF_JUSTATTACKED, S_CHAIN1, S_NULL, S_PLAY, S_PLAY_ATK1, S_PLAY_ATK2, S_SAW, STATES,
};
use doom_core::sounds::{
    SFX_BFG, SFX_DBCLS, SFX_DBLOAD, SFX_DBOPN, SFX_DSHTGN, SFX_PISTOL, SFX_PUNCH, SFX_SAWFUL,
    SFX_SAWHIT, SFX_SAWIDL, SFX_SAWUP, SFX_SHOTGN,
};
use doom_core::tables::FINEANGLES;

use crate::attack::{MELEERANGE, MISSILERANGE};
use crate::game::{
    AM_CELL, AM_CLIP, AM_MISL, AM_NOAMMO, AM_SHELL, GameMode, GameState, NUMAMMO, NUMPSPRITES,
    PlayerState, WP_BFG, WP_CHAINGUN, WP_CHAINSAW, WP_FIST, WP_MISSILE, WP_NOCHANGE, WP_PISTOL,
    WP_PLASMA, WP_SHOTGUN, WP_SUPERSHOTGUN,
};
use crate::ids::MobjId;
use crate::items::WEAPON_INFO;
use crate::maputl::{fine_angle_cos, fine_angle_sin, point_to_angle2};
use crate::player::BT_ATTACK;
use crate::sound::SoundOrigin;

const LOWERSPEED: i32 = FRACUNIT * 6;
const RAISESPEED: i32 = FRACUNIT * 6;
const WEAPONBOTTOM: i32 = 128 * FRACUNIT;
const WEAPONTOP: i32 = 32 * FRACUNIT;
const BFGCELLS: i32 = 40;

impl GameState {
    /// `P_SetupPsprites`.
    pub fn setup_psprites(&mut self, player_index: usize) {
        for psp in &mut self.players[player_index].psprites {
            psp.state = None;
            psp.tics = 0;
            psp.sx = 0;
            psp.sy = 0;
        }
        self.players[player_index].pending_weapon = self.players[player_index].ready_weapon;
        self.bring_up_weapon(player_index);
    }

    /// `P_BringUpWeapon`.
    pub fn bring_up_weapon(&mut self, player_index: usize) {
        if self.players[player_index].pending_weapon == WP_NOCHANGE {
            self.players[player_index].pending_weapon = self.players[player_index].ready_weapon;
        }
        let weapon = self.players[player_index].pending_weapon;
        if weapon == WP_CHAINSAW
            && let Some(mo) = self.players[player_index].mo
        {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_SAWUP);
        }
        let new_state = WEAPON_INFO[weapon].up_state;
        self.players[player_index].pending_weapon = WP_NOCHANGE;
        self.players[player_index].psprites[0].sy = WEAPONBOTTOM;
        self.set_psprite(player_index, 0, new_state);
    }

    /// `P_SetPsprite`.
    pub fn set_psprite(&mut self, player_index: usize, position: usize, mut state_num: usize) {
        loop {
            if state_num == S_NULL {
                self.players[player_index].psprites[position].state = None;
                break;
            }
            let state = STATES[state_num];
            {
                let psp = &mut self.players[player_index].psprites[position];
                psp.state = Some(state_num);
                psp.tics = state.tics;
                if state.misc1 != 0 {
                    psp.sx = Fixed::from(state.misc1) << FRACBITS;
                    psp.sy = Fixed::from(state.misc2) << FRACBITS;
                }
            }
            if state.action != Action::None {
                self.run_psprite_action(player_index, position, state.action);
                if self.players[player_index].psprites[position]
                    .state
                    .is_none()
                {
                    break;
                }
            }
            let current = self.players[player_index].psprites[position]
                .state
                .expect("state set");
            state_num = STATES[current].next_state;
            if self.players[player_index].psprites[position].tics != 0 {
                break;
            }
        }
    }

    /// `P_MovePsprites`.
    pub fn move_psprites(&mut self, player_index: usize) {
        for i in 0..NUMPSPRITES {
            let state = self.players[player_index].psprites[i].state;
            if let Some(state_id) = state
                && self.players[player_index].psprites[i].tics != -1
            {
                let tics = self.players[player_index].psprites[i].tics - 1;
                self.players[player_index].psprites[i].tics = tics;
                if tics == 0 {
                    let next = STATES[state_id].next_state;
                    self.set_psprite(player_index, i, next);
                }
            }
        }
        let weapon_sx = self.players[player_index].psprites[0].sx;
        let weapon_sy = self.players[player_index].psprites[0].sy;
        self.players[player_index].psprites[1].sx = weapon_sx;
        self.players[player_index].psprites[1].sy = weapon_sy;
    }

    /// `P_CheckAmmo`.
    pub fn check_ammo(&mut self, player_index: usize) -> bool {
        let ready = self.players[player_index].ready_weapon;
        let ammo = WEAPON_INFO[ready].ammo;
        let count = if ready == WP_BFG {
            BFGCELLS
        } else if ready == WP_SUPERSHOTGUN {
            2
        } else {
            1
        };
        if ammo == AM_NOAMMO || ammo >= NUMAMMO || self.players[player_index].ammo[ammo] >= count {
            return true;
        }
        loop {
            let player = &self.players[player_index];
            let new_weapon = if player.weapon_owned[WP_PLASMA]
                && player.ammo[AM_CELL] != 0
                && self.game_mode != GameMode::Shareware
            {
                WP_PLASMA
            } else if player.weapon_owned[WP_SUPERSHOTGUN]
                && player.ammo[AM_SHELL] > 2
                && self.game_mode == GameMode::Commercial
            {
                WP_SUPERSHOTGUN
            } else if player.weapon_owned[WP_CHAINGUN] && player.ammo[AM_CLIP] != 0 {
                WP_CHAINGUN
            } else if player.weapon_owned[WP_SHOTGUN] && player.ammo[AM_SHELL] != 0 {
                WP_SHOTGUN
            } else if player.ammo[AM_CLIP] != 0 {
                WP_PISTOL
            } else if player.weapon_owned[WP_CHAINSAW] {
                WP_CHAINSAW
            } else if player.weapon_owned[WP_MISSILE] && player.ammo[AM_MISL] != 0 {
                WP_MISSILE
            } else if player.weapon_owned[WP_BFG]
                && player.ammo[AM_CELL] > BFGCELLS
                && self.game_mode != GameMode::Shareware
            {
                WP_BFG
            } else {
                WP_FIST
            };
            self.players[player_index].pending_weapon = new_weapon;
            if new_weapon != WP_NOCHANGE {
                break;
            }
        }
        let down = WEAPON_INFO[ready].down_state;
        self.set_psprite(player_index, 0, down);
        false
    }

    /// `P_FireWeapon`.
    pub fn fire_weapon(&mut self, player_index: usize) {
        if !self.check_ammo(player_index) {
            return;
        }
        let Some(mo) = self.players[player_index].mo else {
            return;
        };
        let _ = self.set_mobj_state(mo, S_PLAY_ATK1);
        let ready = self.players[player_index].ready_weapon;
        let atk = WEAPON_INFO[ready].atk_state;
        self.set_psprite(player_index, 0, atk);
        self.noise_alert(mo, mo);
    }

    /// `P_DropWeapon`.
    pub fn drop_weapon(&mut self, player_index: usize) {
        let ready = self.players[player_index].ready_weapon;
        let down = WEAPON_INFO[ready].down_state;
        self.set_psprite(player_index, 0, down);
    }

    fn run_psprite_action(&mut self, pi: usize, psp_index: usize, action: Action) {
        match action {
            Action::Light0 => self.players[pi].extra_light = 0,
            Action::Light1 => self.players[pi].extra_light = 1,
            Action::Light2 => self.players[pi].extra_light = 2,
            Action::WeaponReady => self.action_weapon_ready(pi),
            Action::ReFire => self.action_re_fire(pi),
            Action::CheckReload => {
                let _ = self.check_ammo(pi);
            }
            Action::Lower => self.action_lower(pi),
            Action::Raise => self.action_raise(pi),
            Action::GunFlash => self.action_gun_flash(pi),
            Action::Punch => self.action_punch(pi),
            Action::Saw => self.action_saw(pi),
            Action::FirePistol => self.action_fire_pistol(pi),
            Action::FireShotgun => self.action_fire_shotgun(pi),
            Action::FireShotgun2 => self.action_fire_shotgun2(pi),
            Action::OpenShotgun2 => self.action_open_shotgun2(pi),
            Action::LoadShotgun2 => self.action_load_shotgun2(pi),
            Action::CloseShotgun2 => self.action_close_shotgun2(pi),
            Action::FireCGun => self.action_fire_cgun(pi, psp_index),
            Action::FireMissile => self.action_fire_missile(pi),
            Action::FirePlasma => self.action_fire_plasma(pi),
            Action::BFGsound => self.action_bfg_sound(pi),
            Action::FireBFG => self.action_fire_bfg(pi),
            _ => {}
        }
    }

    fn action_weapon_ready(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let mo_state = self.mobjs[mo.index()].state;
        if mo_state == S_PLAY_ATK1 || mo_state == S_PLAY_ATK2 {
            let _ = self.set_mobj_state(mo, S_PLAY);
        }
        if self.players[pi].ready_weapon == WP_CHAINSAW
            && self.players[pi].psprites[0].state == Some(S_SAW)
        {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_SAWIDL);
        }
        if self.players[pi].pending_weapon != WP_NOCHANGE || self.players[pi].health == 0 {
            let ready = self.players[pi].ready_weapon;
            let down = WEAPON_INFO[ready].down_state;
            self.set_psprite(pi, 0, down);
            return;
        }
        let cmd = self.players[pi].cmd;
        if cmd.buttons & BT_ATTACK != 0 {
            let ready = self.players[pi].ready_weapon;
            if !self.players[pi].attack_down || (ready != WP_MISSILE && ready != WP_BFG) {
                self.players[pi].attack_down = true;
                self.fire_weapon(pi);
                return;
            }
        } else {
            self.players[pi].attack_down = false;
        }
        let mut angle = (128i32.wrapping_mul(self.leveltime) as u32) & FINEMASK;
        let bob = self.players[pi].bob;
        let psp = &mut self.players[pi].psprites[0];
        psp.sx = FRACUNIT.wrapping_add(fixed_mul(bob, fine_angle_cos(angle as usize)));
        angle &= (FINEANGLES / 2 - 1) as u32;
        psp.sy = WEAPONTOP.wrapping_add(fixed_mul(bob, fine_angle_sin(angle as usize)));
    }

    fn action_re_fire(&mut self, pi: usize) {
        let cmd = self.players[pi].cmd;
        if cmd.buttons & BT_ATTACK != 0
            && self.players[pi].pending_weapon == WP_NOCHANGE
            && self.players[pi].health != 0
        {
            self.players[pi].refire += 1;
            self.fire_weapon(pi);
        } else {
            self.players[pi].refire = 0;
            let _ = self.check_ammo(pi);
        }
    }

    fn action_lower(&mut self, pi: usize) {
        self.players[pi].psprites[0].sy += LOWERSPEED;
        if self.players[pi].psprites[0].sy < WEAPONBOTTOM {
            return;
        }
        if self.players[pi].player_state == PlayerState::Dead {
            self.players[pi].psprites[0].sy = WEAPONBOTTOM;
            return;
        }
        if self.players[pi].health == 0 {
            self.set_psprite(pi, 0, S_NULL);
            return;
        }
        self.players[pi].ready_weapon = self.players[pi].pending_weapon;
        self.bring_up_weapon(pi);
    }

    fn action_raise(&mut self, pi: usize) {
        self.players[pi].psprites[0].sy -= RAISESPEED;
        if self.players[pi].psprites[0].sy > WEAPONTOP {
            return;
        }
        self.players[pi].psprites[0].sy = WEAPONTOP;
        let ready = self.players[pi].ready_weapon;
        let readystate = WEAPON_INFO[ready].ready_state;
        self.set_psprite(pi, 0, readystate);
    }

    fn action_gun_flash(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let _ = self.set_mobj_state(mo, S_PLAY_ATK2);
        let ready = self.players[pi].ready_weapon;
        let flash = WEAPON_INFO[ready].flash_state;
        self.set_psprite(pi, 1, flash);
    }

    fn player_bullet_slope(&mut self, mo: MobjId) {
        if self.mouselook_active {
            self.bullet_slope = self.mouselook_slope;
            self.line_target = None;
            return;
        }
        let mut an = self.mobjs[mo.index()].angle;
        self.bullet_slope = self.aim_line_attack(mo, an, 16 * 64 * FRACUNIT);
        if self.line_target.is_none() {
            an = an.wrapping_add(1 << 26);
            self.bullet_slope = self.aim_line_attack(mo, an, 16 * 64 * FRACUNIT);
            if self.line_target.is_none() {
                an = an.wrapping_sub(2 << 26);
                self.bullet_slope = self.aim_line_attack(mo, an, 16 * 64 * FRACUNIT);
            }
        }
    }

    fn gun_shot(&mut self, mo: MobjId, accurate: bool) {
        let damage = 5 * (self.rng.p_random() % 3 + 1);
        let mut angle = self.mobjs[mo.index()].angle;
        if !accurate {
            angle = angle.wrapping_add(
                ((self.rng.p_random() - self.rng.p_random()).wrapping_shl(18)) as u32,
            );
        }
        let slope = self.bullet_slope;
        self.line_attack(mo, angle, MISSILERANGE, slope, damage);
    }

    fn action_punch(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let mut damage = (self.rng.p_random() % 10 + 1) << 1;
        if self.players[pi].powers[1] != 0 {
            damage *= 10;
        }
        let mut angle = self.mobjs[mo.index()].angle;
        angle = angle
            .wrapping_add(((self.rng.p_random() - self.rng.p_random()).wrapping_shl(18)) as u32);
        let slope = if self.mouselook_active {
            self.line_target = None;
            self.mouselook_slope
        } else {
            self.aim_line_attack(mo, angle, MELEERANGE)
        };
        self.line_attack(mo, angle, MELEERANGE, slope, damage);
        if let Some(target_id) = self.line_target {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_PUNCH);
            let target = &self.mobjs[target_id.index()];
            let (tx, ty) = (target.x, target.y);
            let source = &self.mobjs[mo.index()];
            let new_angle = point_to_angle2(source.x, source.y, tx, ty);
            self.mobjs[mo.index()].angle = new_angle;
        }
    }

    fn action_saw(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let damage = 2 * (self.rng.p_random() % 10 + 1);
        let mut angle = self.mobjs[mo.index()].angle;
        angle = angle
            .wrapping_add(((self.rng.p_random() - self.rng.p_random()).wrapping_shl(18)) as u32);
        let slope = if self.mouselook_active {
            self.line_target = None;
            self.mouselook_slope
        } else {
            self.aim_line_attack(mo, angle, MELEERANGE + 1)
        };
        self.line_attack(mo, angle, MELEERANGE + 1, slope, damage);
        let Some(target_id) = self.line_target else {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_SAWFUL);
            return;
        };
        self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_SAWHIT);
        let (tx, ty) = {
            let t = &self.mobjs[target_id.index()];
            (t.x, t.y)
        };
        let (mx, my, ma) = {
            let m = &self.mobjs[mo.index()];
            (m.x, m.y, m.angle)
        };
        let target_angle = point_to_angle2(mx, my, tx, ty);
        let diff = target_angle.wrapping_sub(ma);
        let new_angle = if diff > doom_core::angle::ANG180 {
            if diff < (0u32).wrapping_sub(doom_core::angle::ANG90 / 20) {
                target_angle.wrapping_add(doom_core::angle::ANG90 / 21)
            } else {
                ma.wrapping_sub(doom_core::angle::ANG90 / 20)
            }
        } else if diff > doom_core::angle::ANG90 / 20 {
            target_angle.wrapping_sub(doom_core::angle::ANG90 / 21)
        } else {
            ma.wrapping_add(doom_core::angle::ANG90 / 20)
        };
        let m = &mut self.mobjs[mo.index()];
        m.angle = new_angle;
        m.flags |= MF_JUSTATTACKED;
    }

    fn action_fire_pistol(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_PISTOL);
        let _ = self.set_mobj_state(mo, S_PLAY_ATK2);
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= 1;
        }
        let flash = WEAPON_INFO[weapon].flash_state;
        self.set_psprite(pi, 1, flash);
        self.player_bullet_slope(mo);
        let accurate = self.players[pi].refire == 0;
        self.gun_shot(mo, accurate);
    }

    fn action_fire_shotgun(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_SHOTGN);
        let _ = self.set_mobj_state(mo, S_PLAY_ATK2);
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= 1;
        }
        let flash = WEAPON_INFO[weapon].flash_state;
        self.set_psprite(pi, 1, flash);
        self.player_bullet_slope(mo);
        for _ in 0..7 {
            self.gun_shot(mo, false);
        }
    }

    fn action_fire_shotgun2(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_DSHTGN);
        let _ = self.set_mobj_state(mo, S_PLAY_ATK2);
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= 2;
        }
        let flash = WEAPON_INFO[weapon].flash_state;
        self.set_psprite(pi, 1, flash);
        self.player_bullet_slope(mo);
        for _ in 0..20 {
            let damage = 5 * (self.rng.p_random() % 3 + 1);
            let mut angle = self.mobjs[mo.index()].angle;
            angle = angle.wrapping_add(
                ((self.rng.p_random() - self.rng.p_random()).wrapping_shl(19)) as u32,
            );
            let slope = self
                .bullet_slope
                .wrapping_add((self.rng.p_random() - self.rng.p_random()).wrapping_shl(5));
            self.line_attack(mo, angle, MISSILERANGE, slope, damage);
        }
    }

    fn action_fire_cgun(&mut self, pi: usize, psp_index: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_PISTOL);
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo >= NUMAMMO || self.players[pi].ammo[ammo] == 0 {
            return;
        }
        let _ = self.set_mobj_state(mo, S_PLAY_ATK2);
        self.players[pi].ammo[ammo] -= 1;
        let ps_state = self.players[pi].psprites[psp_index]
            .state
            .unwrap_or(S_CHAIN1);
        let flash = WEAPON_INFO[weapon].flash_state + (ps_state - S_CHAIN1);
        self.set_psprite(pi, 1, flash);
        self.player_bullet_slope(mo);
        let accurate = self.players[pi].refire == 0;
        self.gun_shot(mo, accurate);
    }

    fn action_fire_missile(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= 1;
        }
        let _ = self.spawn_player_missile(mo, doom_core::info::MT_ROCKET);
    }

    fn action_fire_plasma(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= 1;
        }
        let offset = (self.rng.p_random() & 1) as usize;
        let flash = WEAPON_INFO[weapon].flash_state + offset;
        self.set_psprite(pi, 1, flash);
        let _ = self.spawn_player_missile(mo, doom_core::info::MT_PLASMA);
    }

    fn action_fire_bfg(&mut self, pi: usize) {
        let Some(mo) = self.players[pi].mo else {
            return;
        };
        let weapon = self.players[pi].ready_weapon;
        let ammo = WEAPON_INFO[weapon].ammo;
        if ammo < NUMAMMO {
            self.players[pi].ammo[ammo] -= BFGCELLS;
        }
        let _ = self.spawn_player_missile(mo, doom_core::info::MT_BFG);
    }

    fn action_bfg_sound(&mut self, pi: usize) {
        if let Some(mo) = self.players[pi].mo {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_BFG);
        }
    }

    fn action_open_shotgun2(&mut self, pi: usize) {
        if let Some(mo) = self.players[pi].mo {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_DBOPN);
        }
    }

    fn action_load_shotgun2(&mut self, pi: usize) {
        if let Some(mo) = self.players[pi].mo {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_DBLOAD);
        }
    }

    fn action_close_shotgun2(&mut self, pi: usize) {
        if let Some(mo) = self.players[pi].mo {
            self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_DBCLS);
        }
        self.action_re_fire(pi);
    }
}
