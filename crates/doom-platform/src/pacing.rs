// SPDX-License-Identifier: GPL-2.0-only

//! Decoupled 35 Hz simulation / up-to-120 Hz presentation pacer.
//!
//! The engine advances the world only by the `tics` returned from
//! [`FramePacer::step`] (or [`FramePacer::step_at`] /
//! [`FramePacer::step_clock`]) while rendering on as many calls as
//! `should_render` allows. Time is accumulated as integer nanoseconds and
//! converted to tics with an exact rational multiply/divide so there is no
//! cumulative floating-point drift.
//!
//! Input/tic boundary semantics: callers should pump platform events at frame
//! rate into an input buffer, then consume that buffer on each returned tic.
//! Edges (key down/up, mouse button changes) belong to the first tic of the
//! frame; held state and accumulated relative mouse motion are latched/reused
//! for every additional tic returned by the same `step` call. No input should
//! be applied between tics just because a frame was rendered. Menu/message
//! input likewise only advances on tic boundaries.
//!
//! Catch-up is capped (default 4 tics per call). Excess due tics from a long
//! stall are dropped rather than carried forward, and callers should
//! [`FramePacer::reset`] after focus loss/suspend so the next step starts a
//! fresh timing baseline. Rendering may be capped by `max_fps` (default
//! [`MAX_RENDER_FPS`]); vsync or a timed wait is still the caller's job.

use crate::Clock;

/// Doom simulation rate (`TICRATE` in `doomdef.h`).
pub const TICRATE: u32 = 35;
/// Default presentation cap (frames per second).
pub const MAX_RENDER_FPS: u32 = 120;
/// Default maximum simulation tics executed per [`FramePacer::step`].
pub const DEFAULT_MAX_CATCHUP_TICS: u32 = 4;
/// Denominator for [`FrameStep::interpolation_alpha`]: alpha is in
/// `0..=ALPHA_DEN`, representing `0.0..=1.0`.
pub const ALPHA_DEN: u32 = 1_000_000;

const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// Result of advancing the pacer by one frame interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameStep {
    /// Simulation tics to execute for this frame (already capped).
    pub tics: u32,
    /// Whether the caller should present a frame on this iteration, honoring
    /// the configured render FPS cap.
    pub should_render: bool,
    /// Fixed-point interpolation fraction in `0..=ALPHA_DEN` between the last
    /// consumed tic and the next one (micro-units, `ALPHA_DEN` = 1.0).
    pub interpolation_alpha: u32,
}

/// Integer timing accumulator decoupling 35 Hz tics from render refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePacer {
    elapsed_ns: u64,
    consumed_tics: u64,
    render_accum_ns: u64,
    max_catchup_tics: u32,
    max_fps: u32,
    last_now_ns: Option<u64>,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePacer {
    /// New pacer with [`DEFAULT_MAX_CATCHUP_TICS`] and [`MAX_RENDER_FPS`].
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_CATCHUP_TICS, MAX_RENDER_FPS)
    }

    /// New pacer with explicit catch-up and render-rate limits. `max_fps == 0`
    /// means uncapped (`should_render` is always true).
    pub fn with_limits(max_catchup_tics: u32, max_fps: u32) -> Self {
        Self {
            elapsed_ns: 0,
            consumed_tics: 0,
            render_accum_ns: 0,
            max_catchup_tics,
            max_fps,
            last_now_ns: None,
        }
    }

    /// Advance by an explicit delta in nanoseconds (saturating).
    pub fn step(&mut self, delta_ns: u64) -> FrameStep {
        self.elapsed_ns = self.elapsed_ns.saturating_add(delta_ns);

        let scaled = u128::from(self.elapsed_ns) * u128::from(TICRATE);
        let due_total = (scaled / NANOS_PER_SECOND) as u64;
        let pending = due_total.saturating_sub(self.consumed_tics);
        let cap = u64::from(self.max_catchup_tics);
        let tics = pending.min(cap) as u32;
        // Drop excess due tics after a long stall (spiral-of-death guard).
        self.consumed_tics = due_total;

        let frac_ns = scaled % NANOS_PER_SECOND;
        let interpolation_alpha = ((frac_ns * u128::from(ALPHA_DEN)) / NANOS_PER_SECOND) as u32;

        let should_render = if self.max_fps == 0 {
            true
        } else {
            let period_ns = (1_000_000_000u64 / u64::from(self.max_fps)).max(1);
            self.render_accum_ns = self.render_accum_ns.saturating_add(delta_ns);
            if self.render_accum_ns >= period_ns {
                // Only one render per step; collapse any excess budget so a
                // fast-forward stall does not queue up extra renders.
                self.render_accum_ns = (self.render_accum_ns - period_ns) % period_ns;
                true
            } else {
                false
            }
        };

        FrameStep {
            tics,
            should_render,
            interpolation_alpha: interpolation_alpha.min(ALPHA_DEN),
        }
    }

    /// Advance using an absolute monotonic timestamp. The first call after
    /// creation or [`FramePacer::reset`] establishes the time baseline and
    /// advances by zero nanoseconds.
    pub fn step_at(&mut self, now_ns: u64) -> FrameStep {
        let delta_ns = match self.last_now_ns {
            Some(last) => now_ns.saturating_sub(last),
            None => 0,
        };
        self.last_now_ns = Some(now_ns);
        self.step(delta_ns)
    }

    /// Advance using the supplied monotonic [`Clock`].
    pub fn step_clock<C: Clock + ?Sized>(&mut self, clock: &C) -> FrameStep {
        self.step_at(clock.now_ns())
    }

    /// Reset all timing state after focus loss/suspend/suspend-like pauses,
    /// preserving configured limits. The next `step_at`/`step_clock` call
    /// re-establishes the clock baseline.
    pub fn reset(&mut self) {
        self.elapsed_ns = 0;
        self.consumed_tics = 0;
        self.render_accum_ns = 0;
        self.last_now_ns = None;
    }

    /// Alias for [`FramePacer::reset`] expressing the usual trigger.
    pub fn on_focus_lost(&mut self) {
        self.reset();
    }

    /// Change the render FPS cap (`0` = uncapped).
    pub fn set_max_fps(&mut self, max_fps: u32) {
        if self.max_fps != max_fps {
            self.max_fps = max_fps;
            self.render_accum_ns = 0;
        }
    }

    pub fn max_fps(&self) -> u32 {
        self.max_fps
    }

    pub fn set_max_catchup_tics(&mut self, max_catchup_tics: u32) {
        self.max_catchup_tics = max_catchup_tics;
    }

    pub fn max_catchup_tics(&self) -> u32 {
        self.max_catchup_tics
    }

    /// Elapsed time since the last reset in nanoseconds.
    pub fn elapsed_ns(&self) -> u64 {
        self.elapsed_ns
    }

    /// Total simulation tics consumed since the last reset (including dropped
    /// excess after a stall).
    pub fn consumed_tics(&self) -> u64 {
        self.consumed_tics
    }

    /// Current interpolation alpha in `0..=ALPHA_DEN`.
    pub fn alpha(&self) -> u32 {
        let scaled = u128::from(self.elapsed_ns) * u128::from(TICRATE);
        let frac_ns = scaled % NANOS_PER_SECOND;
        (((frac_ns * u128::from(ALPHA_DEN)) / NANOS_PER_SECOND) as u32).min(ALPHA_DEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn simulate(rate_hz: u64, seconds: u64) -> (u64, u64, u64, Vec<FrameStep>) {
        let mut pacer = FramePacer::new();
        let frames = rate_hz * seconds;
        let mut previous_ts: u128 = 0;
        let mut total_tics = 0u64;
        let mut renders = 0u64;
        let mut steps = Vec::with_capacity(frames as usize);
        for frame in 1..=frames {
            let ts = (u128::from(frame) * NANOS_PER_SECOND) / u128::from(rate_hz);
            let delta = (ts - previous_ts) as u64;
            previous_ts = ts;
            let step = pacer.step(delta);
            total_tics += u64::from(step.tics);
            renders += u64::from(step.should_render);
            steps.push(step);
        }
        (total_tics, renders, frames, steps)
    }

    #[test]
    fn tic_rate_is_exactly_35_hz_at_common_refresh_rates() {
        for rate in [60u64, 75, 90, 100, 120, 144] {
            let (tics, renders, frames, steps) = simulate(rate, 60);
            assert_eq!(tics, 35 * 60, "wrong tic count at {rate} Hz");
            if rate <= 120 {
                assert_eq!(renders, frames, "should render every frame at {rate} Hz");
            } else {
                assert!(
                    renders <= frames * 120 / rate + 1,
                    "render cap not honored at {rate} Hz: {renders}/{frames}"
                );
                assert!(
                    renders.abs_diff(120 * 60) <= 1,
                    "expected ~7200 renders at 144 Hz, got {renders}"
                );
            }
            if rate >= 60 {
                assert!(
                    steps.iter().all(|step| step.tics <= 1),
                    "more than one tic in a frame at {rate} Hz"
                );
            }
            assert!(
                steps
                    .iter()
                    .all(|step| step.interpolation_alpha <= ALPHA_DEN)
            );
        }
    }

    #[test]
    fn one_hour_run_has_no_drift_and_capped_render_rate() {
        for rate in [60u64, 75, 90, 100, 120, 144] {
            let (tics, renders, frames, _) = simulate(rate, 3600);
            assert_eq!(tics, 35 * 3600, "drift at {rate} Hz");
            if rate <= 120 {
                assert_eq!(renders, frames);
            } else {
                assert!(
                    renders.abs_diff(120 * 3600) <= 1,
                    "render cap drift at {rate} Hz: {renders}"
                );
                assert!(renders < frames, "144 Hz should not render every frame");
            }
        }
    }

    #[test]
    fn catch_up_is_capped_and_backlog_is_dropped() {
        let mut pacer = FramePacer::with_limits(4, 120);
        // One second due = 35 tics, capped at 4 and the rest dropped.
        let step = pacer.step(1_000_000_000);
        assert_eq!(step.tics, 4);
        assert!(step.should_render);
        // No backlog carries into the next call.
        let next = pacer.step(0);
        assert_eq!(next.tics, 0);
        assert!(!next.should_render);

        // Custom cap.
        let mut pacer = FramePacer::with_limits(2, 120);
        let step = pacer.step(500_000_000);
        assert_eq!(step.tics, 2);
        assert_eq!(pacer.step(0).tics, 0);
    }

    #[test]
    fn focus_loss_reset_clears_accumulators_and_clock_baseline() {
        struct VirtualClock(Cell<u64>);
        impl Clock for VirtualClock {
            fn now_ns(&self) -> u64 {
                self.0.get()
            }
        }

        let clock = VirtualClock(Cell::new(5_000_000_000));
        let mut pacer = FramePacer::new();
        // First step_at/step_clock establishes baseline (zero delta).
        let first = pacer.step_clock(&clock);
        assert_eq!(first.tics, 0);
        assert!(!first.should_render);
        clock.0.set(5_000_000_000 + 1_000_000_000);
        let step = pacer.step_clock(&clock);
        assert_eq!(step.tics, 4, "1s stall capped to 4 tics");
        assert!(pacer.elapsed_ns() >= 1_000_000_000);

        // Simulate focus loss: reset, ensure baseline is re-established and no
        // accumulated time or backlog survives.
        pacer.on_focus_lost();
        assert_eq!(pacer.elapsed_ns(), 0);
        assert_eq!(pacer.consumed_tics(), 0);
        assert_eq!(pacer.alpha(), 0);

        clock.0.set(20_000_000_000);
        let resumed = pacer.step_clock(&clock);
        assert_eq!(resumed.tics, 0);
        assert!(!resumed.should_render);
        clock.0.set(20_000_000_000 + 1_000_000_000 / 35 + 1);
        let tick = pacer.step_clock(&clock);
        assert_eq!(tick.tics, 1);
        assert!(tick.should_render);
    }

    #[test]
    fn interpolation_alpha_tracks_fractional_tic_progress() {
        let mut pacer = FramePacer::new();
        // Half a tic (1/70 s).
        let step = pacer.step(1_000_000_000 / 70);
        assert_eq!(step.tics, 0);
        assert!((step.interpolation_alpha as i64 - 500_000).abs() <= 1);
        // Cross the tic boundary; alpha resets near zero.
        let step = pacer.step(1_000_000_000 / 70 + 1);
        assert_eq!(step.tics, 1);
        assert!(step.interpolation_alpha < 1_000);
        assert_eq!(pacer.alpha(), step.interpolation_alpha);

        // One nanosecond short of a tic boundary is still the previous tic;
        // alpha approaches 1.0.
        let mut pacer = FramePacer::new();
        let tic_ns = 1_000_000_000 / 35;
        let before = pacer.step(tic_ns);
        assert_eq!(before.tics, 0);
        assert!(before.interpolation_alpha > 990_000);
        let after = pacer.step(1);
        assert_eq!(after.tics, 1);
        assert!(after.interpolation_alpha < 1_000);
    }

    #[test]
    fn render_cap_and_uncapped_modes() {
        // 240 Hz input capped to 120 renders/s.
        let mut pacer = FramePacer::new();
        let mut renders = 0;
        for frame in 1..=240u64 {
            let ts = (u128::from(frame) * NANOS_PER_SECOND) / 240;
            let prev = (u128::from(frame - 1) * NANOS_PER_SECOND) / 240;
            let step = pacer.step((ts - prev) as u64);
            renders += u64::from(step.should_render);
        }
        assert!(renders.abs_diff(120) <= 1, "got {renders} renders in 1s");

        // Custom 60 Hz cap.
        let mut pacer = FramePacer::with_limits(4, 60);
        let mut renders = 0;
        for frame in 1..=144u64 {
            let ts = (u128::from(frame) * NANOS_PER_SECOND) / 144;
            let prev = (u128::from(frame - 1) * NANOS_PER_SECOND) / 144;
            let step = pacer.step((ts - prev) as u64);
            renders += u64::from(step.should_render);
        }
        assert!(renders.abs_diff(60) <= 1, "got {renders} renders in 1s");

        // Uncapped mode always renders.
        let mut pacer = FramePacer::with_limits(4, 0);
        for _ in 0..10 {
            assert!(pacer.step(1_000_000).should_render);
        }
    }

    #[test]
    fn step_at_and_step_clock_use_saturating_deltas() {
        let mut pacer = FramePacer::new();
        // First call sets baseline.
        assert_eq!(pacer.step_at(1_000_000_000).tics, 0);
        // Non-monotonic timestamp saturates to zero delta.
        let step = pacer.step_at(500_000_000);
        assert_eq!(step.tics, 0);
        assert!(!step.should_render);
        // Normal advance.
        let step = pacer.step_at(2_000_000_000);
        assert_eq!(step.tics, 4);
    }
}
