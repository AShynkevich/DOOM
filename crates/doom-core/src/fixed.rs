// SPDX-License-Identifier: GPL-2.0-only

//! 16.16 fixed-point arithmetic (`m_fixed.c`).

/// Signed 16.16 fixed-point number.
pub type Fixed = i32;

pub const FRACBITS: u32 = 16;
pub const FRACUNIT: Fixed = 1 << FRACBITS;
pub const FRACMASK: Fixed = FRACUNIT - 1;

/// `FixedMul` from `m_fixed.c`: multiply two fixed-point values.
#[inline]
pub const fn fixed_mul(a: Fixed, b: Fixed) -> Fixed {
    (((a as i64) * (b as i64)) >> FRACBITS) as Fixed
}

/// `FixedDiv` from `m_fixed.c`.
///
/// Clamps to `MININT`/`MAXINT` when the result would overflow, before doing
/// the floating-point division in `fixed_div2`.
#[inline]
pub fn fixed_div(a: Fixed, b: Fixed) -> Fixed {
    if (i64::from(a).abs() >> 14) >= i64::from(b).abs() {
        if (a ^ b) < 0 { i32::MIN } else { i32::MAX }
    } else {
        fixed_div2(a, b)
    }
}

/// `FixedDiv2` from `m_fixed.c`.
///
/// Matches the C implementation bit-for-bit, including the use of `f64` and
/// truncation toward zero. Panics on division by zero/overflow like
/// `I_Error("FixedDiv: divide by zero")`.
#[inline]
pub fn fixed_div2(a: Fixed, b: Fixed) -> Fixed {
    let c = (a as f64) / (b as f64) * (FRACUNIT as f64);
    if !(-2147483648.0..2147483648.0).contains(&c) {
        panic!("FixedDiv: divide by zero");
    }
    c as Fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mul_basic() {
        assert_eq!(fixed_mul(FRACUNIT, FRACUNIT), FRACUNIT);
        assert_eq!(fixed_mul(FRACUNIT, 3 * FRACUNIT), 3 * FRACUNIT);
        assert_eq!(fixed_mul(FRACUNIT / 2, FRACUNIT / 2), FRACUNIT / 4);
        assert_eq!(fixed_mul(-FRACUNIT, FRACUNIT / 2), -FRACUNIT / 2);
        // C truncates toward negative infinity via arithmetic shift.
        assert_eq!(fixed_mul(1, 1), 0);
        assert_eq!(fixed_mul(-1, 1), -1);
    }

    #[test]
    fn mul_large_values() {
        assert_eq!(fixed_mul(i32::MAX, FRACUNIT), i32::MAX);
        assert_eq!(fixed_mul(i32::MIN, FRACUNIT), i32::MIN);
    }

    #[test]
    fn div_basic() {
        assert_eq!(fixed_div(FRACUNIT, FRACUNIT), FRACUNIT);
        assert_eq!(fixed_div(FRACUNIT, 2 * FRACUNIT), FRACUNIT / 2);
        assert_eq!(fixed_div(3 * FRACUNIT, 2 * FRACUNIT), 3 * FRACUNIT / 2);
        assert_eq!(fixed_div(-FRACUNIT, 2 * FRACUNIT), -FRACUNIT / 2);
    }

    #[test]
    fn div_clamps_on_overflow() {
        assert_eq!(fixed_div(i32::MAX, 1), i32::MAX);
        assert_eq!(fixed_div(i32::MIN, 1), i32::MIN);
        assert_eq!(fixed_div(i32::MAX, -1), i32::MIN);
        assert_eq!(fixed_div(FRACUNIT, 0), i32::MAX);
        assert_eq!(fixed_div(-FRACUNIT, 0), i32::MIN);
    }

    #[test]
    fn div2_truncates() {
        // Matches C double -> int truncation toward zero.
        assert_eq!(fixed_div2(FRACUNIT, 3 * FRACUNIT), 21845);
        assert_eq!(fixed_div2(-FRACUNIT, 3 * FRACUNIT), -21845);
    }

    #[test]
    #[should_panic(expected = "FixedDiv: divide by zero")]
    fn div2_by_zero_panics() {
        let _ = fixed_div2(FRACUNIT, 0);
    }
}
