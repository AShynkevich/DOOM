// SPDX-License-Identifier: GPL-2.0-only

//! Fixed 35 Hz simulation clock decoupled from display refresh.
//!
//! The C game computes tics from wall-clock microseconds
//! (`i_system.c:I_GetTime`) and its loop ties rendering to simulation. For
//! modern displays (60-120 Hz) we keep the exact 35 Hz tic rate in integer
//! rational arithmetic and let the caller render at refresh rate independently.
//! See `doc/rust-port-plan.md`.

/// Doom simulation rate (`TICRATE` in `doomdef.h`).
pub const TICRATE: u32 = 35;
const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// Result of advancing the accumulator by one frame interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicStep {
    /// Simulation tics to run now.
    pub tics: u32,
    /// Tics still due after hitting `max_tics` (caller may run them on the
    /// next iteration or drop them with `drop_pending`).
    pub pending: u64,
}

/// Rational tic accumulator with no cumulative floating-point drift.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TicAccumulator {
    elapsed_ns: u128,
    consumed_tics: u64,
}

impl TicAccumulator {
    pub const fn new() -> Self {
        Self {
            elapsed_ns: 0,
            consumed_tics: 0,
        }
    }

    /// Advance the clock by `delta_ns` and return how many tics are due,
    /// consuming at most `max_tics` (spiral-of-death guard).
    ///
    /// Tics beyond `max_tics` remain pending and are reported by
    /// [`TicStep::pending`].
    pub fn advance(&mut self, delta_ns: u128, max_tics: u32) -> TicStep {
        self.elapsed_ns = self.elapsed_ns.saturating_add(delta_ns);
        let due_total = self.due_total();
        let pending = due_total.saturating_sub(self.consumed_tics);
        let run = pending.min(u64::from(max_tics));
        self.consumed_tics += run;
        TicStep {
            tics: run as u32,
            pending: pending - run,
        }
    }

    /// Drop any pending backlog (e.g. after suspend/focus loss) without
    /// resetting elapsed time.
    pub fn drop_pending(&mut self) {
        self.consumed_tics = self.due_total();
    }

    /// Reset the clock baseline to zero.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Total tics due since the last reset (integer floor of elapsed * 35).
    pub fn due_total(&self) -> u64 {
        let scaled = self
            .elapsed_ns
            .checked_mul(u128::from(TICRATE))
            .expect("elapsed time overflowed u128");
        (scaled / NANOS_PER_SECOND) as u64
    }

    /// Tics consumed so far.
    pub fn consumed_tics(&self) -> u64 {
        self.consumed_tics
    }

    /// Elapsed time in nanoseconds.
    pub fn elapsed_ns(&self) -> u128 {
        self.elapsed_ns
    }

    /// Fractional progress from the last consumed tic toward the next,
    /// clamped to `[0.0, 1.0]`. Intended for optional render interpolation;
    /// it never feeds back into simulation.
    pub fn alpha(&self) -> f64 {
        let scaled = self.elapsed_ns.saturating_mul(u128::from(TICRATE));
        let consumed_scaled = u128::from(self.consumed_tics) * NANOS_PER_SECOND;
        let remainder = scaled.saturating_sub(consumed_scaled).min(NANOS_PER_SECOND);
        remainder as f64 / NANOS_PER_SECOND as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate `seconds` of frames at `rate_hz` using rational frame
    /// timestamps so there is no per-frame truncation drift, and return the
    /// tic count plus per-frame tic counts.
    fn simulate(rate_hz: u32, seconds: u32, max_tics: u32) -> (u64, Vec<u32>, TicAccumulator) {
        let frame_count = u64::from(rate_hz) * u64::from(seconds);
        let mut accumulator = TicAccumulator::new();
        let mut previous_ts: u128 = 0;
        let mut total_tics = 0u64;
        let mut per_frame = Vec::with_capacity(frame_count as usize);
        for frame in 1..=frame_count {
            let ts = (u128::from(frame) * NANOS_PER_SECOND) / u128::from(rate_hz);
            let delta = ts - previous_ts;
            previous_ts = ts;
            let step = accumulator.advance(delta, max_tics);
            assert_eq!(step.pending, 0, "no backlog expected in pacing test");
            total_tics += u64::from(step.tics);
            per_frame.push(step.tics);
        }
        (total_tics, per_frame, accumulator)
    }

    #[test]
    fn thirty_five_tics_per_second_at_common_refresh_rates() {
        for rate in [30, 60, 75, 100, 120, 144] {
            let (tics, per_frame, acc) = simulate(rate, 60, 4);
            assert_eq!(tics, 35 * 60, "wrong tic count at {rate} Hz");
            assert_eq!(acc.due_total(), 35 * 60);
            // No frame should ever run more than ceil(35/rate) tics in normal
            // pacing (at 30 Hz it can be 2; at >= 60 Hz at most 1).
            let max_per_frame = if rate < 35 { 2 } else { 1 };
            assert!(
                per_frame.iter().all(|&n| n <= max_per_frame),
                "too many tics in one frame at {rate} Hz"
            );
        }
    }

    #[test]
    fn one_twenty_hz_presentation_stays_real_time_over_an_hour() {
        let (tics, _, acc) = simulate(120, 3600, 4);
        assert_eq!(tics, 35 * 3600);
        assert_eq!(acc.consumed_tics(), 126_000);
    }

    #[test]
    fn fractional_alpha_tracks_interpolation_between_tics() {
        let mut acc = TicAccumulator::new();
        // Just after a tic boundary, alpha resets near zero.
        let step = acc.advance(28_571_429, 4);
        assert_eq!(step.tics, 1);
        assert!(acc.alpha() < 0.01);
        // Roughly half a tic later alpha is around 0.5.
        acc.advance(1_000_000_000 / 70, 4);
        let alpha = acc.alpha();
        assert!((alpha - 0.5).abs() < 0.01, "alpha was {alpha}");
        assert!((0.0..=1.0).contains(&acc.alpha()));
    }

    #[test]
    fn max_tics_cap_reports_pending_and_drop_backlog() {
        let mut acc = TicAccumulator::new();
        let step = acc.advance(1_000_000_000, 4); // one second due = 35 tics
        assert_eq!(
            step,
            TicStep {
                tics: 4,
                pending: 31
            }
        );
        assert_eq!(acc.alpha(), 1.0);
        let step = acc.advance(0, 4);
        assert_eq!(step.tics, 4);
        assert_eq!(step.pending, 27);
        acc.drop_pending();
        let step = acc.advance(0, 4);
        assert_eq!(
            step,
            TicStep {
                tics: 0,
                pending: 0
            }
        );
        acc.reset();
        assert_eq!(acc.elapsed_ns(), 0);
        assert_eq!(acc.consumed_tics(), 0);
    }
}
