// SPDX-License-Identifier: GPL-2.0-only

//! Player thinking/movement (`p_user.c`) and weapon selection subset.

use doom_core::angle::{ANG90, ANG180, FINEMASK};
use doom_core::fixed::{FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{MF_JUSTATTACKED, MF_NOCLIP, MF_SHADOW, S_PLAY, S_PLAY_RUN1};
use doom_core::tables::{ANGLETOFINESHIFT, FINEANGLES};

use crate::game::{
    AM_CLIP, CF_NOCLIP, CF_NOMOMENTUM, GameMode, GameState, MAXPLAYERS, NUMWEAPONS, PlayerState,
    VIEWHEIGHT, WP_BFG, WP_CHAINSAW, WP_FIST, WP_PLASMA, WP_SHOTGUN, WP_SUPERSHOTGUN,
};
use crate::ids::MobjId;
use crate::maputl::{fine_angle_cos, fine_angle_sin, point_to_angle2};

const MAXBOB: Fixed = 0x100000;
const INVERSECOLORMAP: i32 = 32;
const ANG5: u32 = ANG90 / 18;

// Button/action codes (`buttoncode_t` in d_event.h).
pub const BT_ATTACK: u8 = 1;
pub const BT_USE: u8 = 2;
pub const BT_SPECIAL: u8 = 128;
pub const BT_CHANGE: u8 = 4;
pub const BT_WEAPONMASK: u8 = 8 + 16 + 32;
pub const BT_WEAPONSHIFT: u8 = 3;

// Power indices (`powertype_t` in doomdef.h).
const PW_INVULNERABILITY: usize = 0;
const PW_STRENGTH: usize = 1;
const PW_INVISIBILITY: usize = 2;
const PW_IRONFEET: usize = 3;
const PW_INFRARED: usize = 5;

impl GameState {
    /// `P_Thrust`.
    pub fn thrust(&mut self, player_index: usize, angle: u32, move_amount: Fixed) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        let fine = (angle >> ANGLETOFINESHIFT) as usize;
        let mo = &mut self.mobjs[mo_id.index()];
        mo.momx = mo
            .momx
            .wrapping_add(fixed_mul(move_amount, fine_angle_cos(fine)));
        mo.momy = mo
            .momy
            .wrapping_add(fixed_mul(move_amount, fine_angle_sin(fine)));
    }

    /// `P_CalcHeight`.
    pub fn calc_height(&mut self, player_index: usize) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        let (momx, momy, z, ceiling_z) = {
            let mo = &self.mobjs[mo_id.index()];
            (mo.momx, mo.momy, mo.z, mo.ceilingz)
        };
        let mut bob = fixed_mul(momx, momx).wrapping_add(fixed_mul(momy, momy));
        bob >>= 2;
        if bob > MAXBOB {
            bob = MAXBOB;
        }
        self.players[player_index].bob = bob;

        if (self.players[player_index].cheats & CF_NOMOMENTUM != 0) || !self.on_ground {
            let mut view_z = z.wrapping_add(VIEWHEIGHT);
            if view_z > ceiling_z.wrapping_sub(4 * FRACUNIT) {
                view_z = ceiling_z.wrapping_sub(4 * FRACUNIT);
            }
            self.players[player_index].view_z = view_z;
            self.players[player_index].view_z =
                z.wrapping_add(self.players[player_index].view_height);
            return;
        }

        let angle =
            ((FINEANGLES as i32 / 20).wrapping_mul(self.leveltime) as u32 & FINEMASK) as usize;
        let bob_offset = fixed_mul(bob / 2, fine_angle_sin(angle));

        if self.players[player_index].player_state == PlayerState::Live {
            let player = &mut self.players[player_index];
            player.view_height = player.view_height.wrapping_add(player.delta_view_height);
            if player.view_height > VIEWHEIGHT {
                player.view_height = VIEWHEIGHT;
                player.delta_view_height = 0;
            }
            if player.view_height < VIEWHEIGHT / 2 {
                player.view_height = VIEWHEIGHT / 2;
                if player.delta_view_height <= 0 {
                    player.delta_view_height = 1;
                }
            }
            if player.delta_view_height != 0 {
                player.delta_view_height = player.delta_view_height.wrapping_add(FRACUNIT / 4);
                if player.delta_view_height == 0 {
                    player.delta_view_height = 1;
                }
            }
        }
        let mut view_z = z
            .wrapping_add(self.players[player_index].view_height)
            .wrapping_add(bob_offset);
        if view_z > ceiling_z.wrapping_sub(4 * FRACUNIT) {
            view_z = ceiling_z.wrapping_sub(4 * FRACUNIT);
        }
        self.players[player_index].view_z = view_z;
    }

    /// `P_MovePlayer`.
    pub fn move_player(&mut self, player_index: usize) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        let cmd = self.players[player_index].cmd;
        {
            let mo = &mut self.mobjs[mo_id.index()];
            mo.angle = mo
                .angle
                .wrapping_add((i32::from(cmd.angle_turn).wrapping_shl(16)) as u32);
        }
        let (z, floorz, angle, state) = {
            let mo = &self.mobjs[mo_id.index()];
            (mo.z, mo.floorz, mo.angle, mo.state)
        };
        self.on_ground = z <= floorz;
        if cmd.forward_move != 0 && self.on_ground {
            self.thrust(
                player_index,
                angle,
                i32::from(cmd.forward_move).wrapping_mul(2048),
            );
        }
        if cmd.side_move != 0 && self.on_ground {
            self.thrust(
                player_index,
                angle.wrapping_sub(ANG90),
                i32::from(cmd.side_move).wrapping_mul(2048),
            );
        }
        if (cmd.forward_move != 0 || cmd.side_move != 0) && state == S_PLAY {
            let _ = self.set_mobj_state(mo_id, S_PLAY_RUN1);
        }
    }

    /// `P_DeathThink` (psprite updates still TODO).
    pub fn death_think(&mut self, player_index: usize) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        self.move_psprites(player_index);
        {
            let player = &mut self.players[player_index];
            if player.view_height > 6 * FRACUNIT {
                player.view_height -= FRACUNIT;
            }
            if player.view_height < 6 * FRACUNIT {
                player.view_height = 6 * FRACUNIT;
            }
            player.delta_view_height = 0;
        }
        let (z, floorz) = {
            let mo = &self.mobjs[mo_id.index()];
            (mo.z, mo.floorz)
        };
        self.on_ground = z <= floorz;
        self.calc_height(player_index);

        let (attacker, mx, my) = {
            let player = &self.players[player_index];
            let mo = &self.mobjs[mo_id.index()];
            (player.attacker, mo.x, mo.y)
        };
        if let Some(attacker_id) = attacker
            && attacker_id != mo_id
        {
            let (ax, ay) = {
                let mo = &self.mobjs[attacker_id.index()];
                (mo.x, mo.y)
            };
            let angle = point_to_angle2(mx, my, ax, ay);
            let mo = &mut self.mobjs[mo_id.index()];
            let delta = angle.wrapping_sub(mo.angle);
            if delta < ANG5 || delta > ANG5.wrapping_neg() {
                mo.angle = angle;
                let player = &mut self.players[player_index];
                if player.damage_count != 0 {
                    player.damage_count -= 1;
                }
            } else if delta < ANG180 {
                mo.angle = mo.angle.wrapping_add(ANG5);
            } else {
                mo.angle = mo.angle.wrapping_sub(ANG5);
            }
        } else if self.players[player_index].damage_count != 0 {
            self.players[player_index].damage_count -= 1;
        }

        if self.players[player_index].cmd.buttons & BT_USE != 0 {
            self.players[player_index].player_state = PlayerState::Reborn;
        }
    }

    /// `P_PlayerThink` subset (no psprites/use-lines/special sectors yet).
    pub fn player_think(&mut self, player_index: usize) {
        let Some(mo_id) = self.players[player_index].mo else {
            return;
        };
        if self.players[player_index].cheats & CF_NOCLIP != 0 {
            self.mobjs[mo_id.index()].flags |= MF_NOCLIP;
        } else {
            self.mobjs[mo_id.index()].flags &= !MF_NOCLIP;
        }

        let mut cmd = self.players[player_index].cmd;
        if self.mobjs[mo_id.index()].flags & MF_JUSTATTACKED != 0 {
            cmd.angle_turn = 0;
            cmd.forward_move = 100;
            cmd.side_move = 0;
            self.mobjs[mo_id.index()].flags &= !MF_JUSTATTACKED;
            self.players[player_index].cmd = cmd;
        }

        if self.players[player_index].player_state == PlayerState::Dead {
            self.death_think(player_index);
            return;
        }

        if self.mobjs[mo_id.index()].reactiontime != 0 {
            self.mobjs[mo_id.index()].reactiontime -= 1;
        } else {
            self.move_player(player_index);
        }
        self.calc_height(player_index);
        self.player_in_special_sector(player_index);

        if cmd.buttons & BT_SPECIAL != 0 {
            cmd.buttons = 0;
        }
        if cmd.buttons & BT_CHANGE != 0 {
            let mut new_weapon = ((cmd.buttons & BT_WEAPONMASK) >> BT_WEAPONSHIFT) as usize;
            let player = &self.players[player_index];
            if new_weapon < NUMWEAPONS {
                if new_weapon == WP_FIST
                    && player.weapon_owned[WP_CHAINSAW]
                    && !(player.ready_weapon == WP_CHAINSAW && player.powers[PW_STRENGTH] != 0)
                {
                    new_weapon = WP_CHAINSAW;
                }
                if self.game_mode == GameMode::Commercial
                    && new_weapon == WP_SHOTGUN
                    && player.weapon_owned[WP_SUPERSHOTGUN]
                    && player.ready_weapon != WP_SUPERSHOTGUN
                {
                    new_weapon = WP_SUPERSHOTGUN;
                }
                if player.weapon_owned[new_weapon]
                    && new_weapon != player.ready_weapon
                    && ((new_weapon != WP_PLASMA && new_weapon != WP_BFG)
                        || self.game_mode != GameMode::Shareware)
                {
                    self.players[player_index].pending_weapon = new_weapon;
                }
            }
        }
        if cmd.buttons & BT_USE != 0 {
            if !self.players[player_index].use_down {
                self.use_lines(player_index);
                self.players[player_index].use_down = true;
            }
        } else {
            self.players[player_index].use_down = false;
        }
        self.move_psprites(player_index);

        // Counter/powerup timers.
        {
            let player = &mut self.players[player_index];
            if player.powers[PW_STRENGTH] != 0 {
                player.powers[PW_STRENGTH] += 1;
            }
            if player.powers[PW_INVULNERABILITY] != 0 {
                player.powers[PW_INVULNERABILITY] -= 1;
            }
            if player.powers[PW_INVISIBILITY] != 0 {
                player.powers[PW_INVISIBILITY] -= 1;
                if player.powers[PW_INVISIBILITY] == 0 {
                    self.mobjs[mo_id.index()].flags &= !MF_SHADOW;
                }
            }
            if player.powers[PW_INFRARED] != 0 {
                player.powers[PW_INFRARED] -= 1;
            }
            if player.powers[PW_IRONFEET] != 0 {
                player.powers[PW_IRONFEET] -= 1;
            }
            if player.damage_count != 0 {
                player.damage_count -= 1;
            }
            if player.bonus_count != 0 {
                player.bonus_count -= 1;
            }

            let powers = player.powers;
            if powers[PW_INVULNERABILITY] != 0 {
                if powers[PW_INVULNERABILITY] > 4 * 32 || powers[PW_INVULNERABILITY] & 8 != 0 {
                    player.fixed_colormap = INVERSECOLORMAP;
                } else {
                    player.fixed_colormap = 0;
                }
            } else if powers[PW_INFRARED] != 0 {
                if powers[PW_INFRARED] > 4 * 32 || powers[PW_INFRARED] & 8 != 0 {
                    player.fixed_colormap = 1;
                } else {
                    player.fixed_colormap = 0;
                }
            } else {
                player.fixed_colormap = 0;
            }
        }
        self.players[player_index].cmd = cmd;
    }
}

// Keep constants/indices referenced by tests or future code explicit.
const _: () = {
    assert!(AM_CLIP == 0);
    assert!(MAXPLAYERS == 4);
};

#[allow(dead_code)]
fn _mobj_id_visible(_: MobjId) {}
