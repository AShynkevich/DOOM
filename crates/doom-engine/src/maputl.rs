// SPDX-License-Identifier: GPL-2.0-only

//! Geometry/collision utilities (`p_maputl.c`, angle helpers from `r_main.c`).

use doom_core::angle::{ANG90, ANG180, ANG270, Angle, fine_cosine, fine_sine, slope_div};
use doom_core::bbox::{BBox, BOXBOTTOM, BOXLEFT, BOXRIGHT, BOXTOP};
use doom_core::fixed::{FRACBITS, FRACUNIT, Fixed, fixed_div, fixed_mul};
use doom_core::tables::{ANGLETOFINESHIFT, FINETANGENT, TANTOANGLE};

use crate::ids::{LineId, MobjId};
use crate::level::{Level, SlopeType, point_on_line_side};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DivLine {
    pub x: Fixed,
    pub y: Fixed,
    pub dx: Fixed,
    pub dy: Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterceptKind {
    Line(LineId),
    Thing(MobjId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intercept {
    pub frac: Fixed,
    pub kind: InterceptKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineOpening {
    pub open_top: Fixed,
    pub open_bottom: Fixed,
    pub open_range: Fixed,
    pub low_floor: Fixed,
}

/// `P_AproxDistance`.
pub fn aprox_distance(dx: Fixed, dy: Fixed) -> Fixed {
    let dx = dx.wrapping_abs();
    let dy = dy.wrapping_abs();
    if dx < dy {
        dx.wrapping_add(dy) - (dx >> 1)
    } else {
        dx.wrapping_add(dy) - (dy >> 1)
    }
}

/// `P_PointOnDivlineSide` (0 = front, 1 = back).
pub fn point_on_divline_side(x: Fixed, y: Fixed, line: &DivLine) -> usize {
    if line.dx == 0 {
        return usize::from(if x <= line.x {
            line.dy > 0
        } else {
            line.dy < 0
        });
    }
    if line.dy == 0 {
        return usize::from(if y <= line.y {
            line.dx < 0
        } else {
            line.dx > 0
        });
    }
    let dx = x.wrapping_sub(line.x);
    let dy = y.wrapping_sub(line.y);
    if (line.dy ^ line.dx ^ dx ^ dy) as u32 & 0x8000_0000 != 0 {
        return usize::from((line.dy ^ dx) as u32 & 0x8000_0000 != 0);
    }
    let left = fixed_mul(line.dy >> 8, dx >> 8);
    let right = fixed_mul(dy >> 8, line.dx >> 8);
    usize::from(!(right < left))
}

/// `P_BoxOnLineSide` (0/1 = side, -1 = box crosses line).
pub fn box_on_line_side(level: &Level, tmbox: &BBox, line_id: LineId) -> i32 {
    let line = &level.lines[line_id.index()];
    let v1 = level.vertices[line.v1.index()];
    let (p1, p2) = match line.slope_type {
        SlopeType::Horizontal => {
            let p1 = i32::from(tmbox[BOXTOP] > v1.y);
            let p2 = i32::from(tmbox[BOXBOTTOM] > v1.y);
            if line.dx < 0 {
                (p1 ^ 1, p2 ^ 1)
            } else {
                (p1, p2)
            }
        }
        SlopeType::Vertical => {
            let p1 = i32::from(tmbox[BOXRIGHT] < v1.x);
            let p2 = i32::from(tmbox[BOXLEFT] < v1.x);
            if line.dy < 0 {
                (p1 ^ 1, p2 ^ 1)
            } else {
                (p1, p2)
            }
        }
        SlopeType::Positive => (
            point_on_line_side(level, tmbox[BOXLEFT], tmbox[BOXTOP], line_id) as i32,
            point_on_line_side(level, tmbox[BOXRIGHT], tmbox[BOXBOTTOM], line_id) as i32,
        ),
        SlopeType::Negative => (
            point_on_line_side(level, tmbox[BOXRIGHT], tmbox[BOXTOP], line_id) as i32,
            point_on_line_side(level, tmbox[BOXLEFT], tmbox[BOXBOTTOM], line_id) as i32,
        ),
    };
    if p1 == p2 { p1 } else { -1 }
}

/// `P_MakeDivline`.
pub fn make_divline(level: &Level, line_id: LineId) -> DivLine {
    let line = &level.lines[line_id.index()];
    let v1 = level.vertices[line.v1.index()];
    DivLine {
        x: v1.x,
        y: v1.y,
        dx: line.dx,
        dy: line.dy,
    }
}

/// `P_InterceptVector(v2, v1)`.
pub fn intercept_vector(v2: &DivLine, v1: &DivLine) -> Fixed {
    let den = fixed_mul(v1.dy >> 8, v2.dx).wrapping_sub(fixed_mul(v1.dx >> 8, v2.dy));
    if den == 0 {
        return 0;
    }
    let num = fixed_mul(v1.x.wrapping_sub(v2.x) >> 8, v1.dy)
        .wrapping_add(fixed_mul(v2.y.wrapping_sub(v1.y) >> 8, v1.dx));
    fixed_div(num, den)
}

/// `P_LineOpening`.
pub fn line_opening(level: &Level, line_id: LineId) -> LineOpening {
    let line = &level.lines[line_id.index()];
    if line.side_num[1] == -1 {
        return LineOpening {
            open_range: 0,
            ..LineOpening::default()
        };
    }
    let front = &level.sectors[line.front_sector.expect("front sector").index()];
    let back = &level.sectors[line.back_sector.expect("back sector").index()];
    let open_top = front.ceiling_height.min(back.ceiling_height);
    let (open_bottom, low_floor) = if front.floor_height > back.floor_height {
        (front.floor_height, back.floor_height)
    } else {
        (back.floor_height, front.floor_height)
    };
    LineOpening {
        open_top,
        open_bottom,
        open_range: open_top.wrapping_sub(open_bottom),
        low_floor,
    }
}

/// `R_PointToAngle2(x1, y1, x2, y2)` without global view state.
pub fn point_to_angle2(x1: Fixed, y1: Fixed, x2: Fixed, y2: Fixed) -> Angle {
    let mut x = x2.wrapping_sub(x1);
    let mut y = y2.wrapping_sub(y1);
    if x == 0 && y == 0 {
        return 0;
    }
    if x >= 0 {
        if y >= 0 {
            if x > y {
                TANTOANGLE[slope_div(y as u32, x as u32) as usize]
            } else {
                ANG90
                    .wrapping_sub(1)
                    .wrapping_sub(TANTOANGLE[slope_div(x as u32, y as u32) as usize])
            }
        } else {
            y = y.wrapping_neg();
            if x > y {
                0u32.wrapping_sub(TANTOANGLE[slope_div(y as u32, x as u32) as usize])
            } else {
                ANG270.wrapping_add(TANTOANGLE[slope_div(x as u32, y as u32) as usize])
            }
        }
    } else {
        x = x.wrapping_neg();
        if y >= 0 {
            if x > y {
                ANG180
                    .wrapping_sub(1)
                    .wrapping_sub(TANTOANGLE[slope_div(y as u32, x as u32) as usize])
            } else {
                ANG90.wrapping_add(TANTOANGLE[slope_div(x as u32, y as u32) as usize])
            }
        } else {
            y = y.wrapping_neg();
            if x > y {
                ANG180.wrapping_add(TANTOANGLE[slope_div(y as u32, x as u32) as usize])
            } else {
                ANG270
                    .wrapping_sub(1)
                    .wrapping_sub(TANTOANGLE[slope_div(x as u32, y as u32) as usize])
            }
        }
    }
}

/// `P_PointOnLineSide` convenience given a level/line.
pub fn point_on_side(level: &Level, x: Fixed, y: Fixed, line_id: LineId) -> usize {
    point_on_line_side(level, x, y, line_id)
}

/// Fine-angle trig helpers used by movement/slide code.
pub fn fine_angle_cos(index: usize) -> Fixed {
    fine_cosine(index)
}

pub fn fine_angle_sin(index: usize) -> Fixed {
    fine_sine(index)
}

pub const ANGLE_TO_FINE_SHIFT: u32 = ANGLETOFINESHIFT;

/// 45 degrees in BAM units, handy for tests/callers.
pub const ANG45: Angle = 0x2000_0000;

/// Clamp for optional M8 mouselook pitch (+/- 22.5 degrees) so the y-shear
/// keeps the horizon on-screen and aiming stays playable.
pub const MAX_LOOK_PITCH: i32 = 0x1000_0000;

/// Convert a signed BAM camera pitch (positive = look up) to a fixed-point
/// vertical aim slope using Doom's original `finetangent` table. Pitch 0 maps
/// to exactly 0 (the vanilla autoaim path is used when mouselook is off).
pub fn pitch_to_slope(pitch_angle: i32) -> Fixed {
    let clamped = pitch_angle.clamp(-MAX_LOOK_PITCH, MAX_LOOK_PITCH);
    let fine = clamped >> ANGLETOFINESHIFT;
    if fine == 0 {
        return 0;
    }
    let index = (doom_core::tables::FINEANGLES / 4) as i32 + fine;
    let index = index.clamp(0, FINETANGENT.len() as i32 - 1) as usize;
    FINETANGENT[index]
}

/// 24 map units in fixed point (step-up limit in `P_TryMove`).
pub const MAX_STEP_UP: Fixed = 24 * FRACUNIT;

/// Check a basic invariant for callers; keeps FRACBITS imported in docs.
pub const FRAC_SHIFT: u32 = FRACBITS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_to_slope_is_signed_and_clamped() {
        assert_eq!(pitch_to_slope(0), 0);
        assert!(pitch_to_slope(MAX_LOOK_PITCH / 2) > 0);
        assert!(pitch_to_slope(-MAX_LOOK_PITCH / 2) < 0);
        let up = pitch_to_slope(MAX_LOOK_PITCH);
        let down = pitch_to_slope(-MAX_LOOK_PITCH);
        assert!(up > FRACUNIT / 3 && up < FRACUNIT / 2);
        assert!(down < -FRACUNIT / 3 && down > -FRACUNIT / 2);
        assert!((up.wrapping_add(down)).abs() < FRACUNIT / 50);
        assert_eq!(pitch_to_slope(MAX_LOOK_PITCH * 4), up);
        assert_eq!(pitch_to_slope(-MAX_LOOK_PITCH * 4), down);
        assert_eq!(pitch_to_slope(1), 0); // sub-fine quantized to level
    }

    #[test]
    fn aprox_distance_matches_reference() {
        assert_eq!(aprox_distance(0, 0), 0);
        assert_eq!(aprox_distance(FRACUNIT, 0), FRACUNIT);
        assert_eq!(aprox_distance(FRACUNIT, FRACUNIT), FRACUNIT + FRACUNIT / 2);
        assert_eq!(aprox_distance(-FRACUNIT, 0), FRACUNIT);
    }

    #[test]
    fn point_to_angle_cardinals() {
        let f = FRACUNIT;
        assert_eq!(point_to_angle2(0, 0, f, 0), 0);
        // Exact axis boundaries follow the reference branch ordering.
        assert_eq!(point_to_angle2(0, 0, 0, f), ANG90 - 1);
        assert_eq!(point_to_angle2(0, 0, -f, 0), ANG180 - 1);
        assert_eq!(point_to_angle2(0, 0, 0, -f), ANG270);
        assert_eq!(point_to_angle2(5, 5, 5, 5), 0);
    }

    #[test]
    fn divline_sides_use_sign_shortcut() {
        let dl = DivLine {
            x: 0,
            y: 0,
            dx: FRACUNIT,
            dy: FRACUNIT,
        };
        assert_eq!(point_on_divline_side(FRACUNIT, 0, &dl), 0);
        assert_eq!(point_on_divline_side(0, FRACUNIT, &dl), 1);
    }

    #[test]
    fn intercept_vector_basic() {
        let trace = DivLine {
            x: 0,
            y: 0,
            dx: 2 * FRACUNIT,
            dy: 0,
        };
        let line = DivLine {
            x: FRACUNIT,
            y: -FRACUNIT,
            dx: 0,
            dy: 2 * FRACUNIT,
        };
        let frac = intercept_vector(&trace, &line);
        assert!((frac - FRACUNIT / 2).abs() <= 1);
    }
}
