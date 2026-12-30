// SPDX-License-Identifier: GPL-2.0-only

//! Weapon metadata (`d_items.c`) and pickup constants (`p_inter.c`).

use crate::game::{AM_CELL, AM_CLIP, AM_MISL, AM_NOAMMO, AM_SHELL, NUMWEAPONS};
use doom_core::info::{
    S_BFG, S_BFG1, S_BFGDOWN, S_BFGFLASH1, S_BFGUP, S_CHAIN, S_CHAIN1, S_CHAINDOWN, S_CHAINFLASH1,
    S_CHAINUP, S_DSGUN, S_DSGUN1, S_DSGUNDOWN, S_DSGUNFLASH1, S_DSGUNUP, S_MISSILE, S_MISSILE1,
    S_MISSILEDOWN, S_MISSILEFLASH1, S_MISSILEUP, S_NULL, S_PISTOL, S_PISTOL1, S_PISTOLDOWN,
    S_PISTOLFLASH, S_PISTOLUP, S_PLASMA, S_PLASMA1, S_PLASMADOWN, S_PLASMAFLASH1, S_PLASMAUP,
    S_PUNCH, S_PUNCH1, S_PUNCHDOWN, S_PUNCHUP, S_SAW, S_SAW1, S_SAWDOWN, S_SAWUP, S_SGUN, S_SGUN1,
    S_SGUNDOWN, S_SGUNFLASH1, S_SGUNUP, StateId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeaponInfo {
    pub ammo: usize,
    pub up_state: StateId,
    pub down_state: StateId,
    pub ready_state: StateId,
    pub atk_state: StateId,
    pub flash_state: StateId,
}

/// `weaponinfo` in `d_items.c` (order: fist, pistol, shotgun, chaingun,
/// missile, plasma, BFG, chainsaw, super shotgun).
pub static WEAPON_INFO: [WeaponInfo; NUMWEAPONS] = [
    WeaponInfo {
        ammo: AM_NOAMMO,
        up_state: S_PUNCHUP,
        down_state: S_PUNCHDOWN,
        ready_state: S_PUNCH,
        atk_state: S_PUNCH1,
        flash_state: S_NULL,
    },
    WeaponInfo {
        ammo: AM_CLIP,
        up_state: S_PISTOLUP,
        down_state: S_PISTOLDOWN,
        ready_state: S_PISTOL,
        atk_state: S_PISTOL1,
        flash_state: S_PISTOLFLASH,
    },
    WeaponInfo {
        ammo: AM_SHELL,
        up_state: S_SGUNUP,
        down_state: S_SGUNDOWN,
        ready_state: S_SGUN,
        atk_state: S_SGUN1,
        flash_state: S_SGUNFLASH1,
    },
    WeaponInfo {
        ammo: AM_CLIP,
        up_state: S_CHAINUP,
        down_state: S_CHAINDOWN,
        ready_state: S_CHAIN,
        atk_state: S_CHAIN1,
        flash_state: S_CHAINFLASH1,
    },
    WeaponInfo {
        ammo: AM_MISL,
        up_state: S_MISSILEUP,
        down_state: S_MISSILEDOWN,
        ready_state: S_MISSILE,
        atk_state: S_MISSILE1,
        flash_state: S_MISSILEFLASH1,
    },
    WeaponInfo {
        ammo: AM_CELL,
        up_state: S_PLASMAUP,
        down_state: S_PLASMADOWN,
        ready_state: S_PLASMA,
        atk_state: S_PLASMA1,
        flash_state: S_PLASMAFLASH1,
    },
    WeaponInfo {
        ammo: AM_CELL,
        up_state: S_BFGUP,
        down_state: S_BFGDOWN,
        ready_state: S_BFG,
        atk_state: S_BFG1,
        flash_state: S_BFGFLASH1,
    },
    WeaponInfo {
        ammo: AM_NOAMMO,
        up_state: S_SAWUP,
        down_state: S_SAWDOWN,
        ready_state: S_SAW,
        atk_state: S_SAW1,
        flash_state: S_NULL,
    },
    WeaponInfo {
        ammo: AM_SHELL,
        up_state: S_DSGUNUP,
        down_state: S_DSGUNDOWN,
        ready_state: S_DSGUN,
        atk_state: S_DSGUN1,
        flash_state: S_DSGUNFLASH1,
    },
];

pub const CLIPAMMO: [i32; 4] = [10, 4, 20, 1];
pub const BONUSADD: i32 = 6;
pub const INVULNTICS: i32 = 30 * 35;
pub const INVISTICS: i32 = 60 * 35;
pub const INFRATICS: i32 = 120 * 35;
pub const IRONTICS: i32 = 60 * 35;
