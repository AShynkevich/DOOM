// SPDX-License-Identifier: GPL-2.0-only

//! Line-of-sight checking (`p_sight.c`).

use std::collections::HashSet;

use doom_core::fixed::{FRACBITS, Fixed, fixed_div};
use doom_core::map::NF_SUBSECTOR;

use crate::game::GameState;
use crate::ids::MobjId;
use crate::level::{ML_TWOSIDED, Node, Seg};
use crate::maputl::{DivLine, intercept_vector};

struct SightState {
    trace: DivLine,
    t2x: Fixed,
    t2y: Fixed,
    sight_z_start: Fixed,
    top_slope: Fixed,
    bottom_slope: Fixed,
}

/// `P_DivlineSide` (returns 0/1/2; 2 means on the line).
fn divline_side(x: Fixed, y: Fixed, node: &DivLine) -> usize {
    if node.dx == 0 {
        if x == node.x {
            return 2;
        }
        return usize::from(if x <= node.x {
            node.dy > 0
        } else {
            node.dy < 0
        });
    }
    if node.dy == 0 {
        if x == node.y {
            return 2;
        }
        return usize::from(if y <= node.y {
            node.dx < 0
        } else {
            node.dx > 0
        });
    }
    let dx = x.wrapping_sub(node.x);
    let dy = y.wrapping_sub(node.y);
    let left = (node.dy >> FRACBITS).wrapping_mul(dx >> FRACBITS);
    let right = (dy >> FRACBITS).wrapping_mul(node.dx >> FRACBITS);
    if right < left {
        0
    } else if left == right {
        2
    } else {
        1
    }
}

fn node_to_divline(node: &Node) -> DivLine {
    DivLine {
        x: node.x,
        y: node.y,
        dx: node.dx,
        dy: node.dy,
    }
}

impl GameState {
    /// `P_CheckSight`.
    pub fn check_sight(&self, t1: MobjId, t2: MobjId) -> bool {
        let (m1, m2) = (&self.mobjs[t1.index()], &self.mobjs[t2.index()]);
        let level = self.level.as_ref().expect("level exists");
        let s1 = level.subsectors[m1.subsector.index()].sector;
        let s2 = level.subsectors[m2.subsector.index()].sector;
        let num_sectors = level.sectors.len();
        let pnum = s1.index() * num_sectors + s2.index();
        let bytenum = pnum >> 3;
        let bitnum = 1u8 << (pnum & 7);
        if level.reject.get(bytenum).is_some_and(|b| b & bitnum != 0) {
            return false;
        }
        let mut state = SightState {
            trace: DivLine {
                x: m1.x,
                y: m1.y,
                dx: m2.x.wrapping_sub(m1.x),
                dy: m2.y.wrapping_sub(m1.y),
            },
            t2x: m2.x,
            t2y: m2.y,
            sight_z_start: m1.z.wrapping_add(m1.height).wrapping_sub(m1.height >> 2),
            top_slope: m2
                .z
                .wrapping_add(m2.height)
                .wrapping_sub(m1.z.wrapping_add(m1.height).wrapping_sub(m1.height >> 2)),
            bottom_slope: m2
                .z
                .wrapping_sub(m1.z.wrapping_add(m1.height).wrapping_sub(m1.height >> 2)),
        };
        if level.nodes.is_empty() {
            return true;
        }
        let mut visited = HashSet::new();
        self.cross_bsp_node(level, level.nodes.len() - 1, &mut state, &mut visited)
    }

    fn cross_bsp_node(
        &self,
        level: &crate::level::Level,
        node_num: usize,
        state: &mut SightState,
        visited: &mut HashSet<usize>,
    ) -> bool {
        if node_num & usize::from(NF_SUBSECTOR) != 0 {
            return self.cross_subsector(
                level,
                node_num & !usize::from(NF_SUBSECTOR),
                state,
                visited,
            );
        }
        let node = &level.nodes[node_num];
        let mut side = divline_side(state.trace.x, state.trace.y, &node_to_divline(node));
        if side == 2 {
            side = 0;
        }
        if !self.cross_bsp_node(level, usize::from(node.children[side]), state, visited) {
            return false;
        }
        if side == divline_side(state.t2x, state.t2y, &node_to_divline(node)) {
            return true;
        }
        self.cross_bsp_node(level, usize::from(node.children[side ^ 1]), state, visited)
    }

    fn cross_subsector(
        &self,
        level: &crate::level::Level,
        sub_num: usize,
        state: &mut SightState,
        visited: &mut HashSet<usize>,
    ) -> bool {
        let Some(sub) = level.subsectors.get(sub_num) else {
            return true;
        };
        let Some(first) = usize::try_from(sub.first_line).ok() else {
            return true;
        };
        let count = sub.num_lines.max(0) as usize;
        for seg in level.segs.iter().skip(first).take(count) {
            if !self.cross_seg(level, seg, state, visited) {
                return false;
            }
        }
        true
    }

    fn cross_seg(
        &self,
        level: &crate::level::Level,
        seg: &Seg,
        state: &mut SightState,
        visited: &mut HashSet<usize>,
    ) -> bool {
        let line_id = seg.line_def;
        let line = &level.lines[line_id.index()];
        if !visited.insert(line_id.index()) {
            return true;
        }
        let v1 = level.vertices[line.v1.index()];
        let v2 = level.vertices[line.v2.index()];
        let s1 = divline_side(v1.x, v1.y, &state.trace);
        let s2 = divline_side(v2.x, v2.y, &state.trace);
        if s1 == s2 {
            return true;
        }
        let divl = DivLine {
            x: v1.x,
            y: v1.y,
            dx: v2.x.wrapping_sub(v1.x),
            dy: v2.y.wrapping_sub(v1.y),
        };
        let s1 = divline_side(state.trace.x, state.trace.y, &divl);
        let s2 = divline_side(state.t2x, state.t2y, &divl);
        if s1 == s2 {
            return true;
        }
        if line.flags & ML_TWOSIDED == 0 {
            return false;
        }
        let Some(back_sector) = seg.back_sector else {
            return false;
        };
        let front = &level.sectors[seg.front_sector.index()];
        let back = &level.sectors[back_sector.index()];
        if front.floor_height == back.floor_height && front.ceiling_height == back.ceiling_height {
            return true;
        }
        let open_top = front.ceiling_height.min(back.ceiling_height);
        let open_bottom = front.floor_height.max(back.floor_height);
        if open_bottom >= open_top {
            return false;
        }
        let frac = intercept_vector(&state.trace, &divl);
        if front.floor_height != back.floor_height {
            let slope = fixed_div(open_bottom.wrapping_sub(state.sight_z_start), frac);
            if slope > state.bottom_slope {
                state.bottom_slope = slope;
            }
        }
        if front.ceiling_height != back.ceiling_height {
            let slope = fixed_div(open_top.wrapping_sub(state.sight_z_start), frac);
            if slope < state.top_slope {
                state.top_slope = slope;
            }
        }
        state.top_slope > state.bottom_slope
    }
}
