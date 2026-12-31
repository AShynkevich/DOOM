// SPDX-License-Identifier: GPL-2.0-only

//! Special lines, sector specials, doors/plats/floors/ceilings/lights
//! (`p_spec.c`, `p_switch.c`, `p_plats.c`, `p_doors.c`, `p_floor.c`,
//! `p_ceilng.c`, `p_lights.c`).

use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{
    MF_DROPPED, MF_MISSILE, MF_SHOOTABLE, MF_SOLID, MF_SPAWNCEILING, MOBJ_INFO, MT_BFG, MT_BLOOD,
    MT_BRUISERSHOT, MT_HEADSHOT, MT_IFOG, MT_PLASMA, MT_ROCKET, MT_TELEPORTMAN, MT_TFOG,
    MT_TROOPSHOT, NUMMOBJTYPES, S_GIBS,
};
use doom_core::sounds::{
    SFX_BDCLS, SFX_BDOPN, SFX_DORCLS, SFX_DOROPN, SFX_ITMBK, SFX_OOF, SFX_PSTART, SFX_PSTOP,
    SFX_STNMOV, SFX_SWTCHN, SFX_SWTCHX, SFX_TELEPT,
};

use crate::game::{CF_GODMODE, GameMode, GameState, MAXBUTTONS};
use crate::ids::{CeilingId, DoorId, FloorId, LightId, LineId, MobjId, PlatId, SectorId};
use crate::level::{ML_SECRET, ML_TWOSIDED};
use crate::maputl::{fine_angle_cos, fine_angle_sin};
use crate::resources::FlatId;
use crate::sound::SoundOrigin;

// Door types (`vldoor_e`).
pub(crate) const DOOR_NORMAL: i32 = 0;
const DOOR_CLOSE30THENOPEN: i32 = 1;
const DOOR_CLOSE: i32 = 2;
pub(crate) const DOOR_OPEN: i32 = 3;
const DOOR_RAISEIN5MINS: i32 = 4;
const DOOR_BLAZERAISE: i32 = 5;
pub(crate) const DOOR_BLAZEOPEN: i32 = 6;
const DOOR_BLAZECLOSE: i32 = 7;

const VDOORSPEED: Fixed = FRACUNIT * 2;
const VDOORWAIT: i32 = 150;
const PLATWAIT: i32 = 3;

// Plat types/status.
const PLAT_DOWNWAITUPSTAY: i32 = 1;
const PLAT_RAISEANDCHANGE: i32 = 2;
const PLAT_RAISETONEARESTANDCHANGE: i32 = 3;
const PLAT_PERPETUALRAISE: i32 = 0;
const PLAT_BLAZEDWUS: i32 = 4;
const UP: i32 = 0;
const DOWN: i32 = 1;
const WAITING: i32 = 2;
const IN_STASIS: i32 = 3;

// Floor/ceiling types (C `floor_e` numbering).
const FLOOR_LOWERFLOOR: i32 = 0;
pub(crate) const FLOOR_LOWERFLOORTOLOWEST: i32 = 1;
const FLOOR_TURBOLOWER: i32 = 2;
const FLOOR_RAISEFLOOR: i32 = 3;
const FLOOR_RAISEFLOORTONEAREST: i32 = 4;
pub(crate) const FLOOR_RAISETOTEXTURE: i32 = 5;
const FLOOR_LOWERANDCHANGE: i32 = 6;
const FLOOR_RAISEFLOOR24: i32 = 7;
const FLOOR_RAISEFLOOR24ANDCHANGE: i32 = 8;
const FLOOR_RAISEFLOORCRUSH: i32 = 9;
const FLOOR_RAISEFLOORTURBO: i32 = 10;
pub(crate) const FLOOR_DONUTRAISE: i32 = 11;
const FLOOR_RAISEFLOOR512: i32 = 12;

const CEIL_LOWERTOFLOOR: i32 = 0;
const CEIL_RAISETOHIGHEST: i32 = 1;
const CEIL_LOWERANDCRUSH: i32 = 2;
const CEIL_CRUSHANDRAISE: i32 = 3;
const CEIL_FASTCRUSHANDRAISE: i32 = 4;
const CEIL_SILENTCRUSHANDRAISE: i32 = 5;

// Light kinds.
const LIGHT_FIREFLICKER: i32 = 0;
const LIGHT_FLASH: i32 = 1;
const LIGHT_STROBE: i32 = 2;
const LIGHT_GLOW: i32 = 3;

#[derive(Debug, Clone)]
pub struct VerticalDoor {
    pub sector: SectorId,
    pub kind: i32,
    pub top_height: Fixed,
    pub speed: Fixed,
    pub direction: i32,
    pub top_wait: i32,
    pub top_countdown: i32,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct Plat {
    pub sector: SectorId,
    pub kind: i32,
    pub speed: Fixed,
    pub low: Fixed,
    pub high: Fixed,
    pub wait: i32,
    pub count: i32,
    pub status: i32,
    pub crush: bool,
    pub tag: i32,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct FloorMove {
    pub sector: SectorId,
    pub kind: i32,
    pub crush: bool,
    pub direction: i32,
    pub newspecial: i16,
    pub texture: FlatId,
    pub dest_height: Fixed,
    pub speed: Fixed,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct CeilingMove {
    pub sector: SectorId,
    pub kind: i32,
    pub bottom_height: Fixed,
    pub top_height: Fixed,
    pub speed: Fixed,
    pub crush: bool,
    pub direction: i32,
    pub tag: i32,
    pub old_direction: i32,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct LightThinker {
    pub sector: SectorId,
    pub kind: i32,
    pub count: i32,
    pub max_light: i32,
    pub min_light: i32,
    pub maxtime: i32,
    pub mintime: i32,
    pub darktime: i32,
    pub brighttime: i32,
    pub direction: i32,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub slot: usize,
    pub line: LineId,
    pub where_: u8,
    pub btexture: usize,
    pub timer: i32,
    pub sound_org: Option<SoundOrigin>,
}

const SWITCHES: &[(&str, &str, i32)] = &[
    ("SW1BRCOM", "SW2BRCOM", 1),
    ("SW1BRN1", "SW2BRN1", 1),
    ("SW1BRN2", "SW2BRN2", 1),
    ("SW1BRNGN", "SW2BRNGN", 1),
    ("SW1BROWN", "SW2BROWN", 1),
    ("SW1COMM", "SW2COMM", 1),
    ("SW1COMP", "SW2COMP", 1),
    ("SW1DIRT", "SW2DIRT", 1),
    ("SW1EXIT", "SW2EXIT", 1),
    ("SW1GRAY", "SW2GRAY", 1),
    ("SW1GRAY1", "SW2GRAY1", 1),
    ("SW1METAL", "SW2METAL", 1),
    ("SW1PIPE", "SW2PIPE", 1),
    ("SW1SLAD", "SW2SLAD", 1),
    ("SW1STARG", "SW2STARG", 1),
    ("SW1STON1", "SW2STON1", 1),
    ("SW1STON2", "SW2STON2", 1),
    ("SW1STONE", "SW2STONE", 1),
    ("SW1STRTN", "SW2STRTN", 1),
    ("SW1BLUE", "SW2BLUE", 2),
    ("SW1CMT", "SW2CMT", 2),
    ("SW1GARG", "SW2GARG", 2),
    ("SW1GSTON", "SW2GSTON", 2),
    ("SW1HOT", "SW2HOT", 2),
    ("SW1LION", "SW2LION", 2),
    ("SW1SATYR", "SW2SATYR", 2),
    ("SW1SKIN", "SW2SKIN", 2),
    ("SW1VINE", "SW2VINE", 2),
    ("SW1WOOD", "SW2WOOD", 2),
    ("SW1PANEL", "SW2PANEL", 3),
    ("SW1ROCK", "SW2ROCK", 3),
    ("SW1MET2", "SW2MET2", 3),
    ("SW1WDMET", "SW2WDMET", 3),
    ("SW1BRIK", "SW2BRIK", 3),
    ("SW1MOD1", "SW2MOD1", 3),
    ("SW1ZIM", "SW2ZIM", 3),
    ("SW1STON6", "SW2STON6", 3),
    ("SW1TEK", "SW2TEK", 3),
    ("SW1MARB", "SW2MARB", 3),
    ("SW1SKULL", "SW2SKULL", 3),
];

impl GameState {
    fn push_door(&mut self, door: VerticalDoor) -> DoorId {
        let id = DoorId(self.doors.len());
        self.doors.push(door);
        self.thinkers.push(crate::game::ThinkerEntry {
            kind: crate::game::ThinkerKind::Door(id),
        });
        id
    }
    fn push_plat(&mut self, p: Plat) -> PlatId {
        let id = PlatId(self.plats.len());
        let status = p.status;
        self.plats.push(p);
        self.plat_old_status.push(status);
        self.thinkers.push(crate::game::ThinkerEntry {
            kind: crate::game::ThinkerKind::Plat(id),
        });
        id
    }
    fn push_floor(&mut self, f: FloorMove) -> FloorId {
        let id = FloorId(self.floors.len());
        self.floors.push(f);
        self.thinkers.push(crate::game::ThinkerEntry {
            kind: crate::game::ThinkerKind::Floor(id),
        });
        id
    }
    fn push_ceiling(&mut self, c: CeilingMove) -> CeilingId {
        let id = CeilingId(self.ceilings.len());
        self.ceilings.push(c);
        self.thinkers.push(crate::game::ThinkerEntry {
            kind: crate::game::ThinkerKind::Ceiling(id),
        });
        id
    }
    fn push_light(&mut self, l: LightThinker) -> LightId {
        let id = LightId(self.lights.len());
        self.lights.push(l);
        self.thinkers.push(crate::game::ThinkerEntry {
            kind: crate::game::ThinkerKind::Light(id),
        });
        id
    }
    fn door_for_sector(&self, sector: SectorId) -> Option<usize> {
        self.doors
            .iter()
            .position(|d| d.sector == sector && !d.removed)
    }
    fn plat_for_sector(&self, sector: SectorId) -> Option<usize> {
        self.plats
            .iter()
            .position(|p| p.sector == sector && !p.removed)
    }
    fn floor_for_sector(&self, sector: SectorId) -> Option<usize> {
        self.floors
            .iter()
            .position(|f| f.sector == sector && !f.removed)
    }
    fn ceiling_for_sector(&self, sector: SectorId) -> Option<usize> {
        self.ceilings
            .iter()
            .position(|c| c.sector == sector && !c.removed)
    }
    /// C `sector->specialdata != NULL`: any active door/plat/floor/ceiling
    /// mover on the sector.
    fn sector_has_mover(&self, sector: SectorId) -> bool {
        self.door_for_sector(sector).is_some()
            || self.plat_for_sector(sector).is_some()
            || self.floor_for_sector(sector).is_some()
            || self.ceiling_for_sector(sector).is_some()
    }
    fn plat_old_status(&self, idx: usize) -> i32 {
        self.plat_old_status.get(idx).copied().unwrap_or(UP)
    }
    fn set_plat_old_status(&mut self, idx: usize, status: i32) {
        if self.plat_old_status.len() < self.plats.len() {
            self.plat_old_status.resize(self.plats.len(), UP);
        }
        if idx < self.plat_old_status.len() {
            self.plat_old_status[idx] = status;
        }
    }
    fn texture_height(&self, texture: usize) -> Fixed {
        self.resources
            .textures
            .get(texture)
            .map_or(0, |t| t.height << FRACBITS)
    }

    fn next_sector(&self, line_id: LineId, sector: SectorId) -> Option<SectorId> {
        let level = self.level.as_ref()?;
        let line = &level.lines[line_id.index()];
        if line.flags & ML_TWOSIDED == 0 {
            return None;
        }
        if line.front_sector == Some(sector) {
            line.back_sector
        } else {
            line.front_sector
        }
    }

    fn lowest_floor_surrounding(&self, sector: SectorId) -> Fixed {
        let level = self.level.as_ref().unwrap();
        let mut floor = level.sectors[sector.index()].floor_height;
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                floor = floor.min(level.sectors[other.index()].floor_height);
            }
        }
        floor
    }
    fn highest_floor_surrounding(&self, sector: SectorId) -> Fixed {
        let level = self.level.as_ref().unwrap();
        let mut floor = -500 * FRACUNIT;
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                floor = floor.max(level.sectors[other.index()].floor_height);
            }
        }
        floor
    }
    fn next_highest_floor(&self, sector: SectorId, current: Fixed) -> Fixed {
        let level = self.level.as_ref().unwrap();
        let mut heights: Vec<Fixed> = Vec::new();
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                let h = level.sectors[other.index()].floor_height;
                if h > current {
                    heights.push(h);
                }
                if heights.len() >= 20 {
                    break;
                }
            }
        }
        let mut min = current;
        if let Some(&first) = heights.first() {
            min = first;
            for &h in &heights[1..] {
                if h < min {
                    min = h;
                }
            }
        }
        min
    }
    fn lowest_ceiling_surrounding(&self, sector: SectorId) -> Fixed {
        let level = self.level.as_ref().unwrap();
        let mut h = i32::MAX;
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                h = h.min(level.sectors[other.index()].ceiling_height);
            }
        }
        h
    }
    fn highest_ceiling_surrounding(&self, sector: SectorId) -> Fixed {
        let level = self.level.as_ref().unwrap();
        let mut h = 0;
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                h = h.max(level.sectors[other.index()].ceiling_height);
            }
        }
        h
    }
    fn sectors_with_tag(&self, tag: i16) -> Vec<SectorId> {
        self.level
            .as_ref()
            .unwrap()
            .sectors
            .iter()
            .enumerate()
            .filter(|(_, s)| s.tag == tag)
            .map(|(i, _)| SectorId(i))
            .collect()
    }

    /// `P_SpawnSpecials` (sector specials only).
    pub fn spawn_specials(&mut self) {
        let sectors: Vec<(usize, i16)> = self
            .level
            .as_ref()
            .unwrap()
            .sectors
            .iter()
            .enumerate()
            .filter(|(_, s)| s.special != 0)
            .map(|(i, s)| (i, s.special))
            .collect();
        for (i, special) in sectors {
            let sector = SectorId(i);
            let light = self.level.as_ref().unwrap().sectors[i].light_level as i32;
            match special {
                1 => {
                    let min = self.min_surrounding_light(sector, light);
                    let count = (self.rng.p_random() & 64) + 1;
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_light(LightThinker {
                        sector,
                        kind: LIGHT_FLASH,
                        count,
                        max_light: light,
                        min_light: min,
                        maxtime: 64,
                        mintime: 7,
                        darktime: 0,
                        brighttime: 0,
                        direction: 0,
                        removed: false,
                    });
                }
                2..=4 => {
                    let mut min = self.min_surrounding_light(sector, light);
                    if min == light {
                        min = 0;
                    }
                    let darktime = if special == 3 { 35 } else { 15 };
                    let count = (self.rng.p_random() & 7) + 1;
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    if special == 4 {
                        self.level.as_mut().unwrap().sectors[i].special = 4;
                    }
                    self.push_light(LightThinker {
                        sector,
                        kind: LIGHT_STROBE,
                        count,
                        max_light: light,
                        min_light: min,
                        maxtime: 0,
                        mintime: 0,
                        darktime,
                        brighttime: 5,
                        direction: 0,
                        removed: false,
                    });
                }
                8 => {
                    let min = self.min_surrounding_light(sector, light);
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_light(LightThinker {
                        sector,
                        kind: LIGHT_GLOW,
                        count: 0,
                        max_light: light,
                        min_light: min,
                        maxtime: 0,
                        mintime: 0,
                        darktime: 0,
                        brighttime: 0,
                        direction: -1,
                        removed: false,
                    });
                }
                9 => self.totalsecret += 1,
                10 => {
                    // P_SpawnDoorCloseIn30
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    let top = self
                        .lowest_ceiling_surrounding(sector)
                        .wrapping_sub(4 * FRACUNIT);
                    self.push_door(VerticalDoor {
                        sector,
                        kind: DOOR_NORMAL,
                        top_height: top,
                        speed: VDOORSPEED,
                        direction: 0,
                        top_wait: VDOORWAIT,
                        top_countdown: 30 * 35,
                        removed: false,
                    });
                }
                12 | 13 => {
                    let mut min = self.min_surrounding_light(sector, light);
                    if min == light {
                        min = 0;
                    }
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_light(LightThinker {
                        sector,
                        kind: LIGHT_STROBE,
                        count: 1,
                        max_light: light,
                        min_light: min,
                        maxtime: 0,
                        mintime: 0,
                        darktime: if special == 12 { 35 } else { 15 },
                        brighttime: 5,
                        direction: 0,
                        removed: false,
                    });
                }
                14 => {
                    let top = self
                        .lowest_ceiling_surrounding(sector)
                        .wrapping_sub(4 * FRACUNIT);
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_door(VerticalDoor {
                        sector,
                        kind: DOOR_RAISEIN5MINS,
                        top_height: top,
                        speed: VDOORSPEED,
                        direction: 2,
                        top_wait: VDOORWAIT,
                        top_countdown: 5 * 60 * 35,
                        removed: false,
                    });
                }
                17 => {
                    let min = self.min_surrounding_light(sector, light) + 16;
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_light(LightThinker {
                        sector,
                        kind: LIGHT_FIREFLICKER,
                        count: 4,
                        max_light: light,
                        min_light: min,
                        maxtime: 0,
                        mintime: 0,
                        darktime: 0,
                        brighttime: 0,
                        direction: 0,
                        removed: false,
                    });
                }
                _ => {}
            }
        }

        // Init line specials (scrolling walls, special 48).
        self.line_specials.clear();
        let scroll_lines: Vec<LineId> = self
            .level
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.special == 48)
            .map(|(i, _)| LineId(i))
            .collect();
        self.line_specials = scroll_lines;
    }

    /// Door line special handling (`EV_VerticalDoor`).
    pub fn ev_vertical_door(&mut self, line_id: LineId, thing: MobjId) -> bool {
        let (special, side1, front_sector) = {
            let level = self.level.as_ref().unwrap();
            let line = &level.lines[line_id.index()];
            (line.special, line.side_num[1], line.front_sector)
        };
        let player_idx = self.mobjs[thing.index()].player;

        // Check for locks (keycard OR skull key).
        let lock = match special {
            26 | 32 => Some(0usize),
            27 | 34 => Some(1usize),
            28 | 33 => Some(2usize),
            _ => None,
        };
        if let Some(color) = lock {
            let Some(pi) = player_idx else {
                return false;
            };
            let have = match color {
                0 => self.players[pi].cards[0] || self.players[pi].cards[3],
                1 => self.players[pi].cards[1] || self.players[pi].cards[4],
                _ => self.players[pi].cards[2] || self.players[pi].cards[5],
            };
            if !have {
                let msg = match color {
                    0 => "You need a blue key to open this door",
                    1 => "You need a yellow key to open this door",
                    _ => "You need a red key to open this door",
                };
                self.players[pi].message = Some(msg.to_string());
                self.start_sound(None, SFX_OOF);
                return false;
            }
        }

        let sector = match usize::try_from(side1) {
            Ok(si) if si < self.level.as_ref().unwrap().sides.len() => {
                Some(self.level.as_ref().unwrap().sides[si].sector)
            }
            _ => None,
        }
        .or(front_sector);
        let Some(sector) = sector else {
            return false;
        };

        // If the sector has an active door, use it for the "use" door
        // specials (C `sec->specialdata` branch).
        if matches!(special, 1 | 26 | 27 | 28 | 117) {
            if let Some(idx) = self.door_for_sector(sector) {
                if self.doors[idx].direction == -1 {
                    self.doors[idx].direction = 1;
                } else {
                    if self.mobjs[thing.index()].player.is_none() {
                        return false;
                    }
                    self.doors[idx].direction = -1;
                }
                return true;
            }
            if self.sector_has_mover(sector) {
                return false;
            }
        }

        let sound = match special {
            117 | 118 => SFX_BDOPN,
            _ => SFX_DOROPN,
        };
        self.start_sound(Some(SoundOrigin::Sector(sector)), sound);

        let (kind, speed, clear_special) = match special {
            1 | 26 | 27 | 28 => (DOOR_NORMAL, VDOORSPEED, false),
            31..=34 => (DOOR_OPEN, VDOORSPEED, true),
            117 => (DOOR_BLAZERAISE, VDOORSPEED * 4, false),
            118 => (DOOR_BLAZEOPEN, VDOORSPEED * 4, true),
            _ => (DOOR_NORMAL, VDOORSPEED, false),
        };
        if clear_special {
            self.level.as_mut().unwrap().lines[line_id.index()].special = 0;
        }
        let top = self
            .lowest_ceiling_surrounding(sector)
            .wrapping_sub(4 * FRACUNIT);
        self.push_door(VerticalDoor {
            sector,
            kind,
            top_height: top,
            speed,
            direction: 1,
            top_wait: VDOORWAIT,
            top_countdown: 0,
            removed: false,
        });
        true
    }

    fn ev_do_door_tag(&mut self, line_id: LineId, kind: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        self.ev_do_door_tag_value(tag, kind)
    }

    pub(crate) fn ev_do_door_tag_value(&mut self, tag: i16, kind: i32) -> bool {
        let sectors = self.sectors_with_tag(tag);
        let mut rtn = false;
        for sector in sectors {
            if self.sector_has_mover(sector) {
                continue;
            }
            let sec_ceiling = self.level.as_ref().unwrap().sectors[sector.index()].ceiling_height;
            let top = self
                .lowest_ceiling_surrounding(sector)
                .wrapping_sub(4 * FRACUNIT);
            let (speed, direction, top_height) = match kind {
                DOOR_BLAZECLOSE => (VDOORSPEED * 4, -1, top),
                DOOR_CLOSE => (VDOORSPEED, -1, top),
                DOOR_CLOSE30THENOPEN => (VDOORSPEED, -1, sec_ceiling),
                DOOR_BLAZERAISE | DOOR_BLAZEOPEN => (VDOORSPEED * 4, 1, top),
                _ => (VDOORSPEED, 1, top),
            };
            rtn = true;
            let origin = Some(SoundOrigin::Sector(sector));
            match kind {
                DOOR_BLAZECLOSE => self.start_sound(origin, SFX_BDCLS),
                DOOR_CLOSE | DOOR_CLOSE30THENOPEN => self.start_sound(origin, SFX_DORCLS),
                DOOR_BLAZERAISE | DOOR_BLAZEOPEN if top_height != sec_ceiling => {
                    self.start_sound(origin, SFX_BDOPN);
                }
                DOOR_NORMAL | DOOR_OPEN if top_height != sec_ceiling => {
                    self.start_sound(origin, SFX_DOROPN);
                }
                _ => {}
            }
            self.push_door(VerticalDoor {
                sector,
                kind,
                top_height,
                speed,
                direction,
                top_wait: VDOORWAIT,
                top_countdown: 0,
                removed: false,
            });
        }
        rtn
    }

    pub fn run_door(&mut self, id: DoorId) {
        let (sector, mut direction, top, speed, mut kind, top_wait, mut countdown) = {
            let d = &self.doors[id.index()];
            (
                d.sector,
                d.direction,
                d.top_height,
                d.speed,
                d.kind,
                d.top_wait,
                d.top_countdown,
            )
        };
        let mut removed = false;
        match direction {
            0 => {
                countdown -= 1;
                if countdown == 0 {
                    match kind {
                        DOOR_BLAZERAISE => {
                            direction = -1;
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_BDCLS);
                        }
                        DOOR_NORMAL => {
                            direction = -1;
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_DORCLS);
                        }
                        DOOR_CLOSE30THENOPEN => {
                            direction = 1;
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_DOROPN);
                        }
                        _ => {}
                    }
                }
            }
            2 => {
                countdown -= 1;
                if countdown == 0 && kind == DOOR_RAISEIN5MINS {
                    direction = 1;
                    kind = DOOR_NORMAL;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_DOROPN);
                }
            }
            -1 => {
                let floor = self.level.as_ref().unwrap().sectors[sector.index()].floor_height;
                let res = self.plane_move(sector, speed, floor, false, false, -1);
                if res == 2 {
                    match kind {
                        DOOR_BLAZERAISE | DOOR_BLAZECLOSE => {
                            removed = true;
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_BDCLS);
                        }
                        DOOR_NORMAL | DOOR_CLOSE => {
                            removed = true;
                        }
                        DOOR_CLOSE30THENOPEN => {
                            direction = 0;
                            countdown = 35 * 30;
                        }
                        _ => {}
                    }
                } else if res == 1 {
                    match kind {
                        DOOR_BLAZECLOSE | DOOR_CLOSE => {}
                        _ => {
                            direction = 1;
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_DOROPN);
                        }
                    }
                }
            }
            1 => {
                let res = self.plane_move(sector, speed, top, false, false, 1);
                if res == 2 {
                    match kind {
                        DOOR_BLAZERAISE | DOOR_NORMAL => {
                            direction = 0;
                            countdown = top_wait;
                        }
                        DOOR_CLOSE30THENOPEN | DOOR_BLAZEOPEN | DOOR_OPEN => {
                            removed = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let d = &mut self.doors[id.index()];
        d.direction = direction;
        d.kind = kind;
        d.top_countdown = countdown;
        if removed {
            d.removed = true;
        }
    }

    fn plane_move(
        &mut self,
        sector: SectorId,
        speed: Fixed,
        dest: Fixed,
        crush: bool,
        floor: bool,
        direction: i32,
    ) -> i32 {
        // result: 0=ok, 1=crushed, 2=pastdest
        let lastpos = {
            let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
            if floor {
                sec.floor_height
            } else {
                sec.ceiling_height
            }
        };
        if floor {
            if direction == -1 {
                if lastpos.wrapping_sub(speed) < dest {
                    self.level.as_mut().unwrap().sectors[sector.index()].floor_height = dest;
                    if self.change_sector(sector, crush) {
                        self.level.as_mut().unwrap().sectors[sector.index()].floor_height = lastpos;
                        self.change_sector(sector, crush);
                    }
                    return 2;
                }
                self.level.as_mut().unwrap().sectors[sector.index()].floor_height =
                    lastpos.wrapping_sub(speed);
                if self.change_sector(sector, crush) {
                    self.level.as_mut().unwrap().sectors[sector.index()].floor_height = lastpos;
                    self.change_sector(sector, crush);
                    return 1;
                }
            } else {
                if lastpos.wrapping_add(speed) > dest {
                    self.level.as_mut().unwrap().sectors[sector.index()].floor_height = dest;
                    if self.change_sector(sector, crush) {
                        self.level.as_mut().unwrap().sectors[sector.index()].floor_height = lastpos;
                        self.change_sector(sector, crush);
                    }
                    return 2;
                }
                self.level.as_mut().unwrap().sectors[sector.index()].floor_height =
                    lastpos.wrapping_add(speed);
                if self.change_sector(sector, crush) {
                    if crush {
                        return 1;
                    }
                    self.level.as_mut().unwrap().sectors[sector.index()].floor_height = lastpos;
                    self.change_sector(sector, crush);
                    return 1;
                }
            }
        } else if direction == -1 {
            if lastpos.wrapping_sub(speed) < dest {
                self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height = dest;
                if self.change_sector(sector, crush) {
                    self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height = lastpos;
                    self.change_sector(sector, crush);
                }
                return 2;
            }
            self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height =
                lastpos.wrapping_sub(speed);
            if self.change_sector(sector, crush) {
                if crush {
                    return 1;
                }
                self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height = lastpos;
                self.change_sector(sector, crush);
                return 1;
            }
        } else {
            if lastpos.wrapping_add(speed) > dest {
                self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height = dest;
                if self.change_sector(sector, crush) {
                    self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height = lastpos;
                    self.change_sector(sector, crush);
                }
                return 2;
            }
            self.level.as_mut().unwrap().sectors[sector.index()].ceiling_height =
                lastpos.wrapping_add(speed);
            self.change_sector(sector, crush);
        }
        0
    }

    fn change_sector(&mut self, sector: SectorId, crush: bool) -> bool {
        let (left, right, bottom, top) = {
            let s = &self.level.as_ref().unwrap().sectors[sector.index()];
            (
                s.block_box[2],
                s.block_box[3],
                s.block_box[1],
                s.block_box[0],
            )
        };
        let (width, height) = {
            let bm = &self.level.as_ref().unwrap().blockmap;
            (bm.width as i32, bm.height as i32)
        };
        let mut ids = Vec::new();
        for x in left..=right {
            for y in bottom..=top {
                if x < 0 || y < 0 || x >= width || y >= height {
                    continue;
                }
                let block = y as usize * width as usize + x as usize;
                for id in &self.level.as_ref().unwrap().blockmap.block_links[block] {
                    ids.push(*id);
                }
            }
        }
        let mut nofit = false;
        for id in ids {
            if self.mobjs[id.index()].removed {
                continue;
            }
            let (x, y, h, on_floor) = {
                let m = &self.mobjs[id.index()];
                (m.x, m.y, m.height, m.z == m.floorz)
            };
            self.check_position(id, x, y);
            let floor = self.tm_floor_z;
            let ceil = self.tm_ceiling_z;
            {
                let m = &mut self.mobjs[id.index()];
                m.floorz = floor;
                m.ceilingz = ceil;
                if on_floor {
                    m.z = floor;
                } else if m.z.wrapping_add(h) > ceil {
                    m.z = ceil.wrapping_sub(h);
                }
            }
            if ceil.wrapping_sub(floor) >= h {
                continue;
            }
            let (health, flags) = {
                let m = &self.mobjs[id.index()];
                (m.health, m.flags)
            };
            if health <= 0 {
                let _ = self.set_mobj_state(id, S_GIBS);
                let m = &mut self.mobjs[id.index()];
                m.flags &= !MF_SOLID;
                m.height = 0;
                m.radius = 0;
                continue;
            }
            if flags & MF_DROPPED != 0 {
                self.remove_mobj(id);
                continue;
            }
            if flags & MF_SHOOTABLE == 0 {
                continue;
            }
            nofit = true;
            if crush && self.leveltime & 3 == 0 {
                self.damage_mobj(id, None, None, 10);
                let blood_z = self.mobjs[id.index()].z.wrapping_add(h / 2);
                if let Ok(mo) = self.spawn_mobj(x, y, blood_z, MT_BLOOD) {
                    let r1 = self.rng.p_random();
                    let r2 = self.rng.p_random();
                    let r3 = self.rng.p_random();
                    let r4 = self.rng.p_random();
                    self.mobjs[mo.index()].momx = Fixed::from((r1 - r2) << 12);
                    self.mobjs[mo.index()].momy = Fixed::from((r3 - r4) << 12);
                }
            }
        }
        nofit
    }

    pub fn run_floor(&mut self, id: FloorId) {
        let (sector, speed, dest, direction, kind, newspecial, texture) = {
            let f = &self.floors[id.index()];
            (
                f.sector,
                f.speed,
                f.dest_height,
                f.direction,
                f.kind,
                f.newspecial,
                f.texture,
            )
        };
        let crush = self.floors[id.index()].crush;
        let result = self.plane_move(sector, speed, dest, crush, true, direction);
        if self.leveltime & 7 == 0 {
            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
        }
        if result == 2 {
            if (direction == 1 && kind == FLOOR_DONUTRAISE)
                || (direction == -1 && kind == FLOOR_LOWERANDCHANGE)
            {
                let s = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                s.special = newspecial;
                s.floor_pic = texture;
            }
            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
            self.floors[id.index()].removed = true;
        }
    }

    pub fn run_ceiling(&mut self, id: CeilingId) {
        let (sector, kind, direction) = {
            let c = &self.ceilings[id.index()];
            (c.sector, c.kind, c.direction)
        };
        match direction {
            0 => {}
            1 => {
                let (speed, dest) = {
                    let c = &self.ceilings[id.index()];
                    (c.speed, c.top_height)
                };
                let res = self.plane_move(sector, speed, dest, false, false, 1);
                if self.leveltime & 7 == 0 && kind != CEIL_SILENTCRUSHANDRAISE {
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
                }
                if res == 2 {
                    match kind {
                        CEIL_RAISETOHIGHEST => {
                            self.ceilings[id.index()].removed = true;
                        }
                        CEIL_SILENTCRUSHANDRAISE => {
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
                            self.ceilings[id.index()].direction = -1;
                        }
                        CEIL_FASTCRUSHANDRAISE | CEIL_CRUSHANDRAISE => {
                            self.ceilings[id.index()].direction = -1;
                        }
                        _ => {}
                    }
                }
            }
            -1 => {
                let (speed, dest, crush) = {
                    let c = &self.ceilings[id.index()];
                    (c.speed, c.bottom_height, c.crush)
                };
                let res = self.plane_move(sector, speed, dest, crush, false, -1);
                if self.leveltime & 7 == 0 && kind != CEIL_SILENTCRUSHANDRAISE {
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
                }
                if res == 2 {
                    match kind {
                        CEIL_SILENTCRUSHANDRAISE => {
                            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
                            self.ceilings[id.index()].speed = FRACUNIT;
                            self.ceilings[id.index()].direction = 1;
                        }
                        CEIL_CRUSHANDRAISE => {
                            self.ceilings[id.index()].speed = FRACUNIT;
                            self.ceilings[id.index()].direction = 1;
                        }
                        CEIL_FASTCRUSHANDRAISE => {
                            self.ceilings[id.index()].direction = 1;
                        }
                        CEIL_LOWERANDCRUSH | CEIL_LOWERTOFLOOR => {
                            self.ceilings[id.index()].removed = true;
                        }
                        _ => {}
                    }
                } else if res == 1 {
                    match kind {
                        CEIL_SILENTCRUSHANDRAISE | CEIL_CRUSHANDRAISE | CEIL_LOWERANDCRUSH => {
                            self.ceilings[id.index()].speed = FRACUNIT / 8;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub fn run_plat(&mut self, id: PlatId) {
        let (sector, speed, low, high, wait, mut count, mut status, kind) = {
            let p = &self.plats[id.index()];
            (
                p.sector, p.speed, p.low, p.high, p.wait, p.count, p.status, p.kind,
            )
        };
        let crush = self.plats[id.index()].crush;
        let mut removed = false;
        match status {
            UP => {
                let res = self.plane_move(sector, speed, high, crush, true, 1);
                if matches!(kind, PLAT_RAISEANDCHANGE | PLAT_RAISETONEARESTANDCHANGE)
                    && self.leveltime & 7 == 0
                {
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
                }
                if res == 1 && !crush {
                    count = wait;
                    status = DOWN;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTART);
                } else if res == 2 {
                    count = wait;
                    status = WAITING;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
                    if matches!(
                        kind,
                        PLAT_BLAZEDWUS
                            | PLAT_DOWNWAITUPSTAY
                            | PLAT_RAISEANDCHANGE
                            | PLAT_RAISETONEARESTANDCHANGE
                    ) {
                        removed = true;
                    }
                }
            }
            DOWN => {
                let res = self.plane_move(sector, speed, low, false, true, -1);
                if res == 2 {
                    count = wait;
                    status = WAITING;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
                }
            }
            WAITING => {
                count -= 1;
                if count == 0 {
                    let fh = self.level.as_ref().unwrap().sectors[sector.index()].floor_height;
                    status = if fh == low { UP } else { DOWN };
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTART);
                }
            }
            IN_STASIS => {}
            _ => {}
        }
        let p = &mut self.plats[id.index()];
        p.status = status;
        p.count = count;
        if removed {
            p.removed = true;
        }
    }

    pub fn run_light(&mut self, id: LightId) {
        let (sector, kind) = {
            let l = &self.lights[id.index()];
            (l.sector, l.kind)
        };
        let cur = self.level.as_ref().unwrap().sectors[sector.index()].light_level as i32;
        match kind {
            LIGHT_FIREFLICKER => {
                let l = &mut self.lights[id.index()];
                l.count -= 1;
                if l.count != 0 {
                    return;
                }
                let amount = (self.rng.p_random() & 3) << 4;
                let cur = self.level.as_ref().unwrap().sectors[sector.index()].light_level as i32;
                let new_light = if cur - amount < l.min_light {
                    l.min_light
                } else {
                    l.max_light - amount
                };
                self.level.as_mut().unwrap().sectors[sector.index()].light_level = new_light as i16;
                self.lights[id.index()].count = 4;
            }
            LIGHT_FLASH => {
                let l = &mut self.lights[id.index()];
                l.count -= 1;
                if l.count != 0 {
                    return;
                }
                let (max, min, maxtime, mintime) = (l.max_light, l.min_light, l.maxtime, l.mintime);
                if cur == max {
                    self.level.as_mut().unwrap().sectors[sector.index()].light_level = min as i16;
                    l.count = (self.rng.p_random() & mintime) + 1;
                } else {
                    self.level.as_mut().unwrap().sectors[sector.index()].light_level = max as i16;
                    l.count = (self.rng.p_random() & maxtime) + 1;
                }
            }
            LIGHT_STROBE => {
                let l = &mut self.lights[id.index()];
                l.count -= 1;
                if l.count != 0 {
                    return;
                }
                if cur == l.min_light {
                    self.level.as_mut().unwrap().sectors[sector.index()].light_level =
                        l.max_light as i16;
                    l.count = l.brighttime;
                } else {
                    self.level.as_mut().unwrap().sectors[sector.index()].light_level =
                        l.min_light as i16;
                    l.count = l.darktime;
                }
            }
            _ => {
                let l = &mut self.lights[id.index()];
                let new_light = if l.direction == -1 {
                    let v = cur - 8;
                    if v <= l.min_light {
                        l.direction = 1;
                        v + 8
                    } else {
                        v
                    }
                } else {
                    let v = cur + 8;
                    if v >= l.max_light {
                        l.direction = -1;
                        v - 8
                    } else {
                        v
                    }
                };
                self.level.as_mut().unwrap().sectors[sector.index()].light_level = new_light as i16;
            }
        }
    }

    fn ev_do_floor_tag(&mut self, line_id: LineId, kind: i32) -> bool {
        let (tag, front_sector) = {
            let level = self.level.as_ref().unwrap();
            let line = &level.lines[line_id.index()];
            let front = line.front_sector.or_else(|| {
                usize::try_from(line.side_num[0])
                    .ok()
                    .filter(|&i| i < level.sides.len())
                    .map(|i| level.sides[i].sector)
            });
            (line.tag, front)
        };
        self.ev_do_floor_tag_value(tag, kind, front_sector)
    }

    pub(crate) fn ev_do_floor_tag_value(
        &mut self,
        tag: i16,
        kind: i32,
        front_sector: Option<SectorId>,
    ) -> bool {
        let sectors = self.sectors_with_tag(tag);
        let mut rtn = false;
        for sector in sectors {
            if self.sector_has_mover(sector) {
                continue;
            }
            let (sec_floor, sec_ceil, sec_floor_pic) = {
                let s = &self.level.as_ref().unwrap().sectors[sector.index()];
                (s.floor_height, s.ceiling_height, s.floor_pic)
            };
            let mut newspecial: i16 = 0;
            let mut texture = sec_floor_pic;
            let (dest, direction, speed, crush) = match kind {
                FLOOR_LOWERFLOOR => (self.highest_floor_surrounding(sector), -1, FRACUNIT, false),
                FLOOR_LOWERFLOORTOLOWEST => {
                    (self.lowest_floor_surrounding(sector), -1, FRACUNIT, false)
                }
                FLOOR_TURBOLOWER => {
                    let mut dest = self.highest_floor_surrounding(sector);
                    if dest != sec_floor {
                        dest = dest.wrapping_add(8 * FRACUNIT);
                    }
                    (dest, -1, FRACUNIT * 4, false)
                }
                FLOOR_RAISEFLOOR | FLOOR_RAISEFLOORCRUSH => {
                    let mut dest = self.lowest_ceiling_surrounding(sector);
                    if dest > sec_ceil {
                        dest = sec_ceil;
                    }
                    if kind == FLOOR_RAISEFLOORCRUSH {
                        dest = dest.wrapping_sub(8 * FRACUNIT);
                    }
                    (dest, 1, FRACUNIT, kind == FLOOR_RAISEFLOORCRUSH)
                }
                FLOOR_RAISEFLOORTURBO => (
                    self.next_highest_floor(sector, sec_floor),
                    1,
                    FRACUNIT * 4,
                    false,
                ),
                FLOOR_RAISEFLOORTONEAREST => (
                    self.next_highest_floor(sector, sec_floor),
                    1,
                    FRACUNIT,
                    false,
                ),
                FLOOR_RAISEFLOOR24 => (sec_floor.wrapping_add(24 * FRACUNIT), 1, FRACUNIT, false),
                FLOOR_RAISEFLOOR512 => (sec_floor.wrapping_add(512 * FRACUNIT), 1, FRACUNIT, false),
                FLOOR_RAISEFLOOR24ANDCHANGE => {
                    if let Some(fs) = front_sector {
                        let s = &self.level.as_ref().unwrap().sectors[fs.index()];
                        texture = s.floor_pic;
                        newspecial = s.special;
                        let target = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                        target.floor_pic = texture;
                        target.special = newspecial;
                    }
                    (sec_floor.wrapping_add(24 * FRACUNIT), 1, FRACUNIT, false)
                }
                FLOOR_RAISETOTEXTURE => {
                    let mut minsize: Fixed = i32::MAX;
                    let level = self.level.as_ref().unwrap();
                    let lines = level.sectors[sector.index()].lines.clone();
                    for line_id in lines {
                        let line = &level.lines[line_id.index()];
                        if line.flags & ML_TWOSIDED == 0 {
                            continue;
                        }
                        for &raw_side in &line.side_num {
                            if let Ok(si) = usize::try_from(raw_side)
                                && si < level.sides.len()
                            {
                                let tex = level.sides[si].bottom_texture;
                                let h = self.texture_height(tex);
                                if h < minsize {
                                    minsize = h;
                                }
                            }
                        }
                    }
                    (sec_floor.wrapping_add(minsize), 1, FRACUNIT, false)
                }
                FLOOR_LOWERANDCHANGE => {
                    let dest = self.lowest_floor_surrounding(sector);
                    texture = sec_floor_pic;
                    let level = self.level.as_ref().unwrap();
                    let lines = level.sectors[sector.index()].lines.clone();
                    for line_id in lines {
                        let line = &level.lines[line_id.index()];
                        if line.flags & ML_TWOSIDED == 0 {
                            continue;
                        }
                        let s0 = usize::try_from(line.side_num[0])
                            .ok()
                            .and_then(|i| level.sides.get(i))
                            .map(|s| s.sector);
                        let s1 = usize::try_from(line.side_num[1])
                            .ok()
                            .and_then(|i| level.sides.get(i))
                            .map(|s| s.sector);
                        let other = if s0 == Some(sector) { s1 } else { s0 };
                        if let Some(other) = other {
                            let other_sec = &level.sectors[other.index()];
                            if other_sec.floor_height == dest {
                                texture = other_sec.floor_pic;
                                newspecial = other_sec.special;
                                break;
                            }
                        }
                    }
                    (dest, -1, FRACUNIT, false)
                }
                _ => (sec_floor, 1, FRACUNIT, false),
            };
            rtn = true;
            self.push_floor(FloorMove {
                sector,
                kind,
                crush,
                direction,
                newspecial,
                texture,
                dest_height: dest,
                speed,
                removed: false,
            });
        }
        rtn
    }

    fn ev_build_stairs(&mut self, line_id: LineId, turbo: bool) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let (stairsize, speed) = if turbo {
            (16 * FRACUNIT, FRACUNIT * 4)
        } else {
            (8 * FRACUNIT, FRACUNIT / 4)
        };
        let mut rtn = false;
        for start in sectors {
            if self.sector_has_mover(start) {
                continue;
            }
            let start_floor = self.level.as_ref().unwrap().sectors[start.index()].floor_height;
            let texture = self.level.as_ref().unwrap().sectors[start.index()].floor_pic;
            let mut height = start_floor.wrapping_add(stairsize);
            rtn = true;
            let mut current = start;
            self.push_floor(FloorMove {
                sector: current,
                kind: FLOOR_RAISEFLOOR,
                crush: false,
                direction: 1,
                newspecial: 0,
                texture,
                dest_height: height,
                speed,
                removed: false,
            });
            loop {
                let mut next_sector = None;
                let lines = self.level.as_ref().unwrap().sectors[current.index()]
                    .lines
                    .clone();
                for line_id in lines {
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
                        continue;
                    }
                    if front != Some(current) {
                        continue;
                    }
                    let Some(back) = back else { continue };
                    if self.level.as_ref().unwrap().sectors[back.index()].floor_pic != texture {
                        continue;
                    }
                    height = height.wrapping_add(stairsize);
                    if self.sector_has_mover(back) {
                        continue;
                    }
                    next_sector = Some(back);
                    break;
                }
                let Some(next) = next_sector else { break };
                self.push_floor(FloorMove {
                    sector: next,
                    kind: FLOOR_RAISEFLOOR,
                    crush: false,
                    direction: 1,
                    newspecial: 0,
                    texture,
                    dest_height: height,
                    speed,
                    removed: false,
                });
                current = next;
            }
        }
        rtn
    }

    fn ev_do_donut(&mut self, line_id: LineId) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut rtn = false;
        for s1 in sectors {
            if self.sector_has_mover(s1) {
                continue;
            }
            rtn = true;
            let Some(first_line) = self.level.as_ref().unwrap().sectors[s1.index()]
                .lines
                .first()
                .copied()
            else {
                continue;
            };
            let Some(s2) = self.next_sector(first_line, s1) else {
                continue;
            };
            let s2_lines = self.level.as_ref().unwrap().sectors[s2.index()]
                .lines
                .clone();
            for s2_line in s2_lines {
                let (twosided, back) = {
                    let l = &self.level.as_ref().unwrap().lines[s2_line.index()];
                    (l.flags & ML_TWOSIDED != 0, l.back_sector)
                };
                if !twosided || back == Some(s1) {
                    continue;
                }
                let Some(s3) = back else { continue };
                let (s3_floor, s3_pic) = {
                    let sec = &self.level.as_ref().unwrap().sectors[s3.index()];
                    (sec.floor_height, sec.floor_pic)
                };
                self.push_floor(FloorMove {
                    sector: s2,
                    kind: FLOOR_DONUTRAISE,
                    crush: false,
                    direction: 1,
                    newspecial: 0,
                    texture: s3_pic,
                    dest_height: s3_floor,
                    speed: FRACUNIT / 2,
                    removed: false,
                });
                self.push_floor(FloorMove {
                    sector: s1,
                    kind: FLOOR_LOWERFLOOR,
                    crush: false,
                    direction: -1,
                    newspecial: 0,
                    texture: s3_pic,
                    dest_height: s3_floor,
                    speed: FRACUNIT / 2,
                    removed: false,
                });
                break;
            }
        }
        rtn
    }

    fn ev_do_ceiling_tag(&mut self, line_id: LineId, kind: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        self.ev_do_ceiling_tag_value(tag, kind)
    }

    fn ev_do_ceiling_tag_value(&mut self, tag: i16, kind: i32) -> bool {
        if matches!(
            kind,
            CEIL_FASTCRUSHANDRAISE | CEIL_SILENTCRUSHANDRAISE | CEIL_CRUSHANDRAISE
        ) {
            for c in &mut self.ceilings {
                if !c.removed && c.tag == i32::from(tag) && c.direction == 0 {
                    c.direction = c.old_direction;
                }
            }
        }
        let sectors = self.sectors_with_tag(tag);
        let mut rtn = false;
        for sector in sectors {
            if self.sector_has_mover(sector) {
                continue;
            }
            let (sec_floor, sec_ceil, sec_tag) = {
                let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
                (sec.floor_height, sec.ceiling_height, sec.tag)
            };
            let (bottom, top, direction, speed, crush) = match kind {
                CEIL_FASTCRUSHANDRAISE => (
                    sec_floor.wrapping_add(8 * FRACUNIT),
                    sec_ceil,
                    -1,
                    FRACUNIT * 2,
                    true,
                ),
                CEIL_SILENTCRUSHANDRAISE | CEIL_CRUSHANDRAISE => (
                    sec_floor.wrapping_add(8 * FRACUNIT),
                    sec_ceil,
                    -1,
                    FRACUNIT,
                    true,
                ),
                CEIL_LOWERANDCRUSH => (
                    sec_floor.wrapping_add(8 * FRACUNIT),
                    sec_ceil,
                    -1,
                    FRACUNIT,
                    false,
                ),
                CEIL_LOWERTOFLOOR => (sec_floor, sec_ceil, -1, FRACUNIT, false),
                CEIL_RAISETOHIGHEST => (
                    sec_floor,
                    self.highest_ceiling_surrounding(sector),
                    1,
                    FRACUNIT,
                    false,
                ),
                _ => (sec_floor, sec_ceil, -1, FRACUNIT, false),
            };
            rtn = true;
            let old_direction = direction;
            self.push_ceiling(CeilingMove {
                sector,
                kind,
                bottom_height: bottom,
                top_height: top,
                speed,
                crush,
                direction,
                tag: i32::from(sec_tag),
                old_direction,
                removed: false,
            });
        }
        rtn
    }

    fn ev_do_plat_tag(&mut self, line_id: LineId, kind: i32, amount: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let front_floor_pic = {
            let level = self.level.as_ref().unwrap();
            let line = &level.lines[line_id.index()];
            usize::try_from(line.side_num[0])
                .ok()
                .and_then(|i| level.sides.get(i))
                .map(|s| level.sectors[s.sector.index()].floor_pic)
                .unwrap_or_else(|| {
                    line.front_sector
                        .map(|s| level.sectors[s.index()].floor_pic)
                        .unwrap_or(0)
                })
        };
        if kind == PLAT_PERPETUALRAISE {
            let len = self.plats.len();
            for i in 0..len {
                if !self.plats[i].removed
                    && self.plats[i].tag == i32::from(tag)
                    && self.plats[i].status == IN_STASIS
                {
                    let old = self.plat_old_status(i);
                    self.plats[i].status = old;
                }
            }
        }
        let sectors = self.sectors_with_tag(tag);
        let mut rtn = false;
        for sector in sectors {
            if self.sector_has_mover(sector) {
                continue;
            }
            let floor_h = self.level.as_ref().unwrap().sectors[sector.index()].floor_height;
            let mut low = 0;
            let mut high = 0;
            let speed;
            let mut wait = 0;
            let status;
            match kind {
                PLAT_RAISETONEARESTANDCHANGE => {
                    speed = FRACUNIT / 2;
                    high = self.next_highest_floor(sector, floor_h);
                    wait = 0;
                    status = UP;
                    let sec = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                    sec.floor_pic = front_floor_pic;
                    sec.special = 0;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
                }
                PLAT_RAISEANDCHANGE => {
                    speed = FRACUNIT / 2;
                    high = floor_h.wrapping_add(amount.wrapping_mul(FRACUNIT));
                    wait = 0;
                    status = UP;
                    self.level.as_mut().unwrap().sectors[sector.index()].floor_pic =
                        front_floor_pic;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
                }
                PLAT_DOWNWAITUPSTAY => {
                    speed = FRACUNIT * 4;
                    low = self.lowest_floor_surrounding(sector);
                    if low > floor_h {
                        low = floor_h;
                    }
                    high = floor_h;
                    wait = 35 * PLATWAIT;
                    status = DOWN;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTART);
                }
                PLAT_BLAZEDWUS => {
                    speed = FRACUNIT * 8;
                    low = self.lowest_floor_surrounding(sector);
                    if low > floor_h {
                        low = floor_h;
                    }
                    high = floor_h;
                    wait = 35 * PLATWAIT;
                    status = DOWN;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTART);
                }
                PLAT_PERPETUALRAISE => {
                    speed = FRACUNIT;
                    low = self.lowest_floor_surrounding(sector);
                    if low > floor_h {
                        low = floor_h;
                    }
                    high = self.highest_floor_surrounding(sector);
                    if high < floor_h {
                        high = floor_h;
                    }
                    wait = 35 * PLATWAIT;
                    status = self.rng.p_random() & 1;
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTART);
                }
                _ => {
                    speed = FRACUNIT;
                    status = DOWN;
                }
            }
            rtn = true;
            self.push_plat(Plat {
                sector,
                kind,
                speed,
                low,
                high,
                wait,
                count: 0,
                status,
                crush: false,
                tag: i32::from(tag),
                removed: false,
            });
        }
        rtn
    }

    fn ev_stop_plat(&mut self, line_id: LineId) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let len = self.plats.len();
        if self.plat_old_status.len() < len {
            self.plat_old_status.resize(len, UP);
        }
        for i in 0..len {
            if !self.plats[i].removed
                && self.plats[i].status != IN_STASIS
                && self.plats[i].tag == i32::from(tag)
            {
                let status = self.plats[i].status;
                self.set_plat_old_status(i, status);
                self.plats[i].status = IN_STASIS;
            }
        }
    }

    fn ev_ceiling_crush_stop(&mut self, line_id: LineId) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let mut rtn = false;
        for c in &mut self.ceilings {
            if !c.removed && c.tag == i32::from(tag) && c.direction != 0 {
                c.old_direction = c.direction;
                c.direction = 0;
                rtn = true;
            }
        }
        rtn
    }

    fn ev_start_light_strobing(&mut self, line_id: LineId) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        for sector in sectors {
            if self.sector_has_mover(sector) {
                continue;
            }
            let light = self.level.as_ref().unwrap().sectors[sector.index()].light_level as i32;
            let mut min = self.min_surrounding_light(sector, light);
            if min == light {
                min = 0;
            }
            self.level.as_mut().unwrap().sectors[sector.index()].special = 0;
            let count = (self.rng.p_random() & 7) + 1;
            self.push_light(LightThinker {
                sector,
                kind: LIGHT_STROBE,
                count,
                max_light: light,
                min_light: min,
                maxtime: 0,
                mintime: 0,
                darktime: 35,
                brighttime: 5,
                direction: 0,
                removed: false,
            });
        }
    }

    fn ev_light_turn_on(&mut self, line_id: LineId, bright: i32) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let mut bright = bright;
        let num_sectors = self.level.as_ref().unwrap().sectors.len();
        for i in 0..num_sectors {
            if self.level.as_ref().unwrap().sectors[i].tag != tag {
                continue;
            }
            let sector = SectorId(i);
            if bright == 0 {
                let lines = self.level.as_ref().unwrap().sectors[i].lines.clone();
                for line_id in lines {
                    if let Some(other) = self.next_sector(line_id, sector) {
                        let level =
                            self.level.as_ref().unwrap().sectors[other.index()].light_level as i32;
                        if level > bright {
                            bright = level;
                        }
                    }
                }
            }
            self.level.as_mut().unwrap().sectors[i].light_level = bright as i16;
        }
    }

    fn ev_turn_tag_lights_off(&mut self, line_id: LineId) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let num_sectors = self.level.as_ref().unwrap().sectors.len();
        for i in 0..num_sectors {
            if self.level.as_ref().unwrap().sectors[i].tag != tag {
                continue;
            }
            let sector = SectorId(i);
            let cur = self.level.as_ref().unwrap().sectors[i].light_level as i32;
            let min = self.min_surrounding_light(sector, cur);
            self.level.as_mut().unwrap().sectors[i].light_level = min as i16;
        }
    }

    fn min_surrounding_light(&self, sector: SectorId, max: i32) -> i32 {
        let mut min = max;
        let level = self.level.as_ref().unwrap();
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                min = min.min(level.sectors[other.index()].light_level as i32);
            }
        }
        min
    }

    fn start_button(&mut self, line_id: LineId, where_: u8, btexture: usize) {
        if self
            .buttons
            .iter()
            .any(|b| b.line == line_id && b.timer > 0)
        {
            return;
        }
        let Some(slot) = (0..MAXBUTTONS).find(|slot| {
            !self
                .buttons
                .iter()
                .any(|button| button.slot == *slot && button.timer > 0)
        }) else {
            // C calls I_Error("P_StartButton: no button slots left!");
            // the panic-free engine keeps the switch texture changed.
            return;
        };
        let front_sector = self
            .level
            .as_ref()
            .and_then(|level| level.lines.get(line_id.index()))
            .and_then(|line| line.front_sector);
        self.buttons.push(Button {
            slot,
            line: line_id,
            where_,
            btexture,
            timer: 35,
            sound_org: front_sector.map(SoundOrigin::Sector),
        });
    }

    pub fn change_switch_texture(&mut self, line_id: LineId, use_again: bool) {
        if !use_again {
            self.level.as_mut().unwrap().lines[line_id.index()].special = 0;
        }
        let (side_idx, line_special) = {
            let level = self.level.as_ref().unwrap();
            let line = &level.lines[line_id.index()];
            let side_idx = match usize::try_from(line.side_num[0]) {
                Ok(i) if i < level.sides.len() => i,
                _ => return,
            };
            (side_idx, line.special)
        };
        let sound = if line_special == 11 {
            SFX_SWTCHX
        } else {
            SFX_SWTCHN
        };
        // C passes `buttonlist->soundorg` (slot 0), which is NULL until the
        // first button press has been started and otherwise stays the first
        // button's sector origin.
        let switch_origin = self
            .buttons
            .iter()
            .find(|b| b.slot == 0 && b.timer > 0)
            .and_then(|b| b.sound_org);
        let (top, mid, bot) = {
            let s = &self.level.as_ref().unwrap().sides[side_idx];
            (s.top_texture, s.mid_texture, s.bottom_texture)
        };
        let episode = match self.game_mode {
            GameMode::Registered => 2,
            GameMode::Commercial => 3,
            _ => 1,
        };
        let mut entries: Vec<(usize, usize)> = Vec::new();
        for (name1, name2, ep) in SWITCHES {
            if *ep > episode {
                continue;
            }
            let Some(id1) = self.resources.check_texture_num_for_name(name1) else {
                continue;
            };
            let Some(id2) = self.resources.check_texture_num_for_name(name2) else {
                continue;
            };
            entries.push((id1, id2));
            entries.push((id2, id1));
        }
        for (src, dst) in entries {
            let where_ = if top == src {
                Some(0u8)
            } else if mid == src {
                Some(1u8)
            } else if bot == src {
                Some(2u8)
            } else {
                None
            };
            let Some(where_) = where_ else {
                continue;
            };
            // Exact C order: sound with slot-0 origin first, then texture
            // update, then P_StartButton allocation.
            self.start_sound(switch_origin, sound);
            let side = &mut self.level.as_mut().unwrap().sides[side_idx];
            match where_ {
                0 => side.top_texture = dst,
                1 => side.mid_texture = dst,
                _ => side.bottom_texture = dst,
            }
            if use_again {
                self.start_button(line_id, where_, src);
            }
            return;
        }
    }

    pub(crate) fn ev_do_locked_door(&mut self, line_id: LineId, kind: i32, thing: MobjId) -> bool {
        let special = self.level.as_ref().unwrap().lines[line_id.index()].special;
        let Some(pi) = self.mobjs[thing.index()].player else {
            return false;
        };
        let (msg, have) = match special {
            99 | 133 => (
                "You need a blue key to activate this object",
                self.players[pi].cards[0] || self.players[pi].cards[3],
            ),
            134 | 135 => (
                "You need a red key to activate this object",
                self.players[pi].cards[2] || self.players[pi].cards[5],
            ),
            136 | 137 => (
                "You need a yellow key to activate this object",
                self.players[pi].cards[1] || self.players[pi].cards[4],
            ),
            _ => ("", true),
        };
        if !have {
            self.players[pi].message = Some(msg.to_string());
            self.start_sound(None, SFX_OOF);
            return false;
        }
        self.ev_do_door_tag(line_id, kind)
    }

    /// `P_UseSpecialLine` per `p_switch.c`.
    pub fn use_special_line(&mut self, thing: MobjId, line_id: LineId, side: usize) -> bool {
        let (special, flags) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.special, line.flags)
        };
        if side != 0 && special != 124 {
            return false;
        }
        let is_player = self.mobjs[thing.index()].player.is_some();
        if !is_player {
            if flags & ML_SECRET != 0 {
                return false;
            }
            if !matches!(special, 1 | 32 | 33 | 34) {
                return false;
            }
        }
        match special {
            1 | 26 | 27 | 28 | 31 | 32 | 33 | 34 | 117 | 118 => {
                self.ev_vertical_door(line_id, thing);
            }
            7 => {
                if self.ev_build_stairs(line_id, false) {
                    self.change_switch_texture(line_id, false);
                }
            }
            9 => {
                if self.ev_do_donut(line_id) {
                    self.change_switch_texture(line_id, false);
                }
            }
            11 => {
                self.change_switch_texture(line_id, false);
                self.set_level_exit(false);
            }
            14 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISEANDCHANGE, 32) {
                    self.change_switch_texture(line_id, false);
                }
            }
            15 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISEANDCHANGE, 24) {
                    self.change_switch_texture(line_id, false);
                }
            }
            18 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTONEAREST) {
                    self.change_switch_texture(line_id, false);
                }
            }
            20 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0) {
                    self.change_switch_texture(line_id, false);
                }
            }
            21 => {
                if self.ev_do_plat_tag(line_id, PLAT_DOWNWAITUPSTAY, 0) {
                    self.change_switch_texture(line_id, false);
                }
            }
            23 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST) {
                    self.change_switch_texture(line_id, false);
                }
            }
            29 => {
                if self.ev_do_door_tag(line_id, DOOR_NORMAL) {
                    self.change_switch_texture(line_id, false);
                }
            }
            41 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_LOWERTOFLOOR) {
                    self.change_switch_texture(line_id, false);
                }
            }
            71 => {
                if self.ev_do_floor_tag(line_id, FLOOR_TURBOLOWER) {
                    self.change_switch_texture(line_id, false);
                }
            }
            49 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_CRUSHANDRAISE) {
                    self.change_switch_texture(line_id, false);
                }
            }
            50 => {
                if self.ev_do_door_tag(line_id, DOOR_CLOSE) {
                    self.change_switch_texture(line_id, false);
                }
            }
            51 => {
                self.change_switch_texture(line_id, false);
                self.set_level_exit(true);
            }
            55 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH) {
                    self.change_switch_texture(line_id, false);
                }
            }
            101 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR) {
                    self.change_switch_texture(line_id, false);
                }
            }
            102 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOOR) {
                    self.change_switch_texture(line_id, false);
                }
            }
            103 => {
                if self.ev_do_door_tag(line_id, DOOR_OPEN) {
                    self.change_switch_texture(line_id, false);
                }
            }
            111 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZERAISE) {
                    self.change_switch_texture(line_id, false);
                }
            }
            112 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZEOPEN) {
                    self.change_switch_texture(line_id, false);
                }
            }
            113 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZECLOSE) {
                    self.change_switch_texture(line_id, false);
                }
            }
            122 => {
                if self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0) {
                    self.change_switch_texture(line_id, false);
                }
            }
            127 => {
                if self.ev_build_stairs(line_id, true) {
                    self.change_switch_texture(line_id, false);
                }
            }
            131 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTURBO) {
                    self.change_switch_texture(line_id, false);
                }
            }
            133 | 135 | 137 => {
                if self.ev_do_locked_door(line_id, DOOR_BLAZEOPEN, thing) {
                    self.change_switch_texture(line_id, false);
                }
            }
            140 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR512) {
                    self.change_switch_texture(line_id, false);
                }
            }
            42 => {
                if self.ev_do_door_tag(line_id, DOOR_CLOSE) {
                    self.change_switch_texture(line_id, true);
                }
            }
            43 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_LOWERTOFLOOR) {
                    self.change_switch_texture(line_id, true);
                }
            }
            45 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOOR) {
                    self.change_switch_texture(line_id, true);
                }
            }
            60 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST) {
                    self.change_switch_texture(line_id, true);
                }
            }
            61 => {
                if self.ev_do_door_tag(line_id, DOOR_OPEN) {
                    self.change_switch_texture(line_id, true);
                }
            }
            62 => {
                if self.ev_do_plat_tag(line_id, PLAT_DOWNWAITUPSTAY, 1) {
                    self.change_switch_texture(line_id, true);
                }
            }
            63 => {
                if self.ev_do_door_tag(line_id, DOOR_NORMAL) {
                    self.change_switch_texture(line_id, true);
                }
            }
            64 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR) {
                    self.change_switch_texture(line_id, true);
                }
            }
            65 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH) {
                    self.change_switch_texture(line_id, true);
                }
            }
            66 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISEANDCHANGE, 24) {
                    self.change_switch_texture(line_id, true);
                }
            }
            67 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISEANDCHANGE, 32) {
                    self.change_switch_texture(line_id, true);
                }
            }
            68 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0) {
                    self.change_switch_texture(line_id, true);
                }
            }
            69 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTONEAREST) {
                    self.change_switch_texture(line_id, true);
                }
            }
            70 => {
                if self.ev_do_floor_tag(line_id, FLOOR_TURBOLOWER) {
                    self.change_switch_texture(line_id, true);
                }
            }
            114 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZERAISE) {
                    self.change_switch_texture(line_id, true);
                }
            }
            115 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZEOPEN) {
                    self.change_switch_texture(line_id, true);
                }
            }
            116 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZECLOSE) {
                    self.change_switch_texture(line_id, true);
                }
            }
            123 => {
                if self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0) {
                    self.change_switch_texture(line_id, true);
                }
            }
            132 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTURBO) {
                    self.change_switch_texture(line_id, true);
                }
            }
            99 | 134 | 136 => {
                if self.ev_do_locked_door(line_id, DOOR_BLAZEOPEN, thing) {
                    self.change_switch_texture(line_id, true);
                }
            }
            138 => {
                self.ev_light_turn_on(line_id, 255);
                self.change_switch_texture(line_id, true);
            }
            139 => {
                self.ev_light_turn_on(line_id, 35);
                self.change_switch_texture(line_id, true);
            }
            _ => {}
        }
        true
    }

    fn set_level_exit(&mut self, secret: bool) {
        self.level_completed = true;
        self.secret_exit = secret;
    }

    /// `P_CrossSpecialLine` per `p_spec.c`.
    pub fn cross_special_line(&mut self, line_id: LineId, side: usize, thing: MobjId) {
        let special = self.level.as_ref().unwrap().lines[line_id.index()].special;
        let is_player = self.mobjs[thing.index()].player.is_some();
        if !is_player {
            let thing_type = self.mobjs[thing.index()].mobj_type;
            if matches!(
                thing_type,
                MT_ROCKET | MT_PLASMA | MT_BFG | MT_TROOPSHOT | MT_HEADSHOT | MT_BRUISERSHOT
            ) {
                return;
            }
            if !matches!(special, 39 | 97 | 125 | 126 | 4 | 10 | 88) {
                return;
            }
        }
        match special {
            2 => {
                self.ev_do_door_tag(line_id, DOOR_OPEN);
                self.clear_line_special(line_id);
            }
            3 => {
                self.ev_do_door_tag(line_id, DOOR_CLOSE);
                self.clear_line_special(line_id);
            }
            4 => {
                self.ev_do_door_tag(line_id, DOOR_NORMAL);
                self.clear_line_special(line_id);
            }
            5 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR);
                self.clear_line_special(line_id);
            }
            6 => {
                self.ev_do_ceiling_tag(line_id, CEIL_FASTCRUSHANDRAISE);
                self.clear_line_special(line_id);
            }
            8 => {
                self.ev_build_stairs(line_id, false);
                self.clear_line_special(line_id);
            }
            10 => {
                self.ev_do_plat_tag(line_id, PLAT_DOWNWAITUPSTAY, 0);
                self.clear_line_special(line_id);
            }
            12 => {
                self.ev_light_turn_on(line_id, 0);
                self.clear_line_special(line_id);
            }
            13 => {
                self.ev_light_turn_on(line_id, 255);
                self.clear_line_special(line_id);
            }
            16 => {
                self.ev_do_door_tag(line_id, DOOR_CLOSE30THENOPEN);
                self.clear_line_special(line_id);
            }
            17 => {
                self.ev_start_light_strobing(line_id);
                self.clear_line_special(line_id);
            }
            19 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOOR);
                self.clear_line_special(line_id);
            }
            22 => {
                self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0);
                self.clear_line_special(line_id);
            }
            25 => {
                self.ev_do_ceiling_tag(line_id, CEIL_CRUSHANDRAISE);
                self.clear_line_special(line_id);
            }
            30 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISETOTEXTURE);
                self.clear_line_special(line_id);
            }
            35 => {
                self.ev_light_turn_on(line_id, 35);
                self.clear_line_special(line_id);
            }
            36 => {
                self.ev_do_floor_tag(line_id, FLOOR_TURBOLOWER);
                self.clear_line_special(line_id);
            }
            37 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERANDCHANGE);
                self.clear_line_special(line_id);
            }
            38 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST);
                self.clear_line_special(line_id);
            }
            39 => {
                self.ev_teleport(line_id, side, thing);
                self.clear_line_special(line_id);
            }
            40 => {
                self.ev_do_ceiling_tag(line_id, CEIL_RAISETOHIGHEST);
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST);
                self.clear_line_special(line_id);
            }
            44 => {
                self.ev_do_ceiling_tag(line_id, CEIL_LOWERANDCRUSH);
                self.clear_line_special(line_id);
            }
            52 => {
                self.set_level_exit(false);
            }
            53 => {
                self.ev_do_plat_tag(line_id, PLAT_PERPETUALRAISE, 0);
                self.clear_line_special(line_id);
            }
            54 => {
                self.ev_stop_plat(line_id);
                self.clear_line_special(line_id);
            }
            56 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH);
                self.clear_line_special(line_id);
            }
            57 => {
                self.ev_ceiling_crush_stop(line_id);
                self.clear_line_special(line_id);
            }
            58 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24);
                self.clear_line_special(line_id);
            }
            59 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24ANDCHANGE);
                self.clear_line_special(line_id);
            }
            104 => {
                self.ev_turn_tag_lights_off(line_id);
                self.clear_line_special(line_id);
            }
            108 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZERAISE);
                self.clear_line_special(line_id);
            }
            109 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZEOPEN);
                self.clear_line_special(line_id);
            }
            100 => {
                self.ev_build_stairs(line_id, true);
                self.clear_line_special(line_id);
            }
            110 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZECLOSE);
                self.clear_line_special(line_id);
            }
            119 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTONEAREST);
                self.clear_line_special(line_id);
            }
            121 => {
                self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0);
                self.clear_line_special(line_id);
            }
            124 => {
                self.set_level_exit(true);
            }
            125 => {
                if !is_player {
                    self.ev_teleport(line_id, side, thing);
                    self.clear_line_special(line_id);
                }
            }
            130 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTURBO);
                self.clear_line_special(line_id);
            }
            141 => {
                self.ev_do_ceiling_tag(line_id, CEIL_SILENTCRUSHANDRAISE);
                self.clear_line_special(line_id);
            }
            72 => {
                self.ev_do_ceiling_tag(line_id, CEIL_LOWERANDCRUSH);
            }
            73 => {
                self.ev_do_ceiling_tag(line_id, CEIL_CRUSHANDRAISE);
            }
            74 => {
                self.ev_ceiling_crush_stop(line_id);
            }
            75 => {
                self.ev_do_door_tag(line_id, DOOR_CLOSE);
            }
            76 => {
                self.ev_do_door_tag(line_id, DOOR_CLOSE30THENOPEN);
            }
            77 => {
                self.ev_do_ceiling_tag(line_id, CEIL_FASTCRUSHANDRAISE);
            }
            79 => {
                self.ev_light_turn_on(line_id, 35);
            }
            80 => {
                self.ev_light_turn_on(line_id, 0);
            }
            81 => {
                self.ev_light_turn_on(line_id, 255);
            }
            82 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST);
            }
            83 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOOR);
            }
            84 => {
                self.ev_do_floor_tag(line_id, FLOOR_LOWERANDCHANGE);
            }
            86 => {
                self.ev_do_door_tag(line_id, DOOR_OPEN);
            }
            87 => {
                self.ev_do_plat_tag(line_id, PLAT_PERPETUALRAISE, 0);
            }
            88 => {
                self.ev_do_plat_tag(line_id, PLAT_DOWNWAITUPSTAY, 0);
            }
            89 => {
                self.ev_stop_plat(line_id);
            }
            90 => {
                self.ev_do_door_tag(line_id, DOOR_NORMAL);
            }
            91 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR);
            }
            92 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24);
            }
            93 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24ANDCHANGE);
            }
            94 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH);
            }
            95 => {
                self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0);
            }
            96 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISETOTEXTURE);
            }
            97 => {
                self.ev_teleport(line_id, side, thing);
            }
            98 => {
                self.ev_do_floor_tag(line_id, FLOOR_TURBOLOWER);
            }
            105 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZERAISE);
            }
            106 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZEOPEN);
            }
            107 => {
                self.ev_do_door_tag(line_id, DOOR_BLAZECLOSE);
            }
            120 => {
                self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0);
            }
            126 => {
                if !is_player {
                    self.ev_teleport(line_id, side, thing);
                }
            }
            128 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTONEAREST);
            }
            129 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTURBO);
            }
            _ => {}
        }
    }

    fn clear_line_special(&mut self, line_id: LineId) {
        self.level.as_mut().unwrap().lines[line_id.index()].special = 0;
    }

    /// `P_ShootSpecialLine` using the active `shoot_thing` global.
    pub fn shoot_special_line(&mut self, line_id: LineId) {
        let thing = self.shoot_thing;
        self.shoot_special_line_from(thing, line_id);
    }

    /// `P_ShootSpecialLine` with an explicit shooter (needed by tests/tools).
    pub fn shoot_special_line_from(&mut self, thing: Option<MobjId>, line_id: LineId) {
        let special = self.level.as_ref().unwrap().lines[line_id.index()].special;
        if let Some(id) = thing
            && self.mobjs[id.index()].player.is_none()
            && special != 46
        {
            return;
        }
        match special {
            24 => {
                self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR);
                self.change_switch_texture(line_id, false);
            }
            46 => {
                self.ev_do_door_tag(line_id, DOOR_OPEN);
                self.change_switch_texture(line_id, true);
            }
            47 => {
                self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0);
                self.change_switch_texture(line_id, false);
            }
            _ => {}
        }
    }

    fn ev_teleport(&mut self, line_id: LineId, side: usize, thing: MobjId) {
        if self.mobjs[thing.index()].flags & MF_MISSILE != 0 || side == 1 {
            return;
        }
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let num_sectors = self.level.as_ref().unwrap().sectors.len();
        for i in 0..num_sectors {
            if self.level.as_ref().unwrap().sectors[i].tag != tag {
                continue;
            }
            let mut target = None;
            for (idx, m) in self.mobjs.iter().enumerate() {
                if m.removed || m.mobj_type != MT_TELEPORTMAN {
                    continue;
                }
                let ss = m.subsector;
                let sector = self.level.as_ref().unwrap().subsectors[ss.index()].sector;
                if sector.index() != i {
                    continue;
                }
                target = Some((MobjId(idx), m.x, m.y, m.angle));
                break;
            }
            let Some((_tid, tx, ty, ta)) = target else {
                continue;
            };
            let (ox, oy, oz) = {
                let m = &self.mobjs[thing.index()];
                (m.x, m.y, m.z)
            };
            if !self.teleport_move(thing, tx, ty) {
                return;
            }
            let tz = {
                let m = &mut self.mobjs[thing.index()];
                m.z = m.floorz;
                m.z
            };
            if let Some(pi) = self.mobjs[thing.index()].player {
                let vh = self.players[pi].view_height;
                self.players[pi].view_z = tz.wrapping_add(vh);
            }
            if let Ok(fog) = self.spawn_mobj(ox, oy, oz, MT_TFOG) {
                self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
            }
            let fine = (ta >> doom_core::tables::ANGLETOFINESHIFT) as usize;
            let dx = fixed_mul(20 * FRACUNIT, fine_angle_cos(fine));
            let dy = fixed_mul(20 * FRACUNIT, fine_angle_sin(fine));
            if let Ok(fog) = self.spawn_mobj(tx.wrapping_add(dx), ty.wrapping_add(dy), tz, MT_TFOG)
            {
                self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
            }
            if self.mobjs[thing.index()].player.is_some() {
                self.mobjs[thing.index()].reactiontime = 18;
            }
            let m = &mut self.mobjs[thing.index()];
            m.angle = ta;
            m.momx = 0;
            m.momy = 0;
            m.momz = 0;
            return;
        }
    }

    /// `P_PlayerInSpecialSector`.
    pub fn player_in_special_sector(&mut self, pi: usize) {
        let Some(mo_id) = self.players[pi].mo else {
            return;
        };
        let subsec = self.mobjs[mo_id.index()].subsector;
        let sector = self.level.as_ref().unwrap().subsectors[subsec.index()].sector;
        let (floor, special) = {
            let s = &self.level.as_ref().unwrap().sectors[sector.index()];
            (s.floor_height, s.special)
        };
        if self.mobjs[mo_id.index()].z != floor {
            return;
        }
        match special {
            5 => {
                let iron = self.players[pi].powers[3] != 0;
                if !iron && self.leveltime & 0x1f == 0 {
                    self.damage_mobj(mo_id, None, None, 10);
                }
            }
            7 => {
                let iron = self.players[pi].powers[3] != 0;
                if !iron && self.leveltime & 0x1f == 0 {
                    self.damage_mobj(mo_id, None, None, 5);
                }
            }
            16 | 4 => {
                let iron = self.players[pi].powers[3] != 0;
                let apply = !iron || self.rng.p_random() < 5;
                if apply && self.leveltime & 0x1f == 0 {
                    self.damage_mobj(mo_id, None, None, 20);
                }
            }
            9 => {
                self.players[pi].secret_count += 1;
                self.level.as_mut().unwrap().sectors[sector.index()].special = 0;
            }
            11 => {
                self.players[pi].cheats &= !CF_GODMODE;
                if self.leveltime & 0x1f == 0 {
                    self.damage_mobj(mo_id, None, None, 20);
                }
                if self.players[pi].health <= 10 {
                    self.level_completed = true;
                    self.secret_exit = false;
                }
            }
            // C calls I_Error for unknown specials; keep the engine panic-free
            // and ignore unknown values (including 0).
            _ => {}
        }
    }

    /// `P_UpdateSpecials` (scrolling lines and buttons).
    pub fn update_specials(&mut self) {
        if self.level_timer {
            self.level_time_count = self.level_time_count.wrapping_sub(1);
            if self.level_time_count == 0 {
                self.level_completed = true;
                self.secret_exit = false;
            }
        }
        let line_specials = self.line_specials.clone();
        for line_id in line_specials {
            let (special, side0) = {
                let line = &self.level.as_ref().unwrap().lines[line_id.index()];
                (line.special, line.side_num[0])
            };
            if special == 48
                && let Ok(si) = usize::try_from(side0)
                && si < self.level.as_ref().unwrap().sides.len()
            {
                let side = &mut self.level.as_mut().unwrap().sides[si];
                side.texture_offset = side.texture_offset.wrapping_add(FRACUNIT);
            }
        }
        for slot in 0..MAXBUTTONS {
            let Some(i) = self
                .buttons
                .iter()
                .position(|b| b.slot == slot && b.timer > 0)
            else {
                continue;
            };
            self.buttons[i].timer -= 1;
            if self.buttons[i].timer == 0 {
                let line_id = self.buttons[i].line;
                let where_ = self.buttons[i].where_;
                let btexture = self.buttons[i].btexture;
                let side_idx = self
                    .level
                    .as_ref()
                    .and_then(|level| level.lines.get(line_id.index()))
                    .and_then(|line| usize::try_from(line.side_num[0]).ok());
                if let Some(side_idx) = side_idx {
                    let level = self.level.as_mut().unwrap();
                    if side_idx < level.sides.len() {
                        let side = &mut level.sides[side_idx];
                        match where_ {
                            0 => side.top_texture = btexture,
                            1 => side.mid_texture = btexture,
                            _ => side.bottom_texture = btexture,
                        }
                    }
                }
                self.start_sound(Some(SoundOrigin::ButtonExpiry(slot)), SFX_SWTCHN);
                self.buttons.remove(i);
            }
        }
    }

    /// `P_RespawnSpecials` (deathmatch altdeath item respawn).
    pub fn respawn_specials(&mut self) {
        if self.deathmatch != 2 || self.ique_head == self.ique_tail {
            return;
        }
        let Some((thing, time)) = self.ique[self.ique_tail] else {
            return;
        };
        if self.leveltime - time < 30 * 35 {
            return;
        }
        let x = Fixed::from(thing.x) << FRACBITS;
        let y = Fixed::from(thing.y) << FRACBITS;
        let ss = self.level.as_ref().unwrap().point_in_subsector(x, y);
        let sector = self.level.as_ref().unwrap().subsectors[ss.index()].sector;
        let floor = self.level.as_ref().unwrap().sectors[sector.index()].floor_height;
        if let Ok(fog) = self.spawn_mobj(x, y, floor, MT_IFOG) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_ITMBK);
        }
        if let Some(idx) =
            (0..NUMMOBJTYPES).find(|&i| MOBJ_INFO[i].doomed_num == i32::from(thing.thing_type))
        {
            let z = if MOBJ_INFO[idx].flags & MF_SPAWNCEILING != 0 {
                crate::game::ONCEILINGZ
            } else {
                crate::game::ONFLOORZ
            };
            if let Ok(mo) = self.spawn_mobj(x, y, z, idx) {
                let turns = i32::from(thing.angle) / 45;
                let m = &mut self.mobjs[mo.index()];
                m.spawnpoint = thing;
                m.angle = doom_core::angle::ANG45.wrapping_mul(turns as u32);
            }
        }
        let idx = self.ique_tail;
        self.ique[idx] = None;
        self.ique_tail = (self.ique_tail + 1) & (crate::game::ITEM_QUEUE_SIZE - 1);
    }
}
