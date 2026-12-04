//! The minimal native window surface GPUI does not expose.
//!
//! Window creation, rendering, layout, dragging, resizing and geometry all stay
//! in GPUI. This module only carries the four desktop-widget switches GPUI has no
//! public API for: always-on-top, whole-window opacity, click-through and
//! (macOS) hiding the standard title-bar buttons so the GPUI-drawn shell is the
//! only visible frame.

use raw_window_handle::{HandleError, HasWindowHandle};
use thiserror::Error;

/// Title the floating window opens with.
///
/// The Windows single-instance path finds the running window by this exact
/// string (`FindWindowW`), so the definition sits next to the code that reads
/// it and the view imports it instead of repeating the literal. A title change
/// that skipped this constant would silently break "focus the running copy".
pub const WINDOW_TITLE: &str = "盘伴 PanBan";

#[derive(Debug, Error)]
pub enum WindowError {
    #[error("the platform did not provide a native window handle")]
    NoNativeHandle,
    #[error("native window operations must run on the main thread")]
    NotMainThread,
    #[error("unsupported native window handle: {0}")]
    UnsupportedHandle(&'static str),
    #[error("native window call failed: {0}")]
    Native(String),
}

impl From<HandleError> for WindowError {
    fn from(_: HandleError) -> Self {
        WindowError::NoNativeHandle
    }
}

/// Native window operations used by PanBan's shell. Callers are the UI layer on
/// the main thread; implementations must not be sent across threads.
pub trait WindowController {
    fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError>;
    /// `opacity` is clamped to a legible range by the implementation.
    fn set_opacity(&self, opacity: f32) -> Result<(), WindowError>;
    /// The window keeps rendering but the system routes pointer events to
    /// whatever is underneath it.
    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError>;
    fn show(&self) -> Result<(), WindowError>;
    fn hide(&self) -> Result<(), WindowError>;
}

/// Adopts the native window behind a live GPUI window.
///
/// The handle borrows no GPUI memory: it is the operating system's own window
/// object resolved through [`raw_window_handle`]. It stays valid until GPUI
/// destroys the window, so the owner must drop it when GPUI reports the window
/// closed (`App::on_window_closed`) rather than keeping it for the process
/// lifetime.
pub struct NativeWindow {
    inner: imp::NativeWindow,
}

impl NativeWindow {
    /// Must be called on the main thread while the GPUI window is alive.
    pub fn new(window: &impl HasWindowHandle) -> Result<Self, WindowError> {
        let handle = window.window_handle()?;
        let raw = handle.as_raw();
        Ok(Self {
            inner: imp::NativeWindow::from_raw(&raw)?,
        })
    }

    /// Hides the standard title-bar buttons and makes the chrome transparent so
    /// the GPUI-drawn shell is the only visible frame.
    ///
    /// GPUI already configures a transparent, frameless title bar through
    /// `TitlebarOptions`; this only removes the AppKit buttons that GPUI keeps
    /// visible for windows that draw their own controls.
    pub fn make_frameless(&self) -> Result<(), WindowError> {
        self.inner.make_frameless()
    }

    /// Rounds the native window so its backdrop (frosted or transparent) is
    /// clipped to the same shape as the panel drawn inside it. GPUI's own
    /// `set_client_corner_radii` is a no-op on macOS and Windows today, so this
    /// remains the only way to clip the native backdrop layer.
    pub fn set_corner_radius(&self, radius: f64) -> Result<(), WindowError> {
        self.inner.set_corner_radius(radius)
    }
}

impl WindowController for NativeWindow {
    fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError> {
        self.inner.set_always_on_top(enabled)
    }

    fn set_opacity(&self, opacity: f32) -> Result<(), WindowError> {
        self.inner.set_opacity(opacity)
    }

    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        self.inner.set_mouse_passthrough(enabled)
    }

    fn show(&self) -> Result<(), WindowError> {
        self.inner.show()
    }

    fn hide(&self) -> Result<(), WindowError> {
        self.inner.hide()
    }
}

#[cfg(target_os = "macos")]
use crate::macos as imp;

#[cfg(target_os = "windows")]
use crate::windows as imp;
