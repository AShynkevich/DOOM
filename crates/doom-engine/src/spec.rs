// SPDX-License-Identifier: GPL-2.0-only

//! Special lines, sector specials, doors/plats/floors/ceilings/lights
//! (`p_spec.c`, `p_switch.c`, `p_plats.c`, `p_doors.c`, `p_floor.c`,
//! `p_ceilng.c`, `p_lights.c`).

use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_mul};
use doom_core::info::{
    MF_DROPPED, MF_SHOOTABLE, MF_SOLID, MOBJ_INFO, MT_BFG, MT_BLOOD, MT_BRUISERSHOT, MT_HEADSHOT,
    MT_PLASMA, MT_ROCKET, MT_TELEPORTMAN, MT_TFOG, MT_TROOPSHOT, NUMMOBJTYPES, S_GIBS,
};
use doom_core::sounds::{
    SFX_BDCLS, SFX_BDOPN, SFX_DORCLS, SFX_DOROPN, SFX_ITMBK, SFX_NONE, SFX_OOF, SFX_PSTART,
    SFX_PSTOP, SFX_STNMOV, SFX_SWTCHN, SFX_SWTCHX, SFX_TELEPT,
};

use crate::game::{CF_GODMODE, GameMode, GameState};
use crate::ids::{CeilingId, DoorId, FloorId, LightId, LineId, MobjId, PlatId, SectorId};
use crate::level::{ML_SECRET, ML_TWOSIDED};
use crate::maputl::point_on_side;
use crate::resources::FlatId;
use crate::sound::SoundOrigin;

// Door types (`vldoor_e`).
const DOOR_NORMAL: i32 = 0;
const DOOR_CLOSE30THENOPEN: i32 = 1;
const DOOR_CLOSE: i32 = 2;
const DOOR_OPEN: i32 = 3;
const DOOR_RAISEIN5MINS: i32 = 4;
const DOOR_BLAZERAISE: i32 = 5;
const DOOR_BLAZEOPEN: i32 = 6;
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

// Floor/ceiling types.
const FLOOR_LOWERFLOOR: i32 = 0;
const FLOOR_LOWERFLOORTOLOWEST: i32 = 1;
const FLOOR_TURBOLOWER: i32 = 2;
const FLOOR_RAISEFLOOR: i32 = 3;
const FLOOR_RAISEFLOORTONEAREST: i32 = 4;
const FLOOR_LOWERANDCHANGE: i32 = 6;
const FLOOR_RAISEFLOOR24: i32 = 7;
const FLOOR_RAISEFLOOR24ANDCHANGE: i32 = 8;
const FLOOR_RAISEFLOORCRUSH: i32 = 9;
const FLOOR_RAISEFLOORTURBO: i32 = 10;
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
    pub line: LineId,
    pub where_: u8,
    pub btexture: usize,
    pub timer: i32,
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
        self.plats.push(p);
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
        let mut heights = Vec::new();
        for &line_id in &level.sectors[sector.index()].lines {
            if let Some(other) = self.next_sector(line_id, sector) {
                let h = level.sectors[other.index()].floor_height;
                if h > current && !heights.contains(&h) {
                    heights.push(h);
                }
            }
        }
        heights.into_iter().min().unwrap_or(current)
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
                    self.level.as_mut().unwrap().sectors[i].special = 0;
                    self.push_door(VerticalDoor {
                        sector,
                        kind: DOOR_CLOSE,
                        top_height: self.level.as_ref().unwrap().sectors[i].ceiling_height,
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
                        direction: 0,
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
                        min_light: min.min(light),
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
    }

    /// Door line special handling (`EV_VerticalDoor`).
    pub fn ev_vertical_door(&mut self, line_id: LineId, thing: MobjId) -> bool {
        let level = self.level.as_ref().unwrap();
        let line = &level.lines[line_id.index()];
        if line.back_sector.is_none() {
            return false;
        }
        let side = point_on_side(
            level,
            self.mobjs[thing.index()].x,
            self.mobjs[thing.index()].y,
            line_id,
        );
        let sector = if side == 0 {
            line.back_sector.unwrap()
        } else {
            line.front_sector.unwrap()
        };
        let special = line.special;
        let player_idx = self.mobjs[thing.index()].player;
        let locked_key = match special {
            26 | 32 => Some(0usize),
            27 | 34 => Some(1),
            28 | 33 => Some(2),
            _ => None,
        };
        if let Some(key) = locked_key {
            if player_idx.is_none() {
                return false;
            }
            if !self.players[player_idx.unwrap()].cards[key] {
                if let Some(pi) = player_idx {
                    self.players[pi].message = Some("You need a key.".into());
                }
                self.start_sound(None, SFX_OOF);
                return false;
            }
        }
        let kind = match special {
            117 => DOOR_BLAZERAISE,
            118 => DOOR_BLAZEOPEN,
            31..=34 => DOOR_OPEN,
            26..=28 => DOOR_NORMAL,
            _ => DOOR_NORMAL,
        };
        if let Some(idx) = self.door_for_sector(sector) {
            match special {
                1 | 26 | 27 | 28 | 117 => {
                    if self.doors[idx].direction == -1 {
                        self.doors[idx].direction = 1;
                        return true;
                    }
                    if player_idx.is_none() {
                        return false;
                    }
                    self.doors[idx].direction = -1;
                    return true;
                }
                _ => return false,
            }
        }
        let top = self
            .lowest_ceiling_surrounding(sector)
            .wrapping_sub(4 * FRACUNIT);
        if top <= self.level.as_ref().unwrap().sectors[sector.index()].ceiling_height {
            return false;
        }
        let speed = if kind >= DOOR_BLAZERAISE {
            VDOORSPEED * 4
        } else {
            VDOORSPEED
        };
        let top_wait = VDOORWAIT;
        let sound = if special == 117 || special == 118 {
            SFX_BDOPN
        } else {
            SFX_DOROPN
        };
        self.start_sound(Some(SoundOrigin::Sector(sector)), sound);
        self.push_door(VerticalDoor {
            sector,
            kind,
            top_height: top,
            speed,
            direction: 1,
            top_wait,
            top_countdown: 0,
            removed: false,
        });
        true
    }

    fn ev_do_door_tag(&mut self, line_id: LineId, kind: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut any = false;
        for sector in sectors {
            if self.door_for_sector(sector).is_some() {
                continue;
            }
            let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
            let ceiling_height = sec.ceiling_height;
            let top = self
                .lowest_ceiling_surrounding(sector)
                .wrapping_sub(4 * FRACUNIT);
            let (speed, top_wait, direction, top_height) = match kind {
                DOOR_BLAZECLOSE => (VDOORSPEED * 4, VDOORWAIT, -1, top),
                DOOR_CLOSE => (VDOORSPEED, VDOORWAIT, -1, top),
                DOOR_CLOSE30THENOPEN => (VDOORSPEED, VDOORWAIT, -1, sec.ceiling_height),
                DOOR_BLAZERAISE | DOOR_BLAZEOPEN => (VDOORSPEED * 4, VDOORWAIT, 1, top),
                _ => (VDOORSPEED, VDOORWAIT, 1, top),
            };
            self.push_door(VerticalDoor {
                sector,
                kind,
                top_height,
                speed,
                direction,
                top_wait,
                top_countdown: 0,
                removed: false,
            });
            let origin = Some(SoundOrigin::Sector(sector));
            match kind {
                DOOR_BLAZECLOSE => self.start_sound(origin, SFX_BDCLS),
                DOOR_CLOSE | DOOR_CLOSE30THENOPEN => self.start_sound(origin, SFX_DORCLS),
                DOOR_BLAZERAISE | DOOR_BLAZEOPEN if top_height != ceiling_height => {
                    self.start_sound(origin, SFX_BDOPN);
                }
                DOOR_NORMAL | DOOR_OPEN if top_height != ceiling_height => {
                    self.start_sound(origin, SFX_DOROPN);
                }
                _ => {}
            }
            any = true;
        }
        any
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
                    if !ids.contains(id) {
                        ids.push(*id);
                    }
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
            if kind == FLOOR_LOWERANDCHANGE || kind == FLOOR_RAISEFLOOR24ANDCHANGE {
                let s = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                s.floor_pic = texture;
                s.special = newspecial;
            }
            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
            self.floors[id.index()].removed = true;
        }
    }

    pub fn run_ceiling(&mut self, id: CeilingId) {
        let (sector, speed, dest, direction, kind) = {
            let c = &self.ceilings[id.index()];
            (
                c.sector,
                c.speed,
                if c.direction == 1 {
                    c.top_height
                } else {
                    c.bottom_height
                },
                c.direction,
                c.kind,
            )
        };
        let crush = self.ceilings[id.index()].crush;
        let result = self.plane_move(sector, speed, dest, crush, false, direction);
        if direction != 0 && self.leveltime & 7 == 0 && kind != CEIL_SILENTCRUSHANDRAISE {
            self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_STNMOV);
        }
        if result == 2 {
            let removed = !matches!(
                kind,
                CEIL_CRUSHANDRAISE | CEIL_FASTCRUSHANDRAISE | CEIL_SILENTCRUSHANDRAISE
            );
            if removed {
                self.ceilings[id.index()].removed = true;
            } else {
                if kind == CEIL_SILENTCRUSHANDRAISE {
                    self.start_sound(Some(SoundOrigin::Sector(sector)), SFX_PSTOP);
                }
                let c = &mut self.ceilings[id.index()];
                c.direction = -c.direction;
                let (bottom, top) = (c.bottom_height, c.top_height);
                if c.direction == 1 {
                    /* now raising */
                    c.top_height = top;
                } else {
                    c.bottom_height = bottom;
                }
            }
        }
    }

    pub fn run_plat(&mut self, id: PlatId) {
        let (sector, speed, low, high, wait, mut count, mut status, kind, crush) = {
            let p = &self.plats[id.index()];
            (
                p.sector, p.speed, p.low, p.high, p.wait, p.count, p.status, p.kind, p.crush,
            )
        };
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
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut any = false;
        for sector in sectors {
            if self.floor_for_sector(sector).is_some() {
                continue;
            }
            let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
            let (dest, direction, speed, newspecial, texture) = match kind {
                FLOOR_LOWERFLOORTOLOWEST => (
                    self.lowest_floor_surrounding(sector),
                    -1,
                    FRACUNIT,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_TURBOLOWER => (
                    self.highest_floor_surrounding(sector),
                    -1,
                    FRACUNIT * 4,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_LOWERFLOOR | FLOOR_LOWERANDCHANGE => (
                    self.highest_floor_surrounding(sector),
                    -1,
                    FRACUNIT,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_RAISEFLOOR => (sec.ceiling_height, 1, FRACUNIT, 0, sec.floor_pic),
                FLOOR_RAISEFLOORTONEAREST => (
                    self.next_highest_floor(sector, sec.floor_height),
                    1,
                    FRACUNIT,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_RAISEFLOOR24 | FLOOR_RAISEFLOOR24ANDCHANGE => (
                    sec.floor_height.wrapping_add(24 * FRACUNIT),
                    1,
                    FRACUNIT,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_RAISEFLOORCRUSH => (
                    sec.ceiling_height.wrapping_sub(8 * FRACUNIT),
                    1,
                    FRACUNIT * 2,
                    0,
                    sec.floor_pic,
                ),
                FLOOR_RAISEFLOORTURBO => (sec.ceiling_height, 1, FRACUNIT * 4, 0, sec.floor_pic),
                FLOOR_RAISEFLOOR512 => (
                    sec.floor_height.wrapping_add(512 * FRACUNIT),
                    1,
                    FRACUNIT * 2,
                    0,
                    sec.floor_pic,
                ),
                _ => (sec.floor_height, 1, FRACUNIT, 0, sec.floor_pic),
            };
            self.push_floor(FloorMove {
                sector,
                kind,
                crush: kind == FLOOR_RAISEFLOORCRUSH,
                direction,
                newspecial,
                texture,
                dest_height: dest,
                speed,
                removed: false,
            });
            any = true;
        }
        any
    }

    fn ev_build_stairs(&mut self, line_id: LineId, turbo: bool) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        if sectors.is_empty() {
            return false;
        }
        let mut height = self.level.as_ref().unwrap().sectors[sectors[0].index()].floor_height;
        let step = if turbo { 16 * FRACUNIT } else { 8 * FRACUNIT };
        let speed = if turbo { FRACUNIT * 2 } else { FRACUNIT / 4 };
        let mut any = false;
        for sector in sectors {
            if self.floor_for_sector(sector).is_some() {
                continue;
            }
            height = height.wrapping_add(step);
            let s = &self.level.as_ref().unwrap().sectors[sector.index()];
            let texture = s.floor_pic;
            let newspecial = s.special;
            self.push_floor(FloorMove {
                sector,
                kind: FLOOR_RAISEFLOOR,
                crush: false,
                direction: 1,
                newspecial,
                texture,
                dest_height: height,
                speed,
                removed: false,
            });
            any = true;
        }
        any
    }

    fn ev_do_donut(&mut self, line_id: LineId) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut any = false;
        for s1 in sectors {
            if self.floor_for_sector(s1).is_some() {
                continue;
            }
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
                let (s3_floor, s3_floor_pic) = {
                    let sec = &self.level.as_ref().unwrap().sectors[s3.index()];
                    (sec.floor_height, sec.floor_pic)
                };
                self.push_floor(FloorMove {
                    sector: s2,
                    kind: FLOOR_RAISEFLOOR,
                    crush: false,
                    direction: 1,
                    newspecial: 0,
                    texture: s3_floor_pic,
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
                    texture: s3_floor_pic,
                    dest_height: s3_floor,
                    speed: FRACUNIT / 2,
                    removed: false,
                });
                any = true;
                break;
            }
        }
        any
    }

    fn ev_do_ceiling_tag(&mut self, line_id: LineId, kind: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut any = false;
        for sector in sectors {
            let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
            let (bottom, top, direction, speed) = match kind {
                CEIL_LOWERTOFLOOR | CEIL_LOWERANDCRUSH => {
                    (sec.floor_height, sec.ceiling_height, -1, FRACUNIT)
                }
                CEIL_RAISETOHIGHEST => (
                    sec.ceiling_height,
                    self.highest_ceiling_surrounding(sector),
                    1,
                    FRACUNIT,
                ),
                CEIL_FASTCRUSHANDRAISE => (sec.floor_height, sec.ceiling_height, -1, FRACUNIT * 4),
                _ => (sec.floor_height, sec.ceiling_height, -1, FRACUNIT),
            };
            self.push_ceiling(CeilingMove {
                sector,
                kind,
                bottom_height: bottom,
                top_height: top,
                speed,
                crush: kind != CEIL_RAISETOHIGHEST,
                direction,
                tag: self.level.as_ref().unwrap().lines[line_id.index()].tag as i32,
                old_direction: direction,
                removed: false,
            });
            any = true;
        }
        any
    }

    fn ev_do_plat_tag(&mut self, line_id: LineId, kind: i32, amount: i32) -> bool {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let front_floor_pic = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            let side_idx = usize::try_from(line.side_num[0]).unwrap_or(0);
            let side = &self.level.as_ref().unwrap().sides[side_idx];
            let sec = side.sector;
            self.level.as_ref().unwrap().sectors[sec.index()].floor_pic
        };
        let mut any = false;
        for sector in sectors {
            if self.plat_for_sector(sector).is_some() {
                continue;
            }
            let (floor_h, ceil_h) = {
                let sec = &self.level.as_ref().unwrap().sectors[sector.index()];
                (sec.floor_height, sec.ceiling_height)
            };
            let _ = ceil_h;
            let mut low = self.lowest_floor_surrounding(sector);
            if low > floor_h {
                low = floor_h;
            }
            let mut high = self.highest_floor_surrounding(sector);
            if high < floor_h {
                high = floor_h;
            }
            let (speed, wait, status) = match kind {
                PLAT_RAISETONEARESTANDCHANGE => {
                    high = self.next_highest_floor(sector, floor_h);
                    let sec = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                    sec.floor_pic = front_floor_pic;
                    sec.special = 0;
                    (FRACUNIT / 2, 0, UP)
                }
                PLAT_RAISEANDCHANGE => {
                    high = floor_h.wrapping_add(amount * FRACUNIT);
                    let sec = &mut self.level.as_mut().unwrap().sectors[sector.index()];
                    sec.floor_pic = front_floor_pic;
                    (FRACUNIT / 2, 0, UP)
                }
                PLAT_DOWNWAITUPSTAY => (FRACUNIT * 4, 35 * PLATWAIT, DOWN),
                PLAT_BLAZEDWUS => (FRACUNIT * 8, 35 * PLATWAIT, DOWN),
                PLAT_PERPETUALRAISE => (FRACUNIT, 35 * PLATWAIT, self.rng.p_random() & 1),
                _ => (FRACUNIT, 35 * PLATWAIT, DOWN),
            };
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
                tag: tag as i32,
                removed: false,
            });
            let sound = match kind {
                PLAT_RAISETONEARESTANDCHANGE | PLAT_RAISEANDCHANGE => SFX_STNMOV,
                PLAT_DOWNWAITUPSTAY | PLAT_BLAZEDWUS | PLAT_PERPETUALRAISE => SFX_PSTART,
                _ => SFX_NONE,
            };
            if sound != SFX_NONE {
                self.start_sound(Some(SoundOrigin::Sector(sector)), sound);
            }
            any = true;
        }
        any
    }

    fn ev_light_turn_on(&mut self, line_id: LineId, bright: i32) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let mut max = 0i32;
        if bright == 0 {
            for s in &sectors {
                max = max.max(self.level.as_ref().unwrap().sectors[s.index()].light_level as i32);
            }
        }
        for s in sectors {
            let light = if bright != 0 { bright } else { max };
            self.level.as_mut().unwrap().sectors[s.index()].light_level = light as i16;
        }
    }

    fn ev_turn_tag_lights_off(&mut self, line_id: LineId) {
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let sectors = self.sectors_with_tag(tag);
        let levels: Vec<i16> = sectors
            .iter()
            .map(|s| self.level.as_ref().unwrap().sectors[s.index()].light_level)
            .collect();
        for (idx, s) in sectors.iter().enumerate() {
            let min = self.min_surrounding_light(*s, levels[idx] as i32);
            self.level.as_mut().unwrap().sectors[s.index()].light_level = min as i16;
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

    pub fn change_switch_texture(&mut self, line_id: LineId, use_again: bool) {
        if !use_again {
            self.level.as_mut().unwrap().lines[line_id.index()].special = 0;
        }
        let side_idx = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            match usize::try_from(line.side_num[0]) {
                Ok(i) => i,
                Err(_) => return,
            }
        };
        let line_special = self.level.as_ref().unwrap().lines[line_id.index()].special;
        let front_sector = self.level.as_ref().unwrap().lines[line_id.index()].front_sector;
        let sound = if line_special == 11 {
            SFX_SWTCHX
        } else {
            SFX_SWTCHN
        };
        let (top, mid, bot) = {
            let s = &self.level.as_ref().unwrap().sides[side_idx];
            (s.top_texture, s.mid_texture, s.bottom_texture)
        };
        let episode = match self.game_mode {
            GameMode::Shareware => 1,
            GameMode::Commercial => 3,
            _ => 2,
        };
        for (name1, name2, ep) in SWITCHES {
            if *ep > episode {
                continue;
            }
            let id1 = match self.resources.check_texture_num_for_name(name1) {
                Some(v) => v,
                None => continue,
            };
            let id2 = match self.resources.check_texture_num_for_name(name2) {
                Some(v) => v,
                None => continue,
            };
            let (where_, which) = if top == id1 {
                (0u8, 0usize)
            } else if mid == id1 {
                (1, 1)
            } else if bot == id1 {
                (2, 2)
            } else {
                continue;
            };
            let texture = if which == 0 {
                &mut self.level.as_mut().unwrap().sides[side_idx].top_texture
            } else if which == 1 {
                &mut self.level.as_mut().unwrap().sides[side_idx].mid_texture
            } else {
                &mut self.level.as_mut().unwrap().sides[side_idx].bottom_texture
            };
            *texture = id2;
            if use_again && !self.buttons.iter().any(|b| b.line == line_id) {
                self.buttons.push(Button {
                    line: line_id,
                    where_,
                    btexture: id1,
                    timer: 35,
                });
            }
            self.start_sound(front_sector.map(SoundOrigin::Sector), sound);
            return;
        }
    }

    /// `P_UseSpecialLine`. Returns whether the line was usable/relevant.
    pub fn use_special_line(&mut self, thing: MobjId, line_id: LineId, side: usize) -> bool {
        let (special, flags, tag) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.special, line.flags, line.tag)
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
        let _ = tag;
        match special {
            1 | 26 | 27 | 28 | 31 | 32 | 33 | 34 | 117 | 118 => {
                self.ev_vertical_door(line_id, thing);
            }
            29 | 103 | 111 | 112 | 113 => {
                let kind = if special == 112 {
                    DOOR_BLAZEOPEN
                } else if special == 113 {
                    DOOR_BLAZECLOSE
                } else if special == 111 {
                    DOOR_BLAZERAISE
                } else {
                    DOOR_OPEN
                };
                if self.ev_do_door_tag(line_id, kind) {
                    self.change_switch_texture(line_id, false);
                }
            }
            42 | 61 | 63 | 50 => {
                let kind = if special == 42 {
                    DOOR_CLOSE
                } else if special == 61 {
                    DOOR_OPEN
                } else {
                    DOOR_NORMAL
                };
                if self.ev_do_door_tag(line_id, kind) {
                    self.change_switch_texture(line_id, special == 42);
                }
            }
            75 | 76 | 90 | 105 | 106 | 107 | 109 | 110 => {
                let kind = match special {
                    75 => DOOR_CLOSE,
                    76 => DOOR_CLOSE30THENOPEN,
                    90 => DOOR_NORMAL,
                    105 => DOOR_BLAZERAISE,
                    106 => DOOR_BLAZEOPEN,
                    107 | 110 => DOOR_BLAZECLOSE,
                    _ => DOOR_OPEN,
                };
                self.ev_do_door_tag(line_id, kind);
            }
            114..=116 => {
                let kind = if special == 114 {
                    DOOR_BLAZERAISE
                } else if special == 115 {
                    DOOR_BLAZEOPEN
                } else {
                    DOOR_BLAZECLOSE
                };
                if self.ev_do_door_tag(line_id, kind) {
                    self.change_switch_texture(line_id, true);
                }
            }
            18 | 23 | 69 | 70 | 102 | 132 => {
                let kind = match special {
                    18 | 69 => FLOOR_RAISEFLOORTONEAREST,
                    23 => FLOOR_LOWERFLOORTOLOWEST,
                    70 => FLOOR_TURBOLOWER,
                    102 => FLOOR_LOWERFLOOR,
                    132 => FLOOR_RAISEFLOORTURBO,
                    _ => FLOOR_RAISEFLOORTONEAREST,
                };
                if self.ev_do_floor_tag(line_id, kind) {
                    self.change_switch_texture(line_id, matches!(special, 69 | 70 | 132));
                }
            }
            45 | 60 | 71 | 101 | 131 | 140 => {
                let kind = match special {
                    45 => FLOOR_LOWERFLOOR,
                    60 => FLOOR_LOWERFLOORTOLOWEST,
                    71 => FLOOR_TURBOLOWER,
                    101 => FLOOR_RAISEFLOOR,
                    131 => FLOOR_RAISEFLOORTURBO,
                    _ => FLOOR_RAISEFLOOR512,
                };
                if self.ev_do_floor_tag(line_id, kind) {
                    self.change_switch_texture(line_id, special == 45 || special == 60);
                }
            }
            55 | 64 | 65 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH) {
                    self.change_switch_texture(line_id, special == 64 || special == 65);
                }
            }
            5 | 36 | 38 | 82 | 83 | 84 | 98 | 119 | 128 | 129 | 37 | 56 | 58 | 59 | 92 | 93
            | 94 | 96 => {
                let kind = match special {
                    5 | 91 => FLOOR_RAISEFLOOR,
                    36 | 98 | 70 => FLOOR_TURBOLOWER,
                    38 | 82 => FLOOR_LOWERFLOORTOLOWEST,
                    83 => FLOOR_LOWERFLOOR,
                    84 | 37 => FLOOR_LOWERANDCHANGE,
                    119 | 128 => FLOOR_RAISEFLOORTONEAREST,
                    129 | 130 => FLOOR_RAISEFLOORTURBO,
                    56 | 94 => FLOOR_RAISEFLOORCRUSH,
                    58 | 92 => FLOOR_RAISEFLOOR24,
                    59 | 93 => FLOOR_RAISEFLOOR24ANDCHANGE,
                    _ => FLOOR_RAISEFLOOR,
                };
                self.ev_do_floor_tag(line_id, kind);
            }
            14 | 15 | 20 | 21 | 62 | 66 | 67 | 68 | 122 | 123 | 22 | 53 | 87 | 88 | 95 => {
                let kind = match special {
                    14 | 15 | 66 | 67 => PLAT_RAISEANDCHANGE,
                    20 | 68 | 95 => PLAT_RAISETONEARESTANDCHANGE,
                    21 | 62 | 88 | 22 => PLAT_DOWNWAITUPSTAY,
                    120..=123 => PLAT_BLAZEDWUS,
                    53 | 87 => PLAT_PERPETUALRAISE,
                    _ => PLAT_DOWNWAITUPSTAY,
                };
                let amount = if matches!(special, 14 | 66 | 67) {
                    32
                } else if matches!(special, 15) {
                    24
                } else {
                    0
                };
                if self.ev_do_plat_tag(line_id, kind, amount) {
                    self.change_switch_texture(line_id, matches!(special, 62 | 66 | 67 | 68 | 123));
                }
            }
            41 | 43 | 44 | 49 | 6 | 25 | 40 | 72 | 73 | 77 | 141 => {
                let kind = match special {
                    41 | 43 => CEIL_LOWERTOFLOOR,
                    49 | 73 => CEIL_CRUSHANDRAISE,
                    6 | 77 => CEIL_FASTCRUSHANDRAISE,
                    44 | 72 => CEIL_LOWERANDCRUSH,
                    40 => CEIL_RAISETOHIGHEST,
                    141 => CEIL_SILENTCRUSHANDRAISE,
                    _ => CEIL_RAISETOHIGHEST,
                };
                if self.ev_do_ceiling_tag(line_id, kind) {
                    self.change_switch_texture(line_id, special == 43);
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
            11 | 51 => {
                self.change_switch_texture(line_id, false);
                self.line_special_exit(special);
            }
            52 | 124 => {
                self.line_special_exit(special);
            }
            17 => {}
            54 | 89 => {
                self.stop_plats(tag);
            }
            57 | 74 => {
                self.stop_ceilings(tag);
            }
            7 => {
                if self.ev_build_stairs(line_id, false) {
                    self.change_switch_texture(line_id, false);
                }
            }
            8 => {
                self.ev_build_stairs(line_id, false);
            }
            9 => {
                if self.ev_do_donut(line_id) {
                    self.change_switch_texture(line_id, false);
                }
            }
            100 => {
                self.ev_build_stairs(line_id, true);
            }
            127 => {
                if self.ev_build_stairs(line_id, true) {
                    self.change_switch_texture(line_id, false);
                }
            }
            _ => {
                // Cross-only doors/triggers can still be used manually in many maps.
                if matches!(special, 2 | 3 | 4 | 16 | 86 | 108 | 110) {
                    let kind = if matches!(special, 3) {
                        DOOR_CLOSE
                    } else if special == 16 {
                        DOOR_CLOSE30THENOPEN
                    } else if special == 108 {
                        DOOR_BLAZERAISE
                    } else if special == 109 {
                        DOOR_BLAZEOPEN
                    } else if special == 110 {
                        DOOR_BLAZECLOSE
                    } else {
                        DOOR_OPEN
                    };
                    self.ev_do_door_tag(line_id, kind);
                }
            }
        }
        true
    }

    fn line_special_exit(&mut self, special: i16) {
        self.level_completed = true;
        self.secret_exit = special == 51 || special == 124;
    }
    fn stop_plats(&mut self, tag: i16) {
        for p in &mut self.plats {
            if p.tag == tag as i32 && !p.removed {
                p.removed = true;
            }
        }
    }
    fn stop_ceilings(&mut self, _tag: i16) {
        for c in &mut self.ceilings {
            if !c.removed {
                c.removed = true;
            }
        }
    }

    /// `P_CrossSpecialLine`.
    pub fn cross_special_line(&mut self, line_id: LineId, side: usize, thing: MobjId) {
        let (special, tag) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.special, line.tag)
        };
        let _ = side;
        let is_player = self.mobjs[thing.index()].player.is_some();
        let thing_type = self.mobjs[thing.index()].mobj_type;
        if !is_player {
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
        let _ = tag;
        match special {
            2 | 86 => {
                if self.ev_do_door_tag(line_id, DOOR_OPEN) {
                    self.clear_line_special(line_id);
                }
            }
            3 | 75 => {
                if self.ev_do_door_tag(line_id, DOOR_CLOSE) {
                    self.clear_line_special(line_id);
                }
            }
            4 | 90 => {
                if self.ev_do_door_tag(line_id, DOOR_NORMAL) {
                    self.clear_line_special(line_id);
                }
            }
            16 | 76 => {
                if self.ev_do_door_tag(line_id, DOOR_CLOSE30THENOPEN) {
                    self.clear_line_special(line_id);
                }
            }
            5 | 91 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR) {
                    self.clear_line_special(line_id);
                }
            }
            6 | 77 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_FASTCRUSHANDRAISE) {
                    self.clear_line_special(line_id);
                }
            }
            8 => {
                self.ev_build_stairs(line_id, false);
                self.clear_line_special(line_id);
            }
            100 => {
                self.ev_build_stairs(line_id, true);
                self.clear_line_special(line_id);
            }
            7 => {
                self.ev_do_donut(line_id);
                self.clear_line_special(line_id);
            }
            10 | 88 => {
                if self.ev_do_plat_tag(line_id, PLAT_DOWNWAITUPSTAY, 0) {
                    self.clear_line_special(line_id);
                }
            }
            12 | 80 => {
                self.ev_light_turn_on(line_id, 0);
                self.clear_line_special(line_id);
            }
            13 | 81 => {
                self.ev_light_turn_on(line_id, 255);
                self.clear_line_special(line_id);
            }
            17 => {
                self.clear_line_special(line_id);
            }
            19 | 83 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOOR) {
                    self.clear_line_special(line_id);
                }
            }
            22 | 95 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0) {
                    self.clear_line_special(line_id);
                }
            }
            25 | 73 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_CRUSHANDRAISE) {
                    self.clear_line_special(line_id);
                }
            }
            30 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR) {
                    self.clear_line_special(line_id);
                }
            }
            35 | 79 => {
                self.ev_light_turn_on(line_id, 35);
                self.clear_line_special(line_id);
            }
            36 | 98 => {
                if self.ev_do_floor_tag(line_id, FLOOR_TURBOLOWER) {
                    self.clear_line_special(line_id);
                }
            }
            37 | 84 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERANDCHANGE) {
                    self.clear_line_special(line_id);
                }
            }
            38 | 82 => {
                if self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST) {
                    self.clear_line_special(line_id);
                }
            }
            40 => {
                self.ev_do_ceiling_tag(line_id, CEIL_RAISETOHIGHEST);
                self.ev_do_floor_tag(line_id, FLOOR_LOWERFLOORTOLOWEST);
                self.clear_line_special(line_id);
            }
            44 | 72 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_LOWERANDCRUSH) {
                    self.clear_line_special(line_id);
                }
            }
            52 => {
                self.line_special_exit(special);
            }
            53 | 87 => {
                if self.ev_do_plat_tag(line_id, PLAT_PERPETUALRAISE, 0) {
                    self.clear_line_special(line_id);
                }
            }
            56 | 94 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORCRUSH) {
                    self.clear_line_special(line_id);
                }
            }
            58 | 92 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24) {
                    self.clear_line_special(line_id);
                }
            }
            59 | 93 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR24ANDCHANGE) {
                    self.clear_line_special(line_id);
                }
            }
            104 => {
                self.ev_turn_tag_lights_off(line_id);
                self.clear_line_special(line_id);
            }
            108 | 105 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZERAISE) {
                    self.clear_line_special(line_id);
                }
            }
            109 | 106 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZEOPEN) {
                    self.clear_line_special(line_id);
                }
            }
            110 | 107 => {
                if self.ev_do_door_tag(line_id, DOOR_BLAZECLOSE) {
                    self.clear_line_special(line_id);
                }
            }
            119 | 128 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTONEAREST) {
                    self.clear_line_special(line_id);
                }
            }
            120 | 121 => {
                if self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0) {
                    self.clear_line_special(line_id);
                }
            }
            122 | 123 => {
                if self.ev_do_plat_tag(line_id, PLAT_BLAZEDWUS, 0) {
                    self.clear_line_special(line_id);
                }
            }
            124 => {
                self.line_special_exit(special);
            }
            129 | 130 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOORTURBO) {
                    self.clear_line_special(line_id);
                }
            }
            141 => {
                if self.ev_do_ceiling_tag(line_id, CEIL_SILENTCRUSHANDRAISE) {
                    self.clear_line_special(line_id);
                }
            }
            39 | 97 | 125 | 126 => {
                self.ev_teleport(line_id, side, thing);
                if special != 97 && special != 126 {
                    self.clear_line_special(line_id);
                }
            }
            _ => {}
        }
    }

    fn clear_line_special(&mut self, line_id: LineId) {
        self.level.as_mut().unwrap().lines[line_id.index()].special = 0;
    }

    /// `P_ShootSpecialLine`.
    pub fn shoot_special_line(&mut self, line_id: LineId) {
        let (special, tag) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.special, line.tag)
        };
        let _ = tag;
        match special {
            24 => {
                if self.ev_do_floor_tag(line_id, FLOOR_RAISEFLOOR) {
                    self.change_switch_texture(line_id, false);
                }
            }
            46 => {
                if self.ev_do_door_tag(line_id, DOOR_OPEN) {
                    self.change_switch_texture(line_id, true);
                }
            }
            47 => {
                if self.ev_do_plat_tag(line_id, PLAT_RAISETONEARESTANDCHANGE, 0) {
                    self.change_switch_texture(line_id, false);
                }
            }
            _ => {}
        }
    }

    fn ev_teleport(&mut self, line_id: LineId, side: usize, thing: MobjId) {
        if self.mobjs[thing.index()].flags & doom_core::info::MF_MISSILE != 0 || side == 1 {
            return;
        }
        let tag = self.level.as_ref().unwrap().lines[line_id.index()].tag;
        let mut target = None;
        for (idx, m) in self.mobjs.iter().enumerate() {
            if m.removed || m.mobj_type != MT_TELEPORTMAN {
                continue;
            }
            let ss = m.subsector;
            let sector = self.level.as_ref().unwrap().subsectors[ss.index()].sector;
            if self.level.as_ref().unwrap().sectors[sector.index()].tag == tag {
                target = Some((MobjId(idx), m.x, m.y, m.angle));
                break;
            }
        }
        let Some((_tid, tx, ty, ta)) = target else {
            return;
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
            m.angle = ta;
            m.momx = 0;
            m.momy = 0;
            m.momz = 0;
            m.z
        };
        if let Ok(fog) = self.spawn_mobj(ox, oy, oz, MT_TFOG) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
        }
        let fine = (ta >> doom_core::tables::ANGLETOFINESHIFT) as usize;
        let dx = fixed_mul(20 * FRACUNIT, crate::maputl::fine_angle_cos(fine));
        let dy = fixed_mul(20 * FRACUNIT, crate::maputl::fine_angle_sin(fine));
        if let Ok(fog) = self.spawn_mobj(tx.wrapping_add(dx), ty.wrapping_add(dy), tz, MT_TFOG) {
            self.start_sound(Some(SoundOrigin::Mobj(fog)), SFX_TELEPT);
        }
        if let Some(pi) = self.mobjs[thing.index()].player {
            let vh = self.players[pi].view_height;
            self.players[pi].view_z = tz.wrapping_add(vh);
            self.mobjs[thing.index()].reactiontime = 18;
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
            5 | 7 | 16 | 4 | 11 => {
                let iron = self.players[pi].powers[3] != 0;
                let damage = match special {
                    5 => 10,
                    7 => 5,
                    16 | 4 => 20,
                    11 => 20,
                    _ => 0,
                };
                if special == 11 {
                    self.players[pi].cheats &= !CF_GODMODE;
                }
                let apply = if special == 4 {
                    !iron || self.rng.p_random() < 5
                } else {
                    !iron || special == 11
                };
                if apply && self.leveltime & 0x1f == 0 {
                    self.damage_mobj(mo_id, None, None, damage);
                }
                if special == 11 && self.players[pi].health <= 10 {
                    self.level_completed = true;
                }
            }
            9 => {
                self.players[pi].secret_count += 1;
                self.level.as_mut().unwrap().sectors[sector.index()].special = 0;
            }
            _ => {}
        }
    }

    /// `P_UpdateSpecials` (buttons; height movement is in thinkers).
    pub fn update_specials(&mut self) {
        let mut sounds = Vec::new();
        for button in &mut self.buttons {
            if button.timer <= 0 {
                continue;
            }
            button.timer -= 1;
            if button.timer == 0 {
                let line = &self.level.as_ref().unwrap().lines[button.line.index()];
                let side_idx = match usize::try_from(line.side_num[0]) {
                    Ok(i) => i,
                    Err(_) => continue,
                };
                let front_sector = line.front_sector;
                let side = &mut self.level.as_mut().unwrap().sides[side_idx];
                match button.where_ {
                    0 => side.top_texture = button.btexture,
                    1 => side.mid_texture = button.btexture,
                    _ => side.bottom_texture = button.btexture,
                }
                sounds.push(front_sector);
            }
        }
        for front_sector in sounds {
            self.start_sound(front_sector.map(SoundOrigin::Sector), SFX_SWTCHN);
        }
        self.buttons.retain(|b| b.timer > 0);
    }

    /// `P_RespawnSpecials` (deathmatch altdeath item respawn).
    pub fn respawn_specials(&mut self) {
        if self.deathmatch != 2 || self.ique_head == self.ique_tail {
            return;
        }
        if self.leveltime - self.ique[self.ique_tail].map(|(_, t)| t).unwrap_or(0) < 30 * 35 {
            return;
        }
        let Some((thing, _)) = self.ique[self.ique_tail].take() else {
            return;
        };
        let x = Fixed::from(thing.x) << FRACBITS;
        let y = Fixed::from(thing.y) << FRACBITS;
        if let Some(idx) =
            (0..NUMMOBJTYPES).find(|&i| MOBJ_INFO[i].doomed_num == i32::from(thing.thing_type))
        {
            let z = if MOBJ_INFO[idx].flags & doom_core::info::MF_SPAWNCEILING != 0 {
                crate::game::ONCEILINGZ
            } else {
                crate::game::ONFLOORZ
            };
            if let Ok(mo) = self.spawn_mobj(x, y, z, idx) {
                let turns = i32::from(thing.angle) / 45;
                self.mobjs[mo.index()].angle = doom_core::angle::ANG45.wrapping_mul(turns as u32);
                self.start_sound(Some(SoundOrigin::Mobj(mo)), SFX_ITMBK);
            }
        }
        self.ique_tail = (self.ique_tail + 1) & (crate::game::ITEM_QUEUE_SIZE - 1);
    }
}
