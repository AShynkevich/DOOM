// SPDX-License-Identifier: GPL-2.0-only

//! Bounding box helpers (`m_bbox.c`).

use crate::fixed::Fixed;

pub const BOXTOP: usize = 0;
pub const BOXBOTTOM: usize = 1;
pub const BOXLEFT: usize = 2;
pub const BOXRIGHT: usize = 3;

/// Four fixed-point bounds in `[top, bottom, left, right]` order.
pub type BBox = [Fixed; 4];

/// `M_ClearBox`.
pub fn clear_box(box_bounds: &mut BBox) {
    box_bounds[BOXTOP] = i32::MIN;
    box_bounds[BOXRIGHT] = i32::MIN;
    box_bounds[BOXBOTTOM] = i32::MAX;
    box_bounds[BOXLEFT] = i32::MAX;
}

/// `M_AddToBox`.
pub fn add_to_box(box_bounds: &mut BBox, x: Fixed, y: Fixed) {
    if x < box_bounds[BOXLEFT] {
        box_bounds[BOXLEFT] = x;
    } else if x > box_bounds[BOXRIGHT] {
        box_bounds[BOXRIGHT] = x;
    }
    if y < box_bounds[BOXBOTTOM] {
        box_bounds[BOXBOTTOM] = y;
    } else if y > box_bounds[BOXTOP] {
        box_bounds[BOXTOP] = y;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_and_grow_box() {
        let mut b = [0; 4];
        clear_box(&mut b);
        assert_eq!(b, [i32::MIN, i32::MAX, i32::MAX, i32::MIN]);
        add_to_box(&mut b, 10, 20);
        add_to_box(&mut b, -5, 30);
        add_to_box(&mut b, 4, -2);
        assert_eq!(b[BOXTOP], 30);
        assert_eq!(b[BOXBOTTOM], -2);
        assert_eq!(b[BOXLEFT], -5);
        assert_eq!(b[BOXRIGHT], 4);
    }
}
