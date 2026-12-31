// SPDX-License-Identifier: GPL-2.0-only

//! Temporarily suppress OS-level window/process shortcuts while the game owns
//! the active gameplay input (mouse captured, focused window).
//!
//! On macOS this uses `NSApplication` presentation options. The guard only
//! affects the application while active gameplay holds input: opening the
//! menu/pause, releasing mouse capture (`Alt+M`), or losing focus restores the
//! previous options. Force Quit and session termination are deliberately left
//! available as an escape hatch.

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::{NSApplication, NSApplicationPresentationOptions as Options};
    use objc2_foundation::MainThreadMarker;

    /// Our own guard flags. `DisableProcessSwitching` disables Cmd+Tab and
    /// all Exposé/Mission Control functionality, including Ctrl+Left/Right
    /// Spaces switching and Ctrl+Up/Ctrl+Down Mission Control / App Exposé;
    /// `DisableHideApplication` blocks Cmd+H. Force Quit and logout/restart
    /// remain available.
    const GUARD_FLAGS: Options = Options::NSApplicationPresentationDisableProcessSwitching
        .union(Options::NSApplicationPresentationDisableHideApplication);

    const DOCK_OPTIONS: Options = Options::NSApplicationPresentationAutoHideDock
        .union(Options::NSApplicationPresentationHideDock);

    const FULLSCREEN: Options = Options::NSApplicationPresentationFullScreen;

    /// Main-thread-only state for the currently installed presentation guard.
    pub(crate) struct ShortcutGuard {
        active: bool,
        added_auto_hide_dock: bool,
    }

    impl ShortcutGuard {
        pub(crate) const fn new() -> Self {
            Self {
                active: false,
                added_auto_hide_dock: false,
            }
        }

        /// Enable/disable the guard. Must be called on the main thread (the
        /// window event loop thread); calls from other threads are ignored.
        pub(crate) fn set_active(&mut self, active: bool) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let app = NSApplication::sharedApplication(mtm);
            let current = app.presentationOptions();

            if active {
                let mut next = current;
                if !self.active {
                    self.added_auto_hide_dock = !next.intersects(DOCK_OPTIONS);
                    self.active = true;
                }
                if !next.intersects(DOCK_OPTIONS) {
                    // AppKit requires HideDock or AutoHideDock whenever any of
                    // the Disable* presentation flags are set.
                    self.added_auto_hide_dock = true;
                    next.insert(Options::NSApplicationPresentationAutoHideDock);
                }
                next.insert(GUARD_FLAGS);
                if next != current {
                    app.setPresentationOptions(next);
                }
            } else if self.active {
                let mut next = current;
                next.remove(GUARD_FLAGS);
                if self.added_auto_hide_dock && !next.contains(FULLSCREEN) {
                    next.remove(Options::NSApplicationPresentationAutoHideDock);
                }
                if next != current {
                    app.setPresentationOptions(next);
                }
                self.active = false;
                self.added_auto_hide_dock = false;
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    /// No-op guard on platforms without a presentation-options hook.
    pub(crate) struct ShortcutGuard;

    impl ShortcutGuard {
        pub(crate) const fn new() -> Self {
            Self
        }

        pub(crate) fn set_active(&mut self, _active: bool) {}
    }
}

pub(crate) use platform::ShortcutGuard;
