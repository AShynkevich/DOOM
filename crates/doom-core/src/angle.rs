// SPDX-License-Identifier: GPL-2.0-only

//! Binary angles (BAM) and table lookup helpers (`tables.h`, `r_main.c`).

use crate::fixed::Fixed;
use crate::tables::{ANGLETOFINESHIFT, FINEANGLES, FINEANGLES_DIV_4, FINEANGLES_MASK, FINESINE};

/// Unsigned 32-bit binary angle.
pub type Angle = u32;

pub const ANG45: Angle = 0x2000_0000;
pub const ANG90: Angle = 0x4000_0000;
pub const ANG180: Angle = 0x8000_0000;
pub const ANG270: Angle = 0xc000_0000;

/// `finecosine` in `r_main.c`: `&finesine[FINEANGLES/4]`.
#[inline]
pub fn fine_cosine(index: usize) -> Fixed {
    FINESINE[FINEANGLES_DIV_4 + index]
}

/// `finesine` lookup by fine-angle index (`0..FINEANGLES`).
#[inline]
pub fn fine_sine(index: usize) -> Fixed {
    FINESINE[index]
}

/// Mask a BAM angle to a fine-angle index (`angle >> ANGLETOFINESHIFT`).
#[inline]
pub const fn angle_to_fine_index(angle: Angle) -> usize {
    ((angle >> ANGLETOFINESHIFT) as usize) & (FINEANGLES - 1)
}

/// `SlopeDiv` from `tables.c`.
#[inline]
pub const fn slope_div(num: u32, den: u32) -> u32 {
    if den < 512 {
        return crate::tables::SLOPERANGE;
    }
    let ans = num.wrapping_shl(3) / (den >> 8);
    if ans <= crate::tables::SLOPERANGE {
        ans
    } else {
        crate::tables::SLOPERANGE
    }
}

/// Keep the exported constant visible/checked by tests.
pub const FINEMASK: u32 = FINEANGLES_MASK;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::SLOPERANGE;

    #[test]
    fn angle_constants() {
        assert_eq!(ANG45, 0x2000_0000);
        assert_eq!(ANG90, 0x4000_0000);
        assert_eq!(ANG180, 0x8000_0000);
        assert_eq!(ANG270, 0xc000_0000);
    }

    #[test]
    fn sine_cosine_quadrants() {
        // The C tables are quantized approximations: sin(0) is 25, not 0.
        assert_eq!(fine_sine(0), 25);
        assert_eq!(fine_cosine(0), 65_535);
        // 90 degrees: fine index = ANG90 >> ANGLETOFINESHIFT = 2048.
        let q = (ANG90 >> ANGLETOFINESHIFT) as usize;
        assert_eq!(q, FINEANGLES / 4);
        assert_eq!(fine_sine(q), 65_535);
        assert!(fine_cosine(q).abs() <= 25);
    }

    #[test]
    fn fine_index_wraps() {
        assert_eq!(angle_to_fine_index(0), 0);
        assert_eq!(angle_to_fine_index(ANG90), 2048);
        assert_eq!(angle_to_fine_index(ANG270), 6144);
        assert_eq!(angle_to_fine_index(u32::MAX), 8191);
    }

    #[test]
    fn slope_div_matches_reference_cases() {
        assert_eq!(slope_div(0, 0), SLOPERANGE);
        assert_eq!(slope_div(100, 511), SLOPERANGE);
        assert_eq!(slope_div(0, 512), 0);
        assert_eq!(slope_div(64, 512), 256);
        assert_eq!(slope_div(1000, 512), SLOPERANGE);
        assert_eq!(slope_div(u32::MAX, 2048), SLOPERANGE);
    }
}
