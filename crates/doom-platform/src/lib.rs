// SPDX-License-Identifier: GPL-2.0-only

//! Platform abstraction layer (clock, window/input, audio, networking).
//!
//! Native implementations live here behind the `doom-platform` crate so the
//! engine never depends on a window system directly. M3 provides path/config
//! resolution ([`paths`]), input translation ([`input`]), the 35 Hz/120 Hz
//! frame pacer ([`pacing`]), palette-indexed presentation ([`presenter`]), and
//! the winit/softbuffer window loop ([`window`]).

pub mod audio;
mod gpu_presenter;
pub mod input;
pub mod net;
pub mod pacing;
pub mod paths;
pub mod presenter;
mod shortcut_guard;
pub mod window;

pub use audio::{
    AudioError, AudioInfo, AudioOptions, AudioOutput, AudioSource, SilentSource, open_audio,
};
pub use input::{PlatformEvent, scale_look_delta, scale_mouse_delta};
pub use pacing::{FramePacer, FrameStep, MAX_RENDER_FPS, TICRATE};
pub use paths::{
    AspectMode, Config, EnvContext, FilterMode, IWAD_NAMES, InputBindings, RendererBackend,
    SAVE_SLOTS, find_iwad, find_iwad_with, parse_c_int, parse_c_string, resolve_config_path,
    resolve_load_save_path, resolve_save_write_path, save_dir_for, save_slot_filename,
    save_slot_path, wad_search_dirs_for, write_file_atomic,
};
pub use presenter::{
    FitMode, Presenter, ScaleRect, compute_scale_rect, scale_indexed_to_rgba, scale_indexed_to_u32,
    scale_indexed_to_u32_filtered,
};
pub use window::{
    AppControl, AppHandler, PlatformError, WindowOptions, run_window, run_window_with_options,
};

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
