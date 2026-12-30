// SPDX-License-Identifier: GPL-2.0-only

//! Platform abstraction layer (clock, window/input, audio, networking).
//!
//! Native implementations will be added in M3/M4 of the port plan. The engine
//! only depends on these traits, never on a window system directly.

use std::time::Instant;

/// Monotonic clock returning nanoseconds since an arbitrary start point.
pub trait Clock {
    fn now_ns(&self) -> u64;
}

/// Default monotonic clock backed by `std::time::Instant`.
#[derive(Debug, Clone)]
pub struct SystemClock {
    start: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now_ns(&self) -> u64 {
        self.start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_is_monotonic() {
        let clock = SystemClock::new();
        let a = clock.now_ns();
        let b = clock.now_ns();
        assert!(b >= a);
    }
}
