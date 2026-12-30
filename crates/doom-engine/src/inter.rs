// SPDX-License-Identifier: GPL-2.0-only

//! Object interactions (`p_inter.c`): damage/death and item pickups.

use doom_core::angle::ANG180;
use doom_core::fixed::{FRACUNIT, fixed_mul};
use doom_core::info::{
    MF_CORPSE, MF_COUNTITEM, MF_COUNTKILL, MF_DROPOFF, MF_DROPPED, MF_FLOAT, MF_JUSTHIT, MF_NOCLIP,
    MF_NOGRAVITY, MF_SHADOW, MF_SHOOTABLE, MF_SKULLFLY, MF_SOLID, MT_CHAINGUN, MT_CHAINGUY,
    MT_CLIP, MT_POSSESSED, MT_SHOTGUN, MT_SHOTGUY, MT_SKULL, MT_VILE, MT_WOLFSS, S_NULL, SPR_AMMO,
    SPR_ARM1, SPR_ARM2, SPR_BFUG, SPR_BKEY, SPR_BON1, SPR_BON2, SPR_BPAK, SPR_BROK, SPR_BSKU,
    SPR_CELL, SPR_CELP, SPR_CLIP, SPR_CSAW, SPR_LAUN, SPR_MEDI, SPR_MEGA, SPR_MGUN, SPR_PINS,
    SPR_PINV, SPR_PLAS, SPR_PMAP, SPR_PSTR, SPR_PVIS, SPR_RKEY, SPR_ROCK, SPR_RSKU, SPR_SBOX,
    SPR_SGN2, SPR_SHEL, SPR_SHOT, SPR_SOUL, SPR_STIM, SPR_SUIT, SPR_YKEY, SPR_YSKU,
};
use doom_core::sounds::{SFX_GETPOW, SFX_ITEMUP, SFX_WPNUP};
use doom_core::tables::ANGLETOFINESHIFT;

use crate::game::{
    AM_CELL, AM_CLIP, AM_MISL, AM_NOAMMO, AM_SHELL, CF_GODMODE, GameMode, GameState, MAXHEALTH,
    NUMAMMO, PlayerState, Skill, WP_BFG, WP_CHAINGUN, WP_CHAINSAW, WP_FIST, WP_MISSILE, WP_PISTOL,
    WP_PLASMA, WP_SHOTGUN, WP_SUPERSHOTGUN,
};
use crate::ids::MobjId;
use crate::items::{BONUSADD, CLIPAMMO, INFRATICS, INVISTICS, INVULNTICS, IRONTICS, WEAPON_INFO};
use crate::maputl::{fine_angle_cos, fine_angle_sin, point_to_angle2};

const BASETHRESHOLD: i32 = 100;

// Power indices (`powertype_t` in doomdef.h).
const PW_INVULNERABILITY: usize = 0;
const PW_STRENGTH: usize = 1;
const PW_INVISIBILITY: usize = 2;
const PW_IRONFEET: usize = 3;
const PW_ALLMAP: usize = 4;
const PW_INFRARED: usize = 5;

// Card indices (`card_t` in doomdef.h).
const IT_BLUECARD: usize = 0;
const IT_YELLOWCARD: usize = 1;
const IT_REDCARD: usize = 2;
const IT_BLUESKULL: usize = 3;
const IT_YELLOWSKULL: usize = 4;
const IT_REDSKULL: usize = 5;

impl GameState {
    /// `P_GiveAmmo`.
    pub fn give_ammo(&mut self, player_index: usize, ammo: usize, mut num: i32) -> bool {
        if ammo == AM_NOAMMO || ammo >= NUMAMMO {
            return false;
        }
        let player = &mut self.players[player_index];
        if player.ammo[ammo] == player.max_ammo[ammo] {
            return false;
        }
        if num != 0 {
            num *= CLIPAMMO[ammo];
        } else {
            num = CLIPAMMO[ammo] / 2;
        }
        if matches!(self.skill, Skill::Baby | Skill::Nightmare) {
            num <<= 1;
        }
        let old_ammo = player.ammo[ammo];
        player.ammo[ammo] += num;
        if player.ammo[ammo] > player.max_ammo[ammo] {
            player.ammo[ammo] = player.max_ammo[ammo];
        }
        if old_ammo != 0 {
            return true;
        }
        match ammo {
            AM_CLIP => {
                if player.ready_weapon == WP_FIST {
                    player.pending_weapon = if player.weapon_owned[WP_CHAINGUN] {
                        WP_CHAINGUN
                    } else {
                        WP_PISTOL
                    };
                }
            }
            AM_SHELL => {
                if (player.ready_weapon == WP_FIST || player.ready_weapon == WP_PISTOL)
                    && player.weapon_owned[WP_SHOTGUN]
                {
                    player.pending_weapon = WP_SHOTGUN;
                }
            }
            AM_CELL => {
                if (player.ready_weapon == WP_FIST || player.ready_weapon == WP_PISTOL)
                    && player.weapon_owned[WP_PLASMA]
                {
                    player.pending_weapon = WP_PLASMA;
                }
            }
            AM_MISL if player.ready_weapon == WP_FIST && player.weapon_owned[WP_MISSILE] => {
                player.pending_weapon = WP_MISSILE;
            }
            _ => {}
        }
        true
    }

    /// `P_GiveWeapon`.
    pub fn give_weapon(&mut self, player_index: usize, weapon: usize, dropped: bool) -> bool {
        if weapon >= WEAPON_INFO.len() {
            return false;
        }
        if self.netgame && self.deathmatch != 2 && !dropped {
            if self.players[player_index].weapon_owned[weapon] {
                return false;
            }
            {
                let player = &mut self.players[player_index];
                player.bonus_count += BONUSADD;
                player.weapon_owned[weapon] = true;
            }
            let clips = if self.deathmatch != 0 { 5 } else { 2 };
            let ammo = WEAPON_INFO[weapon].ammo;
            let _ = self.give_ammo(player_index, ammo, clips);
            self.players[player_index].pending_weapon = weapon;
            if player_index == self.console_player {
                self.start_sound(None, SFX_WPNUP);
            }
            return false;
        }
        let ammo = WEAPON_INFO[weapon].ammo;
        let gave_ammo = if ammo != AM_NOAMMO {
            self.give_ammo(player_index, ammo, if dropped { 1 } else { 2 })
        } else {
            false
        };
        let gave_weapon = if self.players[player_index].weapon_owned[weapon] {
            false
        } else {
            self.players[player_index].weapon_owned[weapon] = true;
            self.players[player_index].pending_weapon = weapon;
            true
        };
        gave_weapon || gave_ammo
    }

    /// `P_GiveBody`.
    pub fn give_body(&mut self, player_index: usize, num: i32) -> bool {
        let player = &mut self.players[player_index];
        if player.health >= MAXHEALTH {
            return false;
        }
        player.health = (player.health + num).min(MAXHEALTH);
        let health = player.health;
        if let Some(mo) = player.mo {
            self.mobjs[mo.index()].health = health;
        }
        true
    }

    /// `P_GiveArmor`.
    pub fn give_armor(&mut self, player_index: usize, armor_type: i32) -> bool {
        let hits = armor_type * 100;
        let player = &mut self.players[player_index];
        if player.armor_points >= hits {
            return false;
        }
        player.armor_type = armor_type;
        player.armor_points = hits;
        true
    }

    /// `P_GiveCard`.
    pub fn give_card(&mut self, player_index: usize, card: usize) {
        let player = &mut self.players[player_index];
        if player.cards[card] {
            return;
        }
        player.bonus_count = BONUSADD;
        player.cards[card] = true;
    }

    /// `P_GivePower`.
    pub fn give_power(&mut self, player_index: usize, power: usize) -> bool {
        if power == PW_INVULNERABILITY {
            self.players[player_index].powers[power] = INVULNTICS;
            return true;
        }
        if power == PW_INVISIBILITY {
            self.players[player_index].powers[power] = INVISTICS;
            if let Some(mo) = self.players[player_index].mo {
                self.mobjs[mo.index()].flags |= MF_SHADOW;
            }
            return true;
        }
        if power == PW_INFRARED {
            self.players[player_index].powers[power] = INFRATICS;
            return true;
        }
        if power == PW_IRONFEET {
            self.players[player_index].powers[power] = IRONTICS;
            return true;
        }
        if power == PW_STRENGTH {
            let _ = self.give_body(player_index, 100);
            self.players[player_index].powers[power] = 1;
            return true;
        }
        if self.players[player_index].powers[power] != 0 {
            return false;
        }
        self.players[player_index].powers[power] = 1;
        true
    }

    /// `P_TouchSpecialThing`.
    pub fn touch_special_thing(&mut self, special_id: MobjId, toucher_id: MobjId) {
        let (sprite, special_flags, special_z) = {
            let special = &self.mobjs[special_id.index()];
            (special.sprite, special.flags, special.z)
        };
        let (toucher_player, toucher_health, toucher_height, toucher_z) = {
            let toucher = &self.mobjs[toucher_id.index()];
            (toucher.player, toucher.health, toucher.height, toucher.z)
        };
        let delta = special_z.wrapping_sub(toucher_z);
        if delta > toucher_height || delta < -8 * FRACUNIT {
            return;
        }
        let Some(pi) = toucher_player else {
            return;
        };
        if toucher_health <= 0 {
            return;
        }

        let message: &'static str;
        let mut sound = SFX_ITEMUP;
        match sprite {
            SPR_ARM1 => {
                if !self.give_armor(pi, 1) {
                    return;
                }
                message = "Picked up the armor.";
            }
            SPR_ARM2 => {
                if !self.give_armor(pi, 2) {
                    return;
                }
                message = "Picked up the MegaArmor!";
            }
            SPR_BON1 => {
                let player = &mut self.players[pi];
                player.health = (player.health + 1).min(200);
                let health = player.health;
                if let Some(mo) = player.mo {
                    self.mobjs[mo.index()].health = health;
                }
                message = "Picked up a health bonus.";
            }
            SPR_BON2 => {
                let player = &mut self.players[pi];
                player.armor_points = (player.armor_points + 1).min(200);
                if player.armor_type == 0 {
                    player.armor_type = 1;
                }
                message = "Picked up an armor bonus.";
            }
            SPR_SOUL => {
                let player = &mut self.players[pi];
                player.health = (player.health + 100).min(200);
                let health = player.health;
                if let Some(mo) = player.mo {
                    self.mobjs[mo.index()].health = health;
                }
                message = "Supercharge!";
                sound = SFX_GETPOW;
            }
            SPR_MEGA => {
                if self.game_mode != GameMode::Commercial {
                    return;
                }
                self.players[pi].health = 200;
                let health = 200;
                if let Some(mo) = self.players[pi].mo {
                    self.mobjs[mo.index()].health = health;
                }
                let _ = self.give_armor(pi, 2);
                message = "MegaSphere!";
                sound = SFX_GETPOW;
            }
            SPR_BKEY => {
                if !self.players[pi].cards[IT_BLUECARD] {
                    message = "Picked up a blue keycard.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_BLUECARD);
                if self.netgame {
                    return;
                }
            }
            SPR_YKEY => {
                if !self.players[pi].cards[IT_YELLOWCARD] {
                    message = "Picked up a yellow keycard.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_YELLOWCARD);
                if self.netgame {
                    return;
                }
            }
            SPR_RKEY => {
                if !self.players[pi].cards[IT_REDCARD] {
                    message = "Picked up a red keycard.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_REDCARD);
                if self.netgame {
                    return;
                }
            }
            SPR_BSKU => {
                if !self.players[pi].cards[IT_BLUESKULL] {
                    message = "Picked up a blue skull key.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_BLUESKULL);
                if self.netgame {
                    return;
                }
            }
            SPR_YSKU => {
                if !self.players[pi].cards[IT_YELLOWSKULL] {
                    message = "Picked up a yellow skull key.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_YELLOWSKULL);
                if self.netgame {
                    return;
                }
            }
            SPR_RSKU => {
                if !self.players[pi].cards[IT_REDSKULL] {
                    message = "Picked up a red skull key.";
                } else {
                    message = "";
                }
                self.give_card(pi, IT_REDSKULL);
                if self.netgame {
                    return;
                }
            }
            SPR_STIM => {
                if !self.give_body(pi, 10) {
                    return;
                }
                message = "Picked up a stimpack.";
            }
            SPR_MEDI => {
                if !self.give_body(pi, 25) {
                    return;
                }
                message = if self.players[pi].health < 25 {
                    "Picked up a medikit that you REALLY need!"
                } else {
                    "Picked up a medikit."
                };
            }
            SPR_PINV => {
                if !self.give_power(pi, PW_INVULNERABILITY) {
                    return;
                }
                message = "Invulnerability!";
                sound = SFX_GETPOW;
            }
            SPR_PSTR => {
                if !self.give_power(pi, PW_STRENGTH) {
                    return;
                }
                if self.players[pi].ready_weapon != WP_FIST {
                    self.players[pi].pending_weapon = WP_FIST;
                }
                message = "Berserk!";
                sound = SFX_GETPOW;
            }
            SPR_PINS => {
                if !self.give_power(pi, PW_INVISIBILITY) {
                    return;
                }
                message = "Partial Invisibility";
                sound = SFX_GETPOW;
            }
            SPR_SUIT => {
                if !self.give_power(pi, PW_IRONFEET) {
                    return;
                }
                message = "Radiation Shielding Suit";
                sound = SFX_GETPOW;
            }
            SPR_PMAP => {
                if !self.give_power(pi, PW_ALLMAP) {
                    return;
                }
                message = "Computer Area Map";
                sound = SFX_GETPOW;
            }
            SPR_PVIS => {
                if !self.give_power(pi, PW_INFRARED) {
                    return;
                }
                message = "Light Amplification Visor";
                sound = SFX_GETPOW;
            }
            SPR_CLIP => {
                let num = if special_flags & MF_DROPPED != 0 {
                    0
                } else {
                    1
                };
                if !self.give_ammo(pi, AM_CLIP, num) {
                    return;
                }
                message = "Picked up a clip.";
            }
            SPR_AMMO => {
                if !self.give_ammo(pi, AM_CLIP, 5) {
                    return;
                }
                message = "Picked up a box of bullets.";
            }
            SPR_ROCK => {
                if !self.give_ammo(pi, AM_MISL, 1) {
                    return;
                }
                message = "Picked up a rocket.";
            }
            SPR_BROK => {
                if !self.give_ammo(pi, AM_MISL, 5) {
                    return;
                }
                message = "Picked up a box of rockets.";
            }
            SPR_CELL => {
                if !self.give_ammo(pi, AM_CELL, 1) {
                    return;
                }
                message = "Picked up an energy cell.";
            }
            SPR_CELP => {
                if !self.give_ammo(pi, AM_CELL, 5) {
                    return;
                }
                message = "Picked up an energy cell pack.";
            }
            SPR_SHEL => {
                if !self.give_ammo(pi, AM_SHELL, 1) {
                    return;
                }
                message = "Picked up 4 shotgun shells.";
            }
            SPR_SBOX => {
                if !self.give_ammo(pi, AM_SHELL, 5) {
                    return;
                }
                message = "Picked up a box of shotgun shells.";
            }
            SPR_BPAK => {
                if !self.players[pi].backpack {
                    for ammo in &mut self.players[pi].max_ammo {
                        *ammo *= 2;
                    }
                    self.players[pi].backpack = true;
                }
                for ammo in 0..NUMAMMO {
                    let _ = self.give_ammo(pi, ammo, 1);
                }
                message = "Picked up a backpack full of ammo!";
            }
            SPR_BFUG => {
                if !self.give_weapon(pi, WP_BFG, false) {
                    return;
                }
                message = "You got the BFG9000!  Oh, yes.";
                sound = SFX_WPNUP;
            }
            SPR_MGUN => {
                let dropped = special_flags & MF_DROPPED != 0;
                if !self.give_weapon(pi, WP_CHAINGUN, dropped) {
                    return;
                }
                message = "You got the chaingun!";
                sound = SFX_WPNUP;
            }
            SPR_CSAW => {
                if !self.give_weapon(pi, WP_CHAINSAW, false) {
                    return;
                }
                message = "A chainsaw!  Find some meat!";
                sound = SFX_WPNUP;
            }
            SPR_LAUN => {
                if !self.give_weapon(pi, WP_MISSILE, false) {
                    return;
                }
                message = "You got the rocket launcher!";
                sound = SFX_WPNUP;
            }
            SPR_PLAS => {
                if !self.give_weapon(pi, WP_PLASMA, false) {
                    return;
                }
                message = "You got the plasma gun!";
                sound = SFX_WPNUP;
            }
            SPR_SHOT => {
                let dropped = special_flags & MF_DROPPED != 0;
                if !self.give_weapon(pi, WP_SHOTGUN, dropped) {
                    return;
                }
                message = "You got the shotgun!";
                sound = SFX_WPNUP;
            }
            SPR_SGN2 => {
                let dropped = special_flags & MF_DROPPED != 0;
                if !self.give_weapon(pi, WP_SUPERSHOTGUN, dropped) {
                    return;
                }
                message = "You got the super shotgun!";
                sound = SFX_WPNUP;
            }
            _ => return,
        }

        if special_flags & MF_COUNTITEM != 0 {
            self.players[pi].item_count += 1;
        }
        self.remove_mobj(special_id);
        self.players[pi].bonus_count += BONUSADD;
        if !message.is_empty() {
            self.players[pi].message = Some(message.to_string());
        }
        if pi == self.console_player {
            self.start_sound(None, sound);
        }
    }

    /// `P_DamageMobj`.
    pub fn damage_mobj(
        &mut self,
        target: MobjId,
        inflictor: Option<MobjId>,
        source: Option<MobjId>,
        mut damage: i32,
    ) {
        let (target_flags, target_health, target_player, target_mass, target_spawn_health) = {
            let mo = &self.mobjs[target.index()];
            (
                mo.flags,
                mo.health,
                mo.player,
                mo.info().mass,
                mo.info().spawn_health,
            )
        };
        if target_flags & MF_SHOOTABLE == 0 || target_health <= 0 {
            return;
        }
        if target_flags & MF_SKULLFLY != 0 {
            let mo = &mut self.mobjs[target.index()];
            mo.momx = 0;
            mo.momy = 0;
            mo.momz = 0;
        }
        if target_player.is_some() && self.skill == Skill::Baby {
            damage >>= 1;
        }

        if let Some(inf_id) = inflictor {
            let inf_x = self.mobjs[inf_id.index()].x;
            let inf_y = self.mobjs[inf_id.index()].y;
            let inf_z = self.mobjs[inf_id.index()].z;
            let target_x = self.mobjs[target.index()].x;
            let target_y = self.mobjs[target.index()].y;
            let target_z = self.mobjs[target.index()].z;
            let source_is_chainsaw = source
                .and_then(|sid| self.mobjs[sid.index()].player)
                .is_some_and(|pi| self.players[pi].ready_weapon == WP_CHAINSAW);
            if target_flags & MF_NOCLIP == 0
                && (source.is_none()
                    || self.mobjs[source.unwrap().index()].player.is_none()
                    || !source_is_chainsaw)
            {
                let mut ang = point_to_angle2(inf_x, inf_y, target_x, target_y);
                let mut thrust = if target_mass != 0 {
                    damage.wrapping_mul(FRACUNIT >> 3).wrapping_mul(100) / target_mass
                } else {
                    0
                };
                if damage < 40
                    && damage > target_health
                    && target_z.wrapping_sub(inf_z) > 64 * FRACUNIT
                    && (self.rng.p_random() & 1) != 0
                {
                    ang = ang.wrapping_add(ANG180);
                    thrust = thrust.wrapping_mul(4);
                }
                let fine = (ang >> ANGLETOFINESHIFT) as usize;
                let mo = &mut self.mobjs[target.index()];
                mo.momx = mo
                    .momx
                    .wrapping_add(fixed_mul(thrust, fine_angle_cos(fine)));
                mo.momy = mo
                    .momy
                    .wrapping_add(fixed_mul(thrust, fine_angle_sin(fine)));
            }
        }

        if let Some(pi) = target_player {
            let subsector_special = {
                let subsec = self.mobjs[target.index()].subsector;
                let level = self.level.as_ref().unwrap();
                let sector = level.subsectors[subsec.index()].sector;
                level.sectors[sector.index()].special
            };
            if subsector_special == 11 && damage >= self.mobjs[target.index()].health {
                damage = self.mobjs[target.index()].health - 1;
            }
            if damage < 1000
                && (self.players[pi].cheats & CF_GODMODE != 0
                    || self.players[pi].powers[PW_INVULNERABILITY] != 0)
            {
                return;
            }
            if self.players[pi].armor_type != 0 {
                let mut saved = if self.players[pi].armor_type == 1 {
                    damage / 3
                } else {
                    damage / 2
                };
                if self.players[pi].armor_points <= saved {
                    saved = self.players[pi].armor_points;
                    self.players[pi].armor_type = 0;
                }
                self.players[pi].armor_points -= saved;
                damage -= saved;
            }
            self.players[pi].health = (self.players[pi].health - damage).max(0);
            self.players[pi].attacker = source;
            self.players[pi].damage_count = (self.players[pi].damage_count + damage).min(100);
        }

        self.mobjs[target.index()].health -= damage;
        if self.mobjs[target.index()].health <= 0 {
            self.kill_mobj(source, target);
            return;
        }

        let pain_chance = self.mobjs[target.index()].info().pain_chance;
        let roll = self.rng.p_random();
        let still_skullfly = self.mobjs[target.index()].flags & MF_SKULLFLY != 0;
        if roll < pain_chance && !still_skullfly {
            self.mobjs[target.index()].flags |= MF_JUSTHIT;
            let pain_state = self.mobjs[target.index()].info().pain_state;
            let _ = self.set_mobj_state(target, pain_state);
        }
        self.mobjs[target.index()].reactiontime = 0;

        let target_threshold = self.mobjs[target.index()].threshold;
        let target_type = self.mobjs[target.index()].mobj_type;
        let source_valid = source.is_some_and(|src| src != target);
        if (target_threshold == 0 || target_type == MT_VILE)
            && source_valid
            && self.mobjs[source.unwrap().index()].mobj_type != MT_VILE
        {
            let src = source.unwrap();
            self.mobjs[target.index()].target = Some(src);
            self.mobjs[target.index()].threshold = BASETHRESHOLD;
            let spawn_state = self.mobjs[target.index()].info().spawn_state;
            let see_state = self.mobjs[target.index()].info().see_state;
            if self.mobjs[target.index()].state == spawn_state && see_state != S_NULL {
                let _ = self.set_mobj_state(target, see_state);
            }
        }
        let _ = target_spawn_health;
    }

    /// `P_KillMobj`.
    fn kill_mobj(&mut self, source: Option<MobjId>, target: MobjId) {
        let (target_type, target_player, target_flags, spawn_health, x, y) = {
            let mo = &self.mobjs[target.index()];
            (
                mo.mobj_type,
                mo.player,
                mo.flags,
                mo.info().spawn_health,
                mo.x,
                mo.y,
            )
        };
        {
            let mo = &mut self.mobjs[target.index()];
            mo.flags &= !(MF_SHOOTABLE | MF_FLOAT | MF_SKULLFLY);
            if target_type != MT_SKULL {
                mo.flags &= !MF_NOGRAVITY;
            }
            mo.flags |= MF_CORPSE | MF_DROPOFF;
            mo.height >>= 2;
        }

        let source_player = source.and_then(|src| self.mobjs[src.index()].player);
        if let Some(spi) = source_player {
            if target_flags & MF_COUNTKILL != 0 {
                self.players[spi].kill_count += 1;
            }
            if let Some(tpi) = target_player {
                self.players[spi].frags[tpi] += 1;
            }
        } else if !self.netgame && target_flags & MF_COUNTKILL != 0 {
            self.players[0].kill_count += 1;
        }

        if let Some(tpi) = target_player {
            if source.is_none() {
                self.players[tpi].frags[tpi] += 1;
            }
            self.mobjs[target.index()].flags &= !MF_SOLID;
            self.players[tpi].player_state = PlayerState::Dead;
            self.drop_weapon(tpi);
        }

        let (xdeath_state, death_state, health) = {
            let mo = &self.mobjs[target.index()];
            (mo.info().xdeath_state, mo.info().death_state, mo.health)
        };
        let state = if health < -spawn_health && xdeath_state != S_NULL {
            xdeath_state
        } else {
            death_state
        };
        let _ = self.set_mobj_state(target, state);
        let r = self.rng.p_random() & 3;
        let mo = &mut self.mobjs[target.index()];
        mo.tics -= r;
        if mo.tics < 1 {
            mo.tics = 1;
        }

        let item = match target_type {
            MT_WOLFSS | MT_POSSESSED => MT_CLIP,
            MT_SHOTGUY => MT_SHOTGUN,
            MT_CHAINGUY => MT_CHAINGUN,
            _ => return,
        };
        if let Ok(dropped) = self.spawn_mobj(x, y, crate::game::ONFLOORZ, item) {
            self.mobjs[dropped.index()].flags |= MF_DROPPED;
        }
    }
}
