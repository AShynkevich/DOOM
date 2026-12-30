// SPDX-License-Identifier: GPL-2.0-only

//! Collision and momentum movement (`p_map.c`, `p_mobj.c` XY/Z movement,
//! `p_maputl.c` block/path traversal).

use doom_core::angle::ANG180;
use doom_core::bbox::{BOXBOTTOM, BOXLEFT, BOXRIGHT, BOXTOP};
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_div, fixed_mul};
use doom_core::info::{
    MF_CORPSE, MF_DROPOFF, MF_FLOAT, MF_MISSILE, MF_NOCLIP, MF_NOGRAVITY, MF_PICKUP, MF_SHOOTABLE,
    MF_SKULLFLY, MF_SOLID, MF_SPECIAL, MF_TELEPORT, MT_BRUISER, MT_KNIGHT, MT_PLAYER,
};
use doom_core::sounds::SFX_OOF;
use doom_core::tables::ANGLETOFINESHIFT;

use crate::game::{CF_NOMOMENTUM, FLOATSPEED, GRAVITY, GameState, MAXMOVE};
use crate::ids::{LineId, MobjId};
use crate::level::{
    MAPBLOCKSHIFT, MAPBLOCKSIZE, MAXRADIUS, ML_BLOCKING, ML_BLOCKMONSTERS, ML_TWOSIDED, SlopeType,
};
use crate::maputl::{
    DivLine, Intercept, InterceptKind, aprox_distance, box_on_line_side, fine_angle_cos,
    fine_angle_sin, intercept_vector, line_opening, make_divline, point_on_divline_side,
    point_on_side, point_to_angle2,
};
use crate::sound::SoundOrigin;

pub const PT_ADDLINES: u32 = 1;
pub const PT_ADDTHINGS: u32 = 2;
pub const PT_EARLYOUT: u32 = 4;

const MAPBTOFRAC: u32 = MAPBLOCKSHIFT - FRACBITS;
const STOPSPEED: Fixed = 0x1000;
const FRICTION: Fixed = 0xe800;
const MAX_STEP_UP: Fixed = 24 * FRACUNIT;

impl GameState {
    /// `P_CheckPosition`.
    pub fn check_position(&mut self, thing: MobjId, x: Fixed, y: Fixed) -> bool {
        let (radius, flags) = {
            let mo = &self.mobjs[thing.index()];
            (mo.radius, mo.flags)
        };
        self.tm_thing = Some(thing);
        self.tm_flags = flags;
        self.tmx = x;
        self.tmy = y;
        self.tm_bbox = [
            y.wrapping_add(radius),
            y.wrapping_sub(radius),
            x.wrapping_sub(radius),
            x.wrapping_add(radius),
        ];

        let new_subsec = self
            .level
            .as_ref()
            .expect("level exists")
            .point_in_subsector(x, y);
        let sector_id = self.level.as_ref().unwrap().subsectors[new_subsec.index()].sector;
        let (floor_z, ceiling_z) = {
            let sector = &self.level.as_ref().unwrap().sectors[sector_id.index()];
            (sector.floor_height, sector.ceiling_height)
        };
        self.ceiling_line = None;
        self.tm_floor_z = floor_z;
        self.tm_dropoff_z = floor_z;
        self.tm_ceiling_z = ceiling_z;
        self.valid_count = self.valid_count.wrapping_add(1);
        self.special_hits.clear();

        if self.tm_flags & MF_NOCLIP != 0 {
            return true;
        }

        let (origin_x, origin_y, bmap_w, bmap_h) = {
            let bm = &self.level.as_ref().unwrap().blockmap;
            (bm.origin_x, bm.origin_y, bm.width as i32, bm.height as i32)
        };
        let xl = self.tm_bbox[BOXLEFT]
            .wrapping_sub(origin_x)
            .wrapping_sub(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let xh = self.tm_bbox[BOXRIGHT]
            .wrapping_sub(origin_x)
            .wrapping_add(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let yl = self.tm_bbox[BOXBOTTOM]
            .wrapping_sub(origin_y)
            .wrapping_sub(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let yh = self.tm_bbox[BOXTOP]
            .wrapping_sub(origin_y)
            .wrapping_add(MAXRADIUS)
            >> MAPBLOCKSHIFT;

        for bx in xl..=xh {
            for by in yl..=yh {
                if bx < 0 || by < 0 || bx >= bmap_w || by >= bmap_h {
                    continue;
                }
                let block = by as usize * bmap_w as usize + bx as usize;
                let ids = self.level.as_ref().unwrap().blockmap.block_links[block].clone();
                for other in ids {
                    if self.mobjs[other.index()].removed {
                        continue;
                    }
                    if !self.check_thing(other) {
                        return false;
                    }
                }
            }
        }

        let xl = self.tm_bbox[BOXLEFT].wrapping_sub(origin_x) >> MAPBLOCKSHIFT;
        let xh = self.tm_bbox[BOXRIGHT].wrapping_sub(origin_x) >> MAPBLOCKSHIFT;
        let yl = self.tm_bbox[BOXBOTTOM].wrapping_sub(origin_y) >> MAPBLOCKSHIFT;
        let yh = self.tm_bbox[BOXTOP].wrapping_sub(origin_y) >> MAPBLOCKSHIFT;

        for bx in xl..=xh {
            for by in yl..=yh {
                if bx < 0 || by < 0 || bx >= bmap_w || by >= bmap_h {
                    continue;
                }
                let line_indices: Vec<i16> = self
                    .level
                    .as_ref()
                    .unwrap()
                    .blockmap
                    .block_lines(bx, by)
                    .map(<[i16]>::to_vec)
                    .unwrap_or_default();
                for raw in line_indices {
                    if raw < 0 {
                        continue;
                    }
                    let line_id = LineId(raw as usize);
                    if line_id.index() >= self.level.as_ref().unwrap().lines.len() {
                        continue;
                    }
                    if self.level.as_ref().unwrap().lines[line_id.index()].valid_count
                        == self.valid_count
                    {
                        continue;
                    }
                    self.level.as_mut().unwrap().lines[line_id.index()].valid_count =
                        self.valid_count;
                    if !self.check_line(line_id) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// `PIT_CheckLine`.
    fn check_line(&mut self, line_id: LineId) -> bool {
        let (line_bbox, back_none, line_flags, special) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (
                line.bbox,
                line.back_sector.is_none(),
                line.flags,
                line.special,
            )
        };
        if self.tm_bbox[BOXRIGHT] <= line_bbox[BOXLEFT]
            || self.tm_bbox[BOXLEFT] >= line_bbox[BOXRIGHT]
            || self.tm_bbox[BOXTOP] <= line_bbox[BOXBOTTOM]
            || self.tm_bbox[BOXBOTTOM] >= line_bbox[BOXTOP]
        {
            return true;
        }
        let level = self.level.as_ref().unwrap();
        if box_on_line_side(level, &self.tm_bbox, line_id) != -1 {
            return true;
        }
        if back_none {
            return false;
        }
        if self.tm_flags & MF_MISSILE == 0 {
            if line_flags & ML_BLOCKING != 0 {
                return false;
            }
            let tm_is_player = self
                .tm_thing
                .and_then(|id| self.mobjs[id.index()].player)
                .is_some();
            if !tm_is_player && line_flags & ML_BLOCKMONSTERS != 0 {
                return false;
            }
        }
        let opening = line_opening(self.level.as_ref().unwrap(), line_id);
        if opening.open_top < self.tm_ceiling_z {
            self.tm_ceiling_z = opening.open_top;
            self.ceiling_line = Some(line_id);
        }
        if opening.open_bottom > self.tm_floor_z {
            self.tm_floor_z = opening.open_bottom;
        }
        if opening.low_floor < self.tm_dropoff_z {
            self.tm_dropoff_z = opening.low_floor;
        }
        if special != 0 {
            self.special_hits.push(line_id);
        }
        true
    }

    /// `PIT_CheckThing`.
    fn check_thing(&mut self, thing_id: MobjId) -> bool {
        let tm_thing = self.tm_thing.expect("tmthing set");
        if thing_id == tm_thing {
            return true;
        }
        let (
            thing_flags,
            thing_x,
            thing_y,
            thing_radius,
            thing_z,
            thing_height,
            thing_type,
            thing_removed,
        ) = {
            let thing = &self.mobjs[thing_id.index()];
            (
                thing.flags,
                thing.x,
                thing.y,
                thing.radius,
                thing.z,
                thing.height,
                thing.mobj_type,
                thing.removed,
            )
        };
        if thing_removed || thing_flags & (MF_SOLID | MF_SPECIAL | MF_SHOOTABLE) == 0 {
            return true;
        }
        let tm_radius = self.mobjs[tm_thing.index()].radius;
        let blockdist = thing_radius.wrapping_add(tm_radius);
        if thing_x.wrapping_sub(self.tmx).wrapping_abs() >= blockdist
            || thing_y.wrapping_sub(self.tmy).wrapping_abs() >= blockdist
        {
            return true;
        }

        if self.tm_flags & MF_SKULLFLY != 0 {
            let damage =
                ((self.rng.p_random() % 8) + 1) * self.mobjs[tm_thing.index()].info().damage;
            self.damage_mobj(thing_id, Some(tm_thing), Some(tm_thing), damage);
            let spawn_state = self.mobjs[tm_thing.index()].info().spawn_state;
            {
                let mo = &mut self.mobjs[tm_thing.index()];
                mo.flags &= !MF_SKULLFLY;
                mo.momx = 0;
                mo.momy = 0;
                mo.momz = 0;
            }
            let _ = self.set_mobj_state(tm_thing, spawn_state);
            return false;
        }

        if self.tm_flags & MF_MISSILE != 0 {
            let (tm_z, tm_height, tm_target) = {
                let mo = &self.mobjs[tm_thing.index()];
                (mo.z, mo.height, mo.target)
            };
            if tm_z > thing_z.wrapping_add(thing_height) {
                return true;
            }
            if tm_z.wrapping_add(tm_height) < thing_z {
                return true;
            }
            if let Some(target_id) = tm_target {
                let target = &self.mobjs[target_id.index()];
                let target_type = target.mobj_type;
                let same_species = target_type == thing_type
                    || (target_type == MT_KNIGHT && thing_type == MT_BRUISER)
                    || (target_type == MT_BRUISER && thing_type == MT_KNIGHT);
                if same_species {
                    if thing_id == target_id {
                        return true;
                    }
                    if thing_type != MT_PLAYER {
                        return false;
                    }
                }
            }
            if thing_flags & MF_SHOOTABLE == 0 {
                return thing_flags & MF_SOLID == 0;
            }
            let damage =
                ((self.rng.p_random() % 8) + 1) * self.mobjs[tm_thing.index()].info().damage;
            self.damage_mobj(thing_id, Some(tm_thing), tm_target, damage);
            return false;
        }

        if thing_flags & MF_SPECIAL != 0 {
            let solid = thing_flags & MF_SOLID;
            if self.tm_flags & MF_PICKUP != 0 {
                self.touch_special_thing(thing_id, tm_thing);
            }
            return solid == 0;
        }
        thing_flags & MF_SOLID == 0
    }

    /// `P_TryMove`.
    pub fn try_move(&mut self, thing: MobjId, x: Fixed, y: Fixed) -> bool {
        self.float_ok = false;
        if !self.check_position(thing, x, y) {
            return false;
        }
        let (flags, height, z) = {
            let mo = &self.mobjs[thing.index()];
            (mo.flags, mo.height, mo.z)
        };
        if flags & MF_NOCLIP == 0 {
            if self.tm_ceiling_z.wrapping_sub(self.tm_floor_z) < height {
                return false;
            }
            self.float_ok = true;
            if flags & MF_TELEPORT == 0 && self.tm_ceiling_z.wrapping_sub(z) < height {
                return false;
            }
            if flags & MF_TELEPORT == 0 && self.tm_floor_z.wrapping_sub(z) > MAX_STEP_UP {
                return false;
            }
            if flags & (MF_DROPOFF | MF_FLOAT) == 0
                && self.tm_floor_z.wrapping_sub(self.tm_dropoff_z) > MAX_STEP_UP
            {
                return false;
            }
        }

        self.unlink_thing(thing);
        let old_x = self.mobjs[thing.index()].x;
        let old_y = self.mobjs[thing.index()].y;
        {
            let mo = &mut self.mobjs[thing.index()];
            mo.floorz = self.tm_floor_z;
            mo.ceilingz = self.tm_ceiling_z;
            mo.x = x;
            mo.y = y;
        }
        self.link_thing(thing);

        if flags & (MF_TELEPORT | MF_NOCLIP) == 0 {
            let hits = self.special_hits.clone();
            for line_id in hits.iter().rev() {
                let (side, old_side, special) = {
                    let level = self.level.as_ref().unwrap();
                    (
                        point_on_side(level, x, y, *line_id),
                        point_on_side(level, old_x, old_y, *line_id),
                        level.lines[line_id.index()].special,
                    )
                };
                if side != old_side && special != 0 {
                    self.cross_special_line(*line_id, old_side, thing);
                }
            }
        }
        true
    }

    /// `P_TeleportMove`: move without line clipping, stomping shootable
    /// things occupying the destination.
    pub fn teleport_move(&mut self, thing: MobjId, x: Fixed, y: Fixed) -> bool {
        let Some(level) = self.level.as_ref() else {
            return false;
        };
        let (radius, flags) = {
            let m = &self.mobjs[thing.index()];
            (m.radius, m.flags)
        };
        let new_subsec = level.point_in_subsector(x, y);
        let sector = level.subsectors[new_subsec.index()].sector;
        let (floor, ceil) = {
            let s = &level.sectors[sector.index()];
            (s.floor_height, s.ceiling_height)
        };
        let (origin_x, origin_y, bmap_w, bmap_h) = {
            let bm = &level.blockmap;
            (bm.origin_x, bm.origin_y, bm.width as i32, bm.height as i32)
        };
        self.tm_thing = Some(thing);
        self.tm_flags = flags;
        self.tmx = x;
        self.tmy = y;
        self.tm_bbox = [
            y.wrapping_add(radius),
            y.wrapping_sub(radius),
            x.wrapping_sub(radius),
            x.wrapping_add(radius),
        ];
        self.ceiling_line = None;
        self.tm_floor_z = floor;
        self.tm_dropoff_z = floor;
        self.tm_ceiling_z = ceil;
        self.valid_count = self.valid_count.wrapping_add(1);
        self.special_hits.clear();

        let xl = self.tm_bbox[BOXLEFT]
            .wrapping_sub(origin_x)
            .wrapping_sub(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let xh = self.tm_bbox[BOXRIGHT]
            .wrapping_sub(origin_x)
            .wrapping_add(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let yl = self.tm_bbox[BOXBOTTOM]
            .wrapping_sub(origin_y)
            .wrapping_sub(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        let yh = self.tm_bbox[BOXTOP]
            .wrapping_sub(origin_y)
            .wrapping_add(MAXRADIUS)
            >> MAPBLOCKSHIFT;
        for bx in xl..=xh {
            for by in yl..=yh {
                if bx < 0 || by < 0 || bx >= bmap_w || by >= bmap_h {
                    continue;
                }
                let block = by as usize * bmap_w as usize + bx as usize;
                let ids = self.level.as_ref().unwrap().blockmap.block_links[block].clone();
                for id in ids {
                    if !self.stomp_thing(thing, id, x, y) {
                        return false;
                    }
                }
            }
        }
        self.unlink_thing(thing);
        {
            let m = &mut self.mobjs[thing.index()];
            m.floorz = floor;
            m.ceilingz = ceil;
            m.x = x;
            m.y = y;
        }
        self.link_thing(thing);
        true
    }

    /// `PIT_StompThing`.
    fn stomp_thing(&mut self, tm_thing: MobjId, thing_id: MobjId, x: Fixed, y: Fixed) -> bool {
        let (thing_flags, thing_x, thing_y, thing_radius, thing_removed) = {
            let t = &self.mobjs[thing_id.index()];
            (t.flags, t.x, t.y, t.radius, t.removed)
        };
        if thing_removed || thing_flags & MF_SHOOTABLE == 0 {
            return true;
        }
        let tm_radius = self.mobjs[tm_thing.index()].radius;
        let blockdist = thing_radius.wrapping_add(tm_radius);
        if thing_x.wrapping_sub(x).wrapping_abs() >= blockdist
            || thing_y.wrapping_sub(y).wrapping_abs() >= blockdist
        {
            return true;
        }
        if thing_id == tm_thing {
            return true;
        }
        if self.mobjs[tm_thing.index()].player.is_none() && self.gamemap != 30 {
            return false;
        }
        self.damage_mobj(thing_id, Some(tm_thing), Some(tm_thing), 10000);
        true
    }

    /// `P_PathTraverse` collection step. Returns false if `PT_EARLYOUT`
    /// stopped the trace at a solid line.
    pub fn path_traverse(
        &mut self,
        mut x1: Fixed,
        mut y1: Fixed,
        x2: Fixed,
        y2: Fixed,
        flags: u32,
    ) -> bool {
        self.early_out = flags & PT_EARLYOUT != 0;
        self.valid_count = self.valid_count.wrapping_add(1);
        self.intercepts.clear();

        let (origin_x, origin_y) = {
            let bm = &self.level.as_ref().unwrap().blockmap;
            (bm.origin_x, bm.origin_y)
        };
        if x1.wrapping_sub(origin_x) & (MAPBLOCKSIZE - 1) == 0 {
            x1 = x1.wrapping_add(FRACUNIT);
        }
        if y1.wrapping_sub(origin_y) & (MAPBLOCKSIZE - 1) == 0 {
            y1 = y1.wrapping_add(FRACUNIT);
        }
        self.trace = DivLine {
            x: x1,
            y: y1,
            dx: x2.wrapping_sub(x1),
            dy: y2.wrapping_sub(y1),
        };
        let x1 = x1.wrapping_sub(origin_x);
        let y1 = y1.wrapping_sub(origin_y);
        let x2 = x2.wrapping_sub(origin_x);
        let y2 = y2.wrapping_sub(origin_y);
        let xt1 = x1 >> MAPBLOCKSHIFT;
        let yt1 = y1 >> MAPBLOCKSHIFT;
        let xt2 = x2 >> MAPBLOCKSHIFT;
        let yt2 = y2 >> MAPBLOCKSHIFT;

        let (mapxstep, partial, ystep) = if xt2 > xt1 {
            (
                1,
                FRACUNIT.wrapping_sub((x1 >> MAPBTOFRAC) & (FRACUNIT - 1)),
                fixed_div(y2.wrapping_sub(y1), x2.wrapping_sub(x1).wrapping_abs()),
            )
        } else if xt2 < xt1 {
            (
                -1,
                (x1 >> MAPBTOFRAC) & (FRACUNIT - 1),
                fixed_div(y2.wrapping_sub(y1), x2.wrapping_sub(x1).wrapping_abs()),
            )
        } else {
            (0, FRACUNIT, 256 * FRACUNIT)
        };
        let mut yintercept = (y1 >> MAPBTOFRAC).wrapping_add(fixed_mul(partial, ystep));

        let (mapystep, partial, xstep) = if yt2 > yt1 {
            (
                1,
                FRACUNIT.wrapping_sub((y1 >> MAPBTOFRAC) & (FRACUNIT - 1)),
                fixed_div(x2.wrapping_sub(x1), y2.wrapping_sub(y1).wrapping_abs()),
            )
        } else if yt2 < yt1 {
            (
                -1,
                (y1 >> MAPBTOFRAC) & (FRACUNIT - 1),
                fixed_div(x2.wrapping_sub(x1), y2.wrapping_sub(y1).wrapping_abs()),
            )
        } else {
            (0, FRACUNIT, 256 * FRACUNIT)
        };
        let mut xintercept = (x1 >> MAPBTOFRAC).wrapping_add(fixed_mul(partial, xstep));

        let mut mapx = xt1;
        let mut mapy = yt1;
        for _ in 0..64 {
            if flags & PT_ADDLINES != 0 && !self.add_line_intercepts(mapx, mapy) {
                return false;
            }
            if flags & PT_ADDTHINGS != 0 {
                self.add_thing_intercepts(mapx, mapy);
            }
            if mapx == xt2 && mapy == yt2 {
                break;
            }
            if (yintercept >> FRACBITS) == mapy {
                yintercept = yintercept.wrapping_add(ystep);
                mapx += mapxstep;
            } else if (xintercept >> FRACBITS) == mapx {
                xintercept = xintercept.wrapping_add(xstep);
                mapy += mapystep;
            }
        }
        self.intercepts.sort_by_key(|intercept| intercept.frac);
        self.intercepts
            .retain(|intercept| intercept.frac <= FRACUNIT);
        true
    }

    fn add_line_intercepts(&mut self, mapx: i32, mapy: i32) -> bool {
        let line_entries: Vec<i16> = self
            .level
            .as_ref()
            .unwrap()
            .blockmap
            .block_lines(mapx, mapy)
            .map(<[i16]>::to_vec)
            .unwrap_or_default();
        let trace = self.trace;
        let large = trace.dx > 16 * FRACUNIT
            || trace.dx < -16 * FRACUNIT
            || trace.dy > 16 * FRACUNIT
            || trace.dy < -16 * FRACUNIT;
        for raw in line_entries {
            if raw < 0 {
                continue;
            }
            let line_id = LineId(raw as usize);
            let Some(line) = self.level.as_ref().unwrap().lines.get(line_id.index()) else {
                continue;
            };
            if line.valid_count == self.valid_count {
                continue;
            }
            self.level.as_mut().unwrap().lines[line_id.index()].valid_count = self.valid_count;
            let (s1, s2, back_is_none) = {
                let level = self.level.as_ref().unwrap();
                let line = &level.lines[line_id.index()];
                let v1 = level.vertices[line.v1.index()];
                let v2 = level.vertices[line.v2.index()];
                let (s1, s2) = if large {
                    (
                        point_on_divline_side(v1.x, v1.y, &trace),
                        point_on_divline_side(v2.x, v2.y, &trace),
                    )
                } else {
                    (
                        point_on_side(level, trace.x, trace.y, line_id),
                        point_on_side(
                            level,
                            trace.x.wrapping_add(trace.dx),
                            trace.y.wrapping_add(trace.dy),
                            line_id,
                        ),
                    )
                };
                (s1, s2, line.back_sector.is_none())
            };
            if s1 == s2 {
                continue;
            }
            let dl = make_divline(self.level.as_ref().unwrap(), line_id);
            let frac = intercept_vector(&trace, &dl);
            if frac < 0 {
                continue;
            }
            if self.early_out && frac < FRACUNIT && back_is_none {
                return false;
            }
            self.intercepts.push(Intercept {
                frac,
                kind: InterceptKind::Line(line_id),
            });
        }
        true
    }

    fn add_thing_intercepts(&mut self, mapx: i32, mapy: i32) {
        let Some((width, height)) = self
            .level
            .as_ref()
            .map(|l| (l.blockmap.width as i32, l.blockmap.height as i32))
        else {
            return;
        };
        if mapx < 0 || mapy < 0 || mapx >= width || mapy >= height {
            return;
        }
        let block = mapy as usize * width as usize + mapx as usize;
        let ids = self.level.as_ref().unwrap().blockmap.block_links[block].clone();
        let trace = self.trace;
        let trace_positive = (trace.dx ^ trace.dy) > 0;
        for id in ids {
            let thing = &self.mobjs[id.index()];
            if thing.removed {
                continue;
            }
            let (x, y, radius) = (thing.x, thing.y, thing.radius);
            let (x1, y1, x2, y2) = if trace_positive {
                (
                    x.wrapping_sub(radius),
                    y.wrapping_add(radius),
                    x.wrapping_add(radius),
                    y.wrapping_sub(radius),
                )
            } else {
                (
                    x.wrapping_sub(radius),
                    y.wrapping_sub(radius),
                    x.wrapping_add(radius),
                    y.wrapping_add(radius),
                )
            };
            let s1 = point_on_divline_side(x1, y1, &trace);
            let s2 = point_on_divline_side(x2, y2, &trace);
            if s1 == s2 {
                continue;
            }
            let dl = DivLine {
                x: x1,
                y: y1,
                dx: x2.wrapping_sub(x1),
                dy: y2.wrapping_sub(y1),
            };
            let frac = intercept_vector(&trace, &dl);
            if frac < 0 {
                continue;
            }
            self.intercepts.push(Intercept {
                frac,
                kind: InterceptKind::Thing(id),
            });
        }
    }

    /// `P_SlideMove`.
    pub fn slide_move(&mut self, thing: MobjId) {
        self.slide_mo = Some(thing);
        let mut hitcount = 0i32;
        loop {
            hitcount += 1;
            if hitcount == 3 {
                self.stairstep(thing);
                return;
            }
            let (x, y, radius, momx, momy) = {
                let mo = &self.mobjs[thing.index()];
                (mo.x, mo.y, mo.radius, mo.momx, mo.momy)
            };
            let (leadx, trailx) = if momx > 0 {
                (x.wrapping_add(radius), x.wrapping_sub(radius))
            } else {
                (x.wrapping_sub(radius), x.wrapping_add(radius))
            };
            let (leady, traily) = if momy > 0 {
                (y.wrapping_add(radius), y.wrapping_sub(radius))
            } else {
                (y.wrapping_sub(radius), y.wrapping_add(radius))
            };
            self.best_slide_frac = FRACUNIT + 1;
            let traces = [
                (
                    leadx,
                    leady,
                    leadx.wrapping_add(momx),
                    leady.wrapping_add(momy),
                ),
                (
                    trailx,
                    leady,
                    trailx.wrapping_add(momx),
                    leady.wrapping_add(momy),
                ),
                (
                    leadx,
                    traily,
                    leadx.wrapping_add(momx),
                    traily.wrapping_add(momy),
                ),
            ];
            for (x1, y1, x2, y2) in traces {
                self.path_traverse(x1, y1, x2, y2, PT_ADDLINES);
                self.slide_traverse(thing);
            }

            if self.best_slide_frac == FRACUNIT + 1 {
                self.stairstep(thing);
                return;
            }
            self.best_slide_frac = self.best_slide_frac.wrapping_sub(0x800);
            if self.best_slide_frac > 0 {
                let newx = fixed_mul(momx, self.best_slide_frac);
                let newy = fixed_mul(momy, self.best_slide_frac);
                let (mx, my) = {
                    let mo = &self.mobjs[thing.index()];
                    (mo.x, mo.y)
                };
                if !self.try_move(thing, mx.wrapping_add(newx), my.wrapping_add(newy)) {
                    self.stairstep(thing);
                    return;
                }
            }
            self.best_slide_frac = FRACUNIT.wrapping_sub(self.best_slide_frac.wrapping_add(0x800));
            if self.best_slide_frac > FRACUNIT {
                self.best_slide_frac = FRACUNIT;
            }
            if self.best_slide_frac <= 0 {
                return;
            }
            self.tmxmove = fixed_mul(momx, self.best_slide_frac);
            self.tmymove = fixed_mul(momy, self.best_slide_frac);
            if let Some(line_id) = self.best_slide_line {
                self.hit_slide_line(line_id);
            }
            let (tx, ty) = (self.tmxmove, self.tmymove);
            {
                let mo = &mut self.mobjs[thing.index()];
                mo.momx = tx;
                mo.momy = ty;
            }
            let (mx, my) = {
                let mo = &self.mobjs[thing.index()];
                (mo.x, mo.y)
            };
            if self.try_move(thing, mx.wrapping_add(tx), my.wrapping_add(ty)) {
                return;
            }
        }
    }

    fn stairstep(&mut self, thing: MobjId) {
        let (x, y, momx, momy) = {
            let mo = &self.mobjs[thing.index()];
            (mo.x, mo.y, mo.momx, mo.momy)
        };
        if !self.try_move(thing, x, y.wrapping_add(momy)) {
            let _ = self.try_move(thing, x.wrapping_add(momx), y);
        }
    }

    fn slide_traverse(&mut self, slide_mo: MobjId) {
        let intercepts = self.intercepts.clone();
        let (mo_x, mo_y, mo_height, mo_z) = {
            let mo = &self.mobjs[slide_mo.index()];
            (mo.x, mo.y, mo.height, mo.z)
        };
        for intercept in intercepts {
            let InterceptKind::Line(line_id) = intercept.kind else {
                continue;
            };
            let (twosided, side) = {
                let level = self.level.as_ref().unwrap();
                (
                    level.lines[line_id.index()].flags & ML_TWOSIDED != 0,
                    point_on_side(level, mo_x, mo_y, line_id),
                )
            };
            let blocking = if !twosided {
                if side != 0 {
                    continue;
                }
                true
            } else {
                let opening = line_opening(self.level.as_ref().unwrap(), line_id);
                opening.open_range < mo_height
                    || opening.open_top.wrapping_sub(mo_z) < mo_height
                    || opening.open_bottom.wrapping_sub(mo_z) > MAX_STEP_UP
            };
            if blocking {
                if intercept.frac < self.best_slide_frac {
                    self.second_slide_frac = self.best_slide_frac;
                    self.second_slide_line = self.best_slide_line;
                    self.best_slide_frac = intercept.frac;
                    self.best_slide_line = Some(line_id);
                }
                break;
            }
        }
    }

    fn hit_slide_line(&mut self, line_id: LineId) {
        let (slope_type, dx, dy) = {
            let line = &self.level.as_ref().unwrap().lines[line_id.index()];
            (line.slope_type, line.dx, line.dy)
        };
        if slope_type == SlopeType::Horizontal {
            self.tmymove = 0;
            return;
        }
        if slope_type == SlopeType::Vertical {
            self.tmxmove = 0;
            return;
        }
        let mo = self.slide_mo.expect("slidemo");
        let (mx, my) = {
            let mo = &self.mobjs[mo.index()];
            (mo.x, mo.y)
        };
        let side = point_on_side(self.level.as_ref().unwrap(), mx, my, line_id);
        let mut lineangle = point_to_angle2(0, 0, dx, dy);
        if side == 1 {
            lineangle = lineangle.wrapping_add(ANG180);
        }
        let moveangle = point_to_angle2(0, 0, self.tmxmove, self.tmymove);
        let mut deltaangle = moveangle.wrapping_sub(lineangle);
        if deltaangle > ANG180 {
            deltaangle = deltaangle.wrapping_add(ANG180);
        }
        let lineangle = (lineangle >> ANGLETOFINESHIFT) as usize;
        let deltaangle = (deltaangle >> ANGLETOFINESHIFT) as usize;
        let movelen = aprox_distance(self.tmxmove, self.tmymove);
        let newlen = fixed_mul(movelen, fine_angle_cos(deltaangle));
        self.tmxmove = fixed_mul(newlen, fine_angle_cos(lineangle));
        self.tmymove = fixed_mul(newlen, fine_angle_sin(lineangle));
    }

    /// `P_XYMovement`.
    pub fn xy_movement(&mut self, thing: MobjId) {
        let (mut flags, mut momx, mut momy) = {
            let mo = &self.mobjs[thing.index()];
            (mo.flags, mo.momx, mo.momy)
        };
        if momx == 0 && momy == 0 {
            if flags & MF_SKULLFLY != 0 {
                flags &= !MF_SKULLFLY;
                let spawn_state = self.mobjs[thing.index()].info().spawn_state;
                {
                    let mo = &mut self.mobjs[thing.index()];
                    mo.flags = flags;
                    mo.momx = 0;
                    mo.momy = 0;
                    mo.momz = 0;
                }
                let _ = self.set_mobj_state(thing, spawn_state);
            }
            return;
        }
        momx = momx.clamp(-MAXMOVE, MAXMOVE);
        momy = momy.clamp(-MAXMOVE, MAXMOVE);
        {
            let mo = &mut self.mobjs[thing.index()];
            mo.momx = momx;
            mo.momy = momy;
        }
        let mut xmove = momx;
        let mut ymove = momy;
        loop {
            let (ptryx, ptryy) = {
                let mo = &self.mobjs[thing.index()];
                if xmove > MAXMOVE / 2 || ymove > MAXMOVE / 2 {
                    (mo.x.wrapping_add(xmove / 2), mo.y.wrapping_add(ymove / 2))
                } else {
                    (mo.x.wrapping_add(xmove), mo.y.wrapping_add(ymove))
                }
            };
            if xmove > MAXMOVE / 2 || ymove > MAXMOVE / 2 {
                xmove >>= 1;
                ymove >>= 1;
            } else {
                xmove = 0;
                ymove = 0;
            }
            if !self.try_move(thing, ptryx, ptryy) {
                let player_idx = self.mobjs[thing.index()].player;
                let cur_flags = self.mobjs[thing.index()].flags;
                if player_idx.is_some() {
                    self.slide_move(thing);
                } else if cur_flags & MF_MISSILE != 0 {
                    let sky_hit = self.ceiling_line.is_some_and(|line_id| {
                        let level = self.level.as_ref().unwrap();
                        level.lines[line_id.index()]
                            .back_sector
                            .is_some_and(|back| {
                                level.sectors[back.index()].ceiling_pic == self.resources.sky_flat
                            })
                    });
                    if sky_hit {
                        self.remove_mobj(thing);
                        return;
                    }
                    self.explode_missile(thing);
                } else {
                    let mo = &mut self.mobjs[thing.index()];
                    mo.momx = 0;
                    mo.momy = 0;
                }
            }
            if xmove == 0 && ymove == 0 {
                break;
            }
        }

        let player_idx = self.mobjs[thing.index()].player;
        if let Some(pi) = player_idx
            && self.players[pi].cheats & CF_NOMOMENTUM != 0
        {
            let mo = &mut self.mobjs[thing.index()];
            mo.momx = 0;
            mo.momy = 0;
            return;
        }
        let (flags, momx, momy, z, floorz) = {
            let mo = &self.mobjs[thing.index()];
            (mo.flags, mo.momx, mo.momy, mo.z, mo.floorz)
        };
        if flags & (MF_MISSILE | MF_SKULLFLY) != 0 {
            return;
        }
        if z > floorz {
            return;
        }
        if flags & MF_CORPSE != 0
            && (!(-FRACUNIT / 4..=FRACUNIT / 4).contains(&momx)
                || !(-FRACUNIT / 4..=FRACUNIT / 4).contains(&momy))
        {
            let subsec = self.mobjs[thing.index()].subsector;
            let sector_floor = {
                let level = self.level.as_ref().unwrap();
                let sector = level.subsectors[subsec.index()].sector;
                level.sectors[sector.index()].floor_height
            };
            if floorz != sector_floor {
                return;
            }
        }
        let stopped = momx > -STOPSPEED
            && momx < STOPSPEED
            && momy > -STOPSPEED
            && momy < STOPSPEED
            && (player_idx.is_none_or(|pi| {
                self.players[pi].cmd.forward_move == 0 && self.players[pi].cmd.side_move == 0
            }));
        if stopped {
            if player_idx.is_some() {
                let state = self.mobjs[thing.index()].state;
                let run1 = doom_core::info::S_PLAY_RUN1;
                if state >= run1 && state < run1 + 4 {
                    let _ = self.set_mobj_state(thing, doom_core::info::S_PLAY);
                }
            }
            let mo = &mut self.mobjs[thing.index()];
            mo.momx = 0;
            mo.momy = 0;
        } else {
            let mo = &mut self.mobjs[thing.index()];
            mo.momx = fixed_mul(momx, FRICTION);
            mo.momy = fixed_mul(momy, FRICTION);
        }
    }

    /// `P_ZMovement`.
    pub fn z_movement(&mut self, thing: MobjId) {
        let (player_idx, mut z, mut momz, floorz, ceilingz, flags, height, target) = {
            let mo = &self.mobjs[thing.index()];
            (
                mo.player,
                mo.z,
                mo.momz,
                mo.floorz,
                mo.ceilingz,
                mo.flags,
                mo.height,
                mo.target,
            )
        };
        if let Some(pi) = player_idx
            && z < floorz
        {
            let diff = floorz.wrapping_sub(z);
            self.players[pi].view_height = self.players[pi].view_height.wrapping_sub(diff);
            self.players[pi].delta_view_height =
                (crate::game::VIEWHEIGHT - self.players[pi].view_height) >> 3;
        }
        z = z.wrapping_add(momz);
        if flags & MF_FLOAT != 0
            && let Some(target_id) = target
            && flags & MF_SKULLFLY == 0
            && flags & doom_core::info::MF_INFLOAT == 0
        {
            let (tx, ty, tz) = {
                let t = &self.mobjs[target_id.index()];
                (t.x, t.y, t.z)
            };
            let (x, y) = {
                let mo = &self.mobjs[thing.index()];
                (mo.x, mo.y)
            };
            let dist = aprox_distance(x.wrapping_sub(tx), y.wrapping_sub(ty));
            let delta = tz.wrapping_add(height >> 1).wrapping_sub(z);
            if delta < 0 && dist < -delta.wrapping_mul(3) {
                z = z.wrapping_sub(FLOATSPEED);
            } else if delta > 0 && dist < delta.wrapping_mul(3) {
                z = z.wrapping_add(FLOATSPEED);
            }
        }
        if z <= floorz {
            if flags & MF_SKULLFLY != 0 {
                momz = momz.wrapping_neg();
            }
            if momz < 0 {
                if let Some(pi) = player_idx
                    && momz < -GRAVITY * 8
                {
                    self.players[pi].delta_view_height = momz >> 3;
                    self.start_sound(Some(SoundOrigin::Mobj(thing)), SFX_OOF);
                }
                momz = 0;
            }
            z = floorz;
            if flags & MF_MISSILE != 0 && flags & MF_NOCLIP == 0 {
                {
                    let mo = &mut self.mobjs[thing.index()];
                    mo.z = z;
                    mo.momz = momz;
                }
                self.explode_missile(thing);
                return;
            }
        } else if flags & MF_NOGRAVITY == 0 {
            if momz == 0 {
                momz = -GRAVITY * 2;
            } else {
                momz = momz.wrapping_sub(GRAVITY);
            }
        }
        if z.wrapping_add(height) > ceilingz {
            if momz > 0 {
                momz = 0;
            }
            z = ceilingz.wrapping_sub(height);
            if flags & MF_SKULLFLY != 0 {
                momz = momz.wrapping_neg();
            }
            if flags & MF_MISSILE != 0 && flags & MF_NOCLIP == 0 {
                {
                    let mo = &mut self.mobjs[thing.index()];
                    mo.z = z;
                    mo.momz = momz;
                }
                self.explode_missile(thing);
                return;
            }
        }
        let mo = &mut self.mobjs[thing.index()];
        mo.z = z;
        mo.momz = momz;
    }

    /// `P_ExplodeMissile` (damage/death sound handled when actions exist).
    pub fn explode_missile(&mut self, thing: MobjId) {
        {
            let mo = &mut self.mobjs[thing.index()];
            mo.momx = 0;
            mo.momy = 0;
            mo.momz = 0;
        }
        let death_state = self.mobjs[thing.index()].info().death_state;
        let _ = self.set_mobj_state(thing, death_state);
        let rand = self.rng.p_random() & 3;
        let mo = &mut self.mobjs[thing.index()];
        mo.tics -= rand;
        if mo.tics < 1 {
            mo.tics = 1;
        }
        mo.flags &= !MF_MISSILE;
        let death_sound = self.mobjs[thing.index()].info().death_sound;
        if death_sound != 0 {
            self.start_sound(Some(SoundOrigin::Mobj(thing)), death_sound);
        }
    }
}
