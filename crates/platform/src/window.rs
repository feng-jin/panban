use raw_window_handle::{HandleError, HasWindowHandle};
use thiserror::Error;

/// Window geometry in logical points with a top-left origin in the global
/// desktop coordinate space. Runs spanning several monitors may have negative
/// coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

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
    fn set_position(&self, x: i32, y: i32) -> Result<(), WindowError>;

    /// Begins an interactive window move; the platform decides how it is driven.
    fn begin_move(&self);
    /// Starts a manual window drag (Windows has no native title bar here).
    fn begin_drag(&self) -> Result<(), WindowError>;
    /// Moves the window so the grab point follows the cursor.
    fn drag_to_cursor(&self) -> Result<(), WindowError>;
    fn end_drag(&self);

    /// Resizes while keeping the window's top-left corner where it is.
    fn resize_keeping_top_left(&self, width: u32, height: u32) -> Result<(), WindowError>;
    fn set_size(&self, width: u32, height: u32) -> Result<(), WindowError>;
    fn frame(&self) -> Result<Frame, WindowError>;
    fn show(&self) -> Result<(), WindowError>;
    fn hide(&self) -> Result<(), WindowError>;
}

pub struct NativeWindow {
    inner: imp::NativeWindow,
}

impl NativeWindow {
    /// Adopts the native window behind a GPUI window. Must be called while the
    /// window is alive; the handle stays valid until GPUI destroys the window.
    pub fn new(window: &impl HasWindowHandle) -> Result<Self, WindowError> {
        let handle = window.window_handle()?;
        let raw = handle.as_raw();
        Ok(Self {
            inner: imp::NativeWindow::from_raw(&raw)?,
        })
    }

    /// Hides the standard title-bar buttons and makes the chrome transparent so
    /// the GPUI-drawn shell is the only visible frame.
    pub fn make_frameless(&self) -> Result<(), WindowError> {
        self.inner.make_frameless()
    }

    /// Rounds the native window so its backdrop (frosted or transparent) is
    /// clipped to the same shape as the panel drawn inside it.
    pub fn set_corner_radius(&self, radius: f64) -> Result<(), WindowError> {
        self.inner.set_corner_radius(radius)
    }

    /// Remembers the frame and cursor position at the start of a corner drag.
    /// `min_width`/`min_height` are logical points.
    pub fn begin_corner_resize(&self, min_width: u32, min_height: u32) -> Result<(), WindowError> {
        self.inner.begin_corner_resize(min_width, min_height)
    }

    /// Resizes towards the current cursor position. Safe to call at pointer
    /// move cadence; the top-left corner stays fixed.
    pub fn update_corner_resize(&self) -> Result<(), WindowError> {
        self.inner.update_corner_resize()
    }

    pub fn end_corner_resize(&self) -> Result<(), WindowError> {
        self.inner.end_corner_resize()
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

    fn set_position(&self, x: i32, y: i32) -> Result<(), WindowError> {
        self.inner.set_position(x, y)
    }

    fn set_size(&self, width: u32, height: u32) -> Result<(), WindowError> {
        self.inner.set_size(width, height)
    }

    fn resize_keeping_top_left(&self, width: u32, height: u32) -> Result<(), WindowError> {
        self.inner.resize_keeping_top_left(width, height)
    }

    fn begin_move(&self) {
        self.inner.begin_move()
    }

    fn begin_drag(&self) -> Result<(), WindowError> {
        self.inner.begin_drag()
    }

    fn drag_to_cursor(&self) -> Result<(), WindowError> {
        self.inner.drag_to_cursor()
    }

    fn end_drag(&self) {
        self.inner.end_drag()
    }

    fn frame(&self) -> Result<Frame, WindowError> {
        self.inner.frame()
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
