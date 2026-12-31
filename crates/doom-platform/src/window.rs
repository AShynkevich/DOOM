// SPDX-License-Identifier: GPL-2.0-only

//! Native window, event loop, input translation, and presentation driver.
//!
//! Uses winit 0.30's `ApplicationHandler`/`EventLoop::run_app` with a
//! `softbuffer` presenter. The event loop must be created and run on the main
//! thread (required by macOS/Windows). Tests must not call [`run_window`]; all
//! scaling/conversion logic lives in the pure functions in [`crate::presenter`].

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

use crate::input::{PlatformEvent, map_winit_key, map_winit_mouse_button, map_winit_physical_key};
use crate::pacing::MAX_RENDER_FPS;
use crate::presenter::Presenter;
use crate::shortcut_guard::ShortcutGuard;

/// Error returned by the native window/presenter layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    EventLoop(String),
    Window(String),
    Present(String),
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventLoop(msg) => write!(f, "event loop error: {msg}"),
            Self::Window(msg) => write!(f, "window error: {msg}"),
            Self::Present(msg) => write!(f, "presentation error: {msg}"),
        }
    }
}

impl std::error::Error for PlatformError {}

/// Callbacks invoked by [`run_window`] on the main/event-loop thread.
pub trait AppHandler {
    /// A translated input or window lifecycle event.
    fn on_event(&mut self, event: PlatformEvent, control: &mut AppControl);

    /// Called when a frame should be rendered/presented. Call
    /// [`Presenter::present_indexed`] with the latest indexed framebuffer.
    fn on_frame(&mut self, presenter: &mut Presenter);

    /// Frame callback that also receives window controls. The built-in
    /// window loop calls this variant; the default forwards to [`Self::on_frame`]
    /// so simple handlers do not need to implement it.
    fn on_frame_with_control(&mut self, presenter: &mut Presenter, _control: &mut AppControl) {
        self.on_frame(presenter);
    }

    /// True when simulation/network work must continue while the window is
    /// unfocused, occluded, or minimized (multiplayer lockstep).
    fn needs_background_ticks(&self) -> bool {
        false
    }

    /// Advance and present a frame while this window is unfocused/occluded
    /// (multiplayer clients must keep transmitting and showing state).
    fn on_background_frame(&mut self, _presenter: &mut Presenter, _control: &mut AppControl) {}
}

/// Options for the native window loop.
#[derive(Debug, Clone)]
pub struct WindowOptions {
    pub width: u32,
    pub height: u32,
    pub title: String,
    pub fullscreen: bool,
    pub max_fps: u32,
    /// M8 presentation backend; software (default) or opt-in GPU.
    pub renderer: crate::paths::RendererBackend,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            width: 640,
            height: 400,
            title: "DOOM".to_string(),
            fullscreen: false,
            max_fps: MAX_RENDER_FPS,
            renderer: crate::paths::RendererBackend::Software,
        }
    }
}

/// Requested presentation cap combined with the current monitor refresh cap.
///
/// `requested == 0` means uncapped and is preserved regardless of the
/// monitor rate. Monitor refreshes are rounded to the nearest whole Hz;
/// missing/zero refresh values leave the requested rate unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RateLimitModel {
    requested: u32,
    monitor_millihertz: Option<u32>,
    effective: u32,
}

impl RateLimitModel {
    fn new(requested: u32, monitor_millihertz: Option<u32>) -> Self {
        Self {
            requested,
            monitor_millihertz,
            effective: effective_max_fps(requested, monitor_millihertz),
        }
    }

    fn set_requested(&mut self, requested: u32) {
        self.requested = requested;
        self.recompute();
    }

    /// Update the monitor refresh rate; returns true when the effective cap
    /// changed.
    fn set_monitor_millihertz(&mut self, monitor_millihertz: Option<u32>) -> bool {
        if self.monitor_millihertz == monitor_millihertz {
            return false;
        }
        let previous = self.effective;
        self.monitor_millihertz = monitor_millihertz;
        self.recompute();
        self.effective != previous
    }

    fn effective(&self) -> u32 {
        self.effective
    }

    fn recompute(&mut self) {
        self.effective = effective_max_fps(self.requested, self.monitor_millihertz);
    }
}

/// Window controls available from [`AppHandler::on_event`].
pub struct AppControl {
    window: Option<Arc<Window>>,
    exit_requested: bool,
    mouse_captured: bool,
    input_visible: bool,
    rate: RateLimitModel,
    shortcut_guard: ShortcutGuard,
}

impl AppControl {
    fn new(window: Arc<Window>, requested_max_fps: u32, monitor_millihertz: Option<u32>) -> Self {
        Self {
            window: Some(window),
            exit_requested: false,
            mouse_captured: false,
            input_visible: true,
            rate: RateLimitModel::new(requested_max_fps, monitor_millihertz),
            shortcut_guard: ShortcutGuard::new(),
        }
    }

    /// Re-query the window's current monitor refresh rate and update the
    /// effective presentation cap. Returns true when the effective cap
    /// changed.
    fn refresh_monitor_rate(&mut self) -> bool {
        let monitor_millihertz = self
            .window
            .as_ref()
            .and_then(|window| window.current_monitor())
            .and_then(|monitor| monitor.refresh_rate_millihertz());
        self.rate.set_monitor_millihertz(monitor_millihertz)
    }

    /// Ask the window system to deliver a redraw soon.
    pub fn request_redraw(&mut self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Set the window title.
    pub fn set_title(&mut self, title: &str) {
        if let Some(window) = &self.window {
            window.set_title(title);
        }
    }

    /// Toggle between windowed and borderless-fullscreen on the current
    /// monitor.
    pub fn toggle_fullscreen(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        } else {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let _ = self.refresh_monitor_rate();
        self.sync_shortcut_guard();
    }

    /// Switch between windowed and borderless fullscreen.
    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if let Some(window) = &self.window {
            window.set_fullscreen(if fullscreen {
                Some(Fullscreen::Borderless(None))
            } else {
                None
            });
        }
        let _ = self.refresh_monitor_rate();
        self.sync_shortcut_guard();
    }

    pub fn is_fullscreen(&self) -> bool {
        self.window
            .as_ref()
            .is_some_and(|window| window.fullscreen().is_some())
    }

    /// Request closure of the event loop after the current callback returns.
    pub fn exit(&mut self) {
        self.release_cursor();
        self.mouse_captured = false;
        self.exit_requested = true;
    }

    /// Request an inner window size in logical pixels (HiDPI-aware: winit
    /// scales this by the monitor scale factor).
    pub fn set_inner_size(&mut self, width: u32, height: u32) {
        if let Some(window) = &self.window {
            let _ = window.request_inner_size(LogicalSize::new(width, height));
        }
    }

    /// Enable/disable relative mouse capture for gameplay. Capturing locks the
    /// cursor to the window and hides it; best-effort across platforms.
    pub fn set_mouse_capture(&mut self, captured: bool) {
        self.mouse_captured = captured;
        self.apply_mouse_capture();
    }

    pub fn mouse_captured(&self) -> bool {
        self.mouse_captured
    }

    fn apply_mouse_capture(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if self.mouse_captured {
            window.set_cursor_visible(false);
            if window.set_cursor_grab(CursorGrabMode::Locked).is_err() {
                let _ = window.set_cursor_grab(CursorGrabMode::Confined);
            }
        } else {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
        }
        self.sync_shortcut_guard();
    }

    fn release_cursor(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
        }
        // Focus loss, occlusion, minimization, suspend, and exit must always
        // release the OS shortcut guard so the user can switch windows.
        self.shortcut_guard.set_active(false);
    }

    /// Update whether the window is focused, unoccluded, and unminimized;
    /// only then may gameplay input own the OS shortcut guard.
    fn set_input_visible(&mut self, visible: bool) {
        self.input_visible = visible;
        self.sync_shortcut_guard();
    }

    /// Keep OS shortcut suppression active only while gameplay owns the
    /// focused, visible, mouse-captured window.
    fn sync_shortcut_guard(&mut self) {
        self.shortcut_guard
            .set_active(self.mouse_captured && self.input_visible);
    }

    /// Redraw/pacing cap used by the built-in timed redraw scheduler (`0`
    /// disables the built-in cap and polls continuously; caller must then
    /// provide its own wait/vsync). The requested cap is still limited by the
    /// current monitor refresh rate.
    pub fn set_max_fps(&mut self, max_fps: u32) {
        self.rate.set_requested(max_fps);
    }

    /// Effective presentation cap (requested cap clamped to the current
    /// monitor refresh rate; `0` means uncapped).
    pub fn max_fps(&self) -> u32 {
        self.rate.effective()
    }

    /// Current HiDPI scale factor.
    pub fn scale_factor(&self) -> f64 {
        self.window
            .as_ref()
            .map_or(1.0, |window| window.scale_factor())
    }

    /// Current inner size in physical pixels.
    pub fn inner_size(&self) -> (u32, u32) {
        self.window.as_ref().map_or((0, 0), |window| {
            let size = window.inner_size();
            (size.width, size.height)
        })
    }

    /// Physical resolution of the monitor the window is currently on, for
    /// HiDPI/Retina native-resolution selection. `None` when no monitor can
    /// be queried or the size is zero.
    pub fn monitor_size(&self) -> Option<(u32, u32)> {
        let size = self.window.as_ref()?.current_monitor()?.size();
        (size.width > 0 && size.height > 0).then_some((size.width, size.height))
    }

    fn take_exit(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }
}

struct Active {
    window: Arc<Window>,
    presenter: Presenter,
    control: AppControl,
    focused: bool,
    occluded: bool,
    minimized: bool,
}

struct WindowApp<'a, H: AppHandler> {
    handler: &'a mut H,
    initial_width: u32,
    initial_height: u32,
    title: String,
    fullscreen: bool,
    max_fps: u32,
    renderer: crate::paths::RendererBackend,
    active: Option<Active>,
    next_frame: Option<Instant>,
    error: Option<PlatformError>,
    modifiers: ModifiersState,
}

/// Keep a requested initial window size inside the monitor's logical bounds.
/// `initial_width`/`initial_height` are logical pixels; on Retina/HiDPI
/// monitors the fullscreen physical resolution is `monitor_physical / scale`;
/// scaling the initial window down proportionally at 90% of the monitor keeps
/// high-resolution targets (e.g. 1920x1080 on a 14" Retina panel) from opening
/// larger than the screen.
fn fit_initial_window_to_monitor(
    width: u32,
    height: u32,
    monitor_size: Option<(u32, u32)>,
    scale_factor: f64,
) -> (u32, u32) {
    let Some((mon_w, mon_h)) = monitor_size else {
        return (width.max(1), height.max(1));
    };
    if width == 0 || height == 0 || mon_w == 0 || mon_h == 0 {
        return (width.max(1), height.max(1));
    }
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let max_w = (f64::from(mon_w) / scale * 0.9).floor().max(1.0) as u32;
    let max_h = (f64::from(mon_h) / scale * 0.9).floor().max(1.0) as u32;
    let factor = (f64::from(max_w) / f64::from(width))
        .min(f64::from(max_h) / f64::from(height))
        .min(1.0);
    if factor >= 1.0 {
        (width, height)
    } else {
        (
            ((f64::from(width) * factor).round() as u32).clamp(1, max_w),
            ((f64::from(height) * factor).round() as u32).clamp(1, max_h),
        )
    }
}

impl<H: AppHandler> WindowApp<'_, H> {
    fn emit(&mut self, event: PlatformEvent, event_loop: &ActiveEventLoop) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        self.handler.on_event(event, &mut active.control);
        if active.control.take_exit() {
            event_loop.exit();
        }
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), PlatformError> {
        let monitor = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next());
        let monitor_size = monitor.as_ref().map(|monitor| {
            let size = monitor.size();
            (size.width, size.height)
        });
        let scale_factor = monitor
            .as_ref()
            .map_or(1.0, |monitor| monitor.scale_factor());
        let (initial_width, initial_height) = fit_initial_window_to_monitor(
            self.initial_width,
            self.initial_height,
            monitor_size,
            scale_factor,
        );
        let mut attributes = Window::default_attributes()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(initial_width, initial_height))
            .with_resizable(true);
        if self.fullscreen {
            attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|err| PlatformError::Window(err.to_string()))?,
        );
        let presenter = match Presenter::new_with_backend(window.clone(), self.renderer) {
            Ok(presenter) => presenter,
            Err(err) => {
                eprintln!("DOOM: GPU renderer unavailable ({err}); falling back to software");
                Presenter::new(window.clone())?
            }
        };
        let monitor_mhz = window
            .current_monitor()
            .and_then(|monitor| monitor.refresh_rate_millihertz());
        let control = AppControl::new(window.clone(), self.max_fps, monitor_mhz);
        self.active = Some(Active {
            window: window.clone(),
            presenter,
            control,
            focused: true,
            occluded: false,
            minimized: false,
        });
        self.next_frame = Some(Instant::now());
        window.request_redraw();
        Ok(())
    }

    fn is_paused(&self) -> bool {
        if self.handler.needs_background_ticks() {
            return false;
        }
        self.active
            .as_ref()
            .is_some_and(|active| !active.focused || active.occluded || active.minimized)
    }

    fn resume_rendering(&mut self) {
        if self.is_paused() {
            return;
        }
        self.next_frame = Some(Instant::now());
        if let Some(active) = self.active.as_ref() {
            active.window.request_redraw();
        }
    }

    /// Recompute the monitor refresh cap after the window moved to another
    /// monitor, changed fullscreen state, or changed scale factor. Returns
    /// true when the effective cap changed.
    fn refresh_monitor_cap(&mut self) -> bool {
        self.active
            .as_mut()
            .is_some_and(|active| active.control.refresh_monitor_rate())
    }
}

impl<H: AppHandler> ApplicationHandler for WindowApp<'_, H> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.active.is_none()
            && let Err(err) = self.create_window(event_loop)
        {
            self.error = Some(err);
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.emit(PlatformEvent::QuitRequested, event_loop);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.repeat {
                    return;
                }
                if event.state == ElementState::Pressed
                    && fullscreen_shortcut(self.modifiers, &event.logical_key)
                {
                    self.emit(PlatformEvent::ToggleFullscreen, event_loop);
                    return;
                }
                if event.state == ElementState::Pressed
                    && mouse_capture_shortcut(self.modifiers, event.physical_key)
                {
                    self.emit(PlatformEvent::ToggleMouseCapture, event_loop);
                    return;
                }
                if let Some(code) = map_winit_key(&event.logical_key)
                    .or_else(|| map_winit_physical_key(event.physical_key))
                {
                    let platform_event = match event.state {
                        ElementState::Pressed => PlatformEvent::KeyDown(code),
                        ElementState::Released => PlatformEvent::KeyUp(code),
                    };
                    self.emit(platform_event, event_loop);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let index = map_winit_mouse_button(button);
                self.emit(
                    PlatformEvent::MouseButton {
                        button: index,
                        down: state == ElementState::Pressed,
                    },
                    event_loop,
                );
            }
            WindowEvent::Focused(focused) => {
                let mut lost = false;
                if let Some(active) = self.active.as_mut() {
                    lost = active.focused && !focused;
                    active.focused = focused;
                    let visible = focused && !active.occluded && !active.minimized;
                    active.control.set_input_visible(visible);
                    if focused && visible {
                        active.control.apply_mouse_capture();
                    } else {
                        active.control.release_cursor();
                    }
                }
                if lost {
                    self.emit(PlatformEvent::FocusLost, event_loop);
                } else if focused {
                    self.resume_rendering();
                }
            }
            WindowEvent::Occluded(occluded) => {
                let mut lost = false;
                if let Some(active) = self.active.as_mut() {
                    lost = occluded && !active.occluded;
                    active.occluded = occluded;
                    let visible = active.focused && !occluded && !active.minimized;
                    active.control.set_input_visible(visible);
                    if visible {
                        active.control.apply_mouse_capture();
                    } else {
                        active.control.release_cursor();
                    }
                }
                if lost {
                    self.emit(PlatformEvent::FocusLost, event_loop);
                } else if !occluded {
                    self.resume_rendering();
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(active) = self.active.as_mut() else {
                    return;
                };
                if !active.focused || active.occluded || active.minimized {
                    return;
                }
                self.handler
                    .on_frame_with_control(&mut active.presenter, &mut active.control);
                if active.control.take_exit() {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) => {
                // Fullscreen toggles and moves across monitors with different
                // scaling also resize the window; refresh the monitor cap
                // here as well as on Moved.
                let _ = self.refresh_monitor_cap();
                let zero_sized = size.width == 0 || size.height == 0;
                let mut lost = false;
                if let Some(active) = self.active.as_mut() {
                    if zero_sized {
                        if !active.minimized {
                            active.minimized = true;
                            active.control.set_input_visible(false);
                            active.control.release_cursor();
                            lost = true;
                        }
                    } else {
                        if active.minimized {
                            active.minimized = false;
                        }
                        let visible = active.focused && !active.occluded;
                        active.control.set_input_visible(visible);
                        if visible {
                            active.control.apply_mouse_capture();
                        }
                        // Fullscreen transitions can rewrite AppKit's
                        // presentation options; re-assert the gameplay guard.
                        active.control.sync_shortcut_guard();
                    }
                }
                if lost {
                    self.emit(PlatformEvent::FocusLost, event_loop);
                } else if !zero_sized {
                    self.resume_rendering();
                }
            }
            WindowEvent::Moved(_) => {
                // Moving to another monitor can change the refresh rate;
                // recompute the presentation cap, and if it changed restart
                // the frame deadline so the new rate applies immediately.
                if self.refresh_monitor_cap() {
                    self.resume_rendering();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                // Presenter queries window.inner_size()/scale_factor() at
                // present time, so HiDPI changes are handled there. Monitor
                // refresh can also change with the scale factor.
                let _ = self.refresh_monitor_cap();
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta } = event {
            let allowed = self
                .active
                .as_ref()
                .is_some_and(|active| active.focused && !active.occluded);
            if !allowed {
                return;
            }
            let dx = delta
                .0
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
            let dy = delta
                .1
                .round()
                .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
            if dx != 0 || dy != 0 {
                self.emit(PlatformEvent::MouseMove { dx, dy }, event_loop);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(active) = self.active.as_ref() else {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        };
        if active.control.exit_requested {
            event_loop.exit();
            return;
        }
        let background = self.handler.needs_background_ticks();
        let visible = active.focused && !active.occluded && !active.minimized;
        if !visible && !background {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let max_fps = active.control.max_fps();
        let now = Instant::now();
        let due = self.next_frame.is_none_or(|deadline| now >= deadline);
        if due {
            if visible {
                if let Some(active) = self.active.as_ref() {
                    active.window.request_redraw();
                }
            } else if let Some(active) = self.active.as_mut() {
                // Multiplayer lockstep must continue even when this window is
                // unfocused/occluded/minimized; keep presenting so all visible
                // test windows stay in sync (capped to 60 Hz).
                self.handler
                    .on_background_frame(&mut active.presenter, &mut active.control);
            }
            if self
                .active
                .as_ref()
                .is_some_and(|active| active.control.exit_requested)
            {
                event_loop.exit();
                return;
            }
            self.next_frame = next_frame_interval(visible, max_fps).map(|interval| now + interval);
        }
        match self.next_frame {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Poll),
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(active) = self.active.as_mut() {
            active.control.set_input_visible(false);
            active.control.release_cursor();
        }
    }
}

/// Cap a requested presentation rate to the current monitor refresh rate
/// (up to the requested cap). `max_fps == 0` means uncapped and is preserved;
/// unknown/invalid monitor rates leave the requested cap unchanged.
fn effective_max_fps(requested: u32, monitor_millihertz: Option<u32>) -> u32 {
    if requested == 0 {
        return 0;
    }
    match monitor_millihertz {
        Some(mhz) if mhz > 0 => {
            let refresh = (mhz.saturating_add(500) / 1000).max(1);
            requested.min(refresh)
        }
        _ => requested,
    }
}

fn frame_interval(max_fps: u32) -> Option<Duration> {
    if max_fps == 0 {
        None
    } else {
        let period_ns = (1_000_000_000u64 / u64::from(max_fps)).max(1);
        Some(Duration::from_nanos(period_ns))
    }
}

/// Effective frame-rate target for the timed scheduler. Foreground frames use
/// the effective cap (`0` = uncapped/Poll); background multiplayer frames are
/// additionally capped to 60 Hz even when the foreground cap is uncapped.
fn target_frame_fps(visible: bool, max_fps: u32) -> u32 {
    if visible {
        max_fps
    } else if max_fps == 0 {
        60
    } else {
        max_fps.min(60)
    }
}

/// Deadline interval for the next scheduled frame (`None` = uncapped Poll).
fn next_frame_interval(visible: bool, max_fps: u32) -> Option<Duration> {
    frame_interval(target_frame_fps(visible, max_fps))
}

/// Run the native window/event loop until the handler requests exit or the
/// window is closed.
///
/// `initial_width`/`initial_height` are logical pixels (scaled to physical
/// pixels according to the monitor's HiDPI scale factor). Must be called on
/// the main thread; on macOS/Windows the OS event loop requires it. The loop
/// schedules redraws at up to [`MAX_RENDER_FPS`] via a timed wait (not a busy
/// spin); use [`AppControl::set_max_fps`] to change the cap.
pub fn run_window<H: AppHandler>(
    initial_width: u32,
    initial_height: u32,
    title: &str,
    handler: &mut H,
) -> Result<(), PlatformError> {
    run_window_with_options(
        WindowOptions {
            width: initial_width,
            height: initial_height,
            title: title.to_string(),
            ..WindowOptions::default()
        },
        handler,
    )
}

/// Modern non-gameplay shortcut: Alt+Enter toggles borderless fullscreen.
/// F11 remains gamma correction for C parity.
fn fullscreen_shortcut(modifiers: ModifiersState, key: &Key) -> bool {
    modifiers.alt_key() && matches!(key, Key::Named(NamedKey::Enter))
}

/// Modern control shortcut: Alt+M toggles relative mouse capture so users can
/// free the cursor without opening the menu (handy with several windows).
fn mouse_capture_shortcut(modifiers: ModifiersState, key: PhysicalKey) -> bool {
    modifiers.alt_key() && key == PhysicalKey::Code(KeyCode::KeyM)
}

/// Run the native window loop with explicit startup options (initial size,
/// fullscreen, and render-rate cap). Must be called on the main thread.
pub fn run_window_with_options<H: AppHandler>(
    options: WindowOptions,
    handler: &mut H,
) -> Result<(), PlatformError> {
    let event_loop = EventLoop::new().map_err(|err| PlatformError::EventLoop(err.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = WindowApp {
        handler,
        initial_width: options.width.max(1),
        initial_height: options.height.max(1),
        title: options.title,
        fullscreen: options.fullscreen,
        max_fps: options.max_fps,
        renderer: options.renderer,
        active: None,
        next_frame: None,
        error: None,
        modifiers: ModifiersState::empty(),
    };
    let loop_result = event_loop
        .run_app(&mut app)
        .map_err(|err| PlatformError::EventLoop(err.to_string()));
    if let Some(err) = app.error {
        return Err(err);
    }
    loop_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_refresh_caps_presentation_rate() {
        // 59.94 Hz monitor reported in millihertz.
        assert_eq!(effective_max_fps(120, Some(59_940)), 60);
        assert_eq!(effective_max_fps(120, Some(120_000)), 120);
        assert_eq!(effective_max_fps(60, Some(144_000)), 60);
        assert_eq!(effective_max_fps(120, None), 120);
        assert_eq!(effective_max_fps(0, Some(60_000)), 0);
        // Invalid/zero refresh rates leave the requested cap unchanged.
        assert_eq!(effective_max_fps(120, Some(0)), 120);
        // Rounding to the nearest whole Hz, never below 1.
        assert_eq!(effective_max_fps(120, Some(499)), 1);
        assert_eq!(effective_max_fps(120, Some(60_500)), 61);
        assert_eq!(effective_max_fps(1, Some(59_940)), 1);
    }

    #[test]
    fn rate_limit_model_recomputes_on_monitor_and_requested_changes() {
        let mut rate = RateLimitModel::new(120, Some(59_940));
        assert_eq!(rate.effective(), 60);
        // Re-reporting the same monitor rate is a no-op.
        assert!(!rate.set_monitor_millihertz(Some(59_940)));
        assert_eq!(rate.effective(), 60);

        // Moving to a 120 Hz monitor raises the cap.
        assert!(rate.set_monitor_millihertz(Some(120_000)));
        assert_eq!(rate.effective(), 120);
        // A faster monitor does not raise the requested cap above 120.
        assert!(!rate.set_monitor_millihertz(Some(144_000)));
        assert_eq!(rate.effective(), 120);

        // Requested changes are re-clamped to the current monitor.
        rate.set_requested(60);
        assert_eq!(rate.effective(), 60);
        rate.set_requested(120);
        assert_eq!(rate.effective(), 120);
        // Uncapped stays uncapped on any monitor.
        rate.set_requested(0);
        assert_eq!(rate.effective(), 0);
        assert!(!rate.set_monitor_millihertz(Some(60_000)));
        assert_eq!(rate.effective(), 0);
        // Leaving uncapped mode re-applies the 60 Hz monitor limit.
        rate.set_requested(120);
        assert_eq!(rate.effective(), 60);
        // Unknown monitor refresh falls back to the requested cap.
        assert!(rate.set_monitor_millihertz(None));
        assert_eq!(rate.effective(), 120);
        // Monitor moves to a slower 30 Hz panel while requested stays 120.
        assert!(rate.set_monitor_millihertz(Some(30_000)));
        assert_eq!(rate.effective(), 30);
    }

    #[test]
    fn frame_scheduling_helpers_cover_foreground_background_and_uncapped() {
        // Foreground uses the effective cap; 0 means uncapped/Poll.
        assert_eq!(target_frame_fps(true, 120), 120);
        assert_eq!(target_frame_fps(true, 60), 60);
        assert_eq!(target_frame_fps(true, 0), 0);
        assert_eq!(next_frame_interval(true, 120), frame_interval(120));
        assert_eq!(next_frame_interval(true, 60), frame_interval(60));
        assert_eq!(next_frame_interval(true, 0), None);

        // Background multiplayer frames are capped to min(60, max_fps); an
        // uncapped foreground present runs background frames at 60 Hz.
        assert_eq!(target_frame_fps(false, 120), 60);
        assert_eq!(target_frame_fps(false, 60), 60);
        assert_eq!(target_frame_fps(false, 30), 30);
        assert_eq!(target_frame_fps(false, 0), 60);
        assert_eq!(target_frame_fps(false, u32::MAX), 60);
        assert_eq!(next_frame_interval(false, 120), frame_interval(60));
        assert_eq!(next_frame_interval(false, 30), frame_interval(30));
        assert_eq!(
            next_frame_interval(false, 0),
            Some(frame_interval(60).unwrap())
        );
        assert_eq!(
            next_frame_interval(false, 0),
            Some(Duration::from_nanos(16_666_666))
        );
    }

    #[test]
    fn alt_m_toggles_mouse_capture_only_with_alt() {
        assert!(mouse_capture_shortcut(
            ModifiersState::ALT,
            PhysicalKey::Code(KeyCode::KeyM)
        ));
        assert!(!mouse_capture_shortcut(
            ModifiersState::empty(),
            PhysicalKey::Code(KeyCode::KeyM)
        ));
        assert!(!mouse_capture_shortcut(
            ModifiersState::ALT,
            PhysicalKey::Code(KeyCode::KeyG)
        ));
    }

    #[test]
    fn alt_enter_toggles_fullscreen_without_stealing_plain_enter() {
        assert!(fullscreen_shortcut(
            ModifiersState::ALT,
            &Key::Named(NamedKey::Enter)
        ));
        assert!(!fullscreen_shortcut(
            ModifiersState::empty(),
            &Key::Named(NamedKey::Enter)
        ));
        assert!(!fullscreen_shortcut(
            ModifiersState::ALT,
            &Key::Named(NamedKey::Escape)
        ));
    }

    #[test]
    fn frame_intervals_respect_cap_and_uncapped_mode() {
        assert_eq!(frame_interval(120), Some(Duration::from_nanos(8_333_333)));
        assert_eq!(frame_interval(60), Some(Duration::from_nanos(16_666_666)));
        assert_eq!(frame_interval(0), None);
        assert_eq!(frame_interval(u32::MAX), Some(Duration::from_nanos(1)));
    }

    #[test]
    fn initial_window_fits_retina_and_non_retina_monitors() {
        // A 14" MacBook Retina panel is 3024x1964 physical at 2x scale =>
        // 1512x982 logical; a requested 1920x1080 logical window must shrink
        // proportionally to fit within ~90% of the screen.
        let (w, h) = fit_initial_window_to_monitor(1920, 1080, Some((3024, 1964)), 2.0);
        assert_eq!((w, h), (1360, 765));
        assert!(w <= 1360 && h <= 883);
        // A normal 1x 1920x1080 monitor keeps a default 800x600 window.
        assert_eq!(
            fit_initial_window_to_monitor(800, 600, Some((1920, 1080)), 1.0),
            (800, 600)
        );
        // A 1366x768 laptop scales a 1920x1080 target down to 90% bounds,
        // preserving the 16:9 aspect (height-bound at 691 => width 1228).
        let (w, h) = fit_initial_window_to_monitor(1920, 1080, Some((1366, 768)), 1.0);
        assert!(w <= 1229 && h <= 691);
        assert_eq!((w, h), (1228, 691));
        // 4K scaled 200% on Windows behaves like a 1920x1080 logical monitor.
        assert_eq!(
            fit_initial_window_to_monitor(1280, 720, Some((3840, 2160)), 2.0),
            (1280, 720)
        );
        // Unknown/degenerate monitor info leaves the request untouched.
        assert_eq!(
            fit_initial_window_to_monitor(800, 600, None, 2.0),
            (800, 600)
        );
        assert_eq!(
            fit_initial_window_to_monitor(800, 600, Some((0, 0)), 2.0),
            (800, 600)
        );
        assert_eq!(
            fit_initial_window_to_monitor(800, 600, Some((3024, 1964)), 0.0),
            (800, 600)
        );
    }
}
