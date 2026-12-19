use std::cell::Cell;

use raw_window_handle::RawWindowHandle;
use windows_sys::Win32::Foundation::{GetLastError, HWND, SetLastError};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA, SW_HIDE, SW_SHOWNA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

use crate::window::{WindowController, WindowError};

/// Matches the product's 50% floor; the UI never sends a lower value.
const MIN_OPACITY: f32 = 0.5;

pub struct NativeWindow {
    hwnd: HWND,
    /// Last requested values. Windows does not expose a reliable getter for the
    /// layered-window alpha, so the apply path remembers what it wrote.
    opacity: Cell<f32>,
    passthrough: Cell<bool>,
}

fn native(message: impl Into<String>) -> WindowError {
    WindowError::Native(message.into())
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

impl NativeWindow {
    pub fn from_raw(raw: &RawWindowHandle) -> Result<Self, WindowError> {
        let RawWindowHandle::Win32(handle) = raw else {
            return Err(WindowError::UnsupportedHandle("expected a Win32 HWND"));
        };
        let hwnd = handle.hwnd.get() as HWND;
        if hwnd.is_null() {
            return Err(WindowError::NoNativeHandle);
        }
        Ok(Self {
            hwnd,
            opacity: Cell::new(1.0),
            passthrough: Cell::new(false),
        })
    }

    fn ex_style(&self) -> Result<isize, WindowError> {
        // SetWindowLongPtrW returns 0 both for a zero style and for failure, so
        // the error has to be disambiguated through GetLastError.
        unsafe { SetLastError(0) };
        let style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) };
        if style == 0 && last_error() != 0 {
            return Err(native("GetWindowLongPtrW(GWL_EXSTYLE) failed"));
        }
        Ok(style)
    }

    fn set_ex_style(&self, style: isize) -> Result<(), WindowError> {
        unsafe { SetLastError(0) };
        let previous = unsafe { SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style) };
        if previous == 0 && last_error() != 0 {
            return Err(native("SetWindowLongPtrW(GWL_EXSTYLE) failed"));
        }
        Ok(())
    }

    /// Writes both extended-style switches and the layered alpha as one state.
    ///
    /// `WS_EX_LAYERED` is needed for both whole-window alpha and click-through
    /// hit testing. It is removed again at full opacity with click-through off
    /// so the common case stays a plain DirectComposition window.
    fn apply_window_state(&self) -> Result<(), WindowError> {
        let opacity = self.opacity.get();
        let passthrough = self.passthrough.get();
        let layered = passthrough || opacity < 1.0;

        let previous = self.ex_style()?;
        let mut style = previous;
        if layered {
            style |= WS_EX_LAYERED as isize;
        } else {
            style &= !(WS_EX_LAYERED as isize);
        }
        if passthrough {
            style |= WS_EX_TRANSPARENT as isize;
        } else {
            style &= !(WS_EX_TRANSPARENT as isize);
        }
        if style == previous {
            // Still refresh the alpha: it is independent of the style bits.
            return self.apply_alpha(opacity, layered);
        }
        self.set_ex_style(style)?;

        // A style change only affects the non-client frame and composition
        // surface after a frame recalculation.
        let result = unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if result == 0 {
            return Err(native("SetWindowPos(SWP_FRAMECHANGED) failed"));
        }
        self.apply_alpha(opacity, layered)
    }

    fn apply_alpha(&self, opacity: f32, layered: bool) -> Result<(), WindowError> {
        if !layered {
            return Ok(());
        }
        let alpha = (opacity.clamp(MIN_OPACITY, 1.0) * 255.0).round() as u8;
        if unsafe { SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA) } == 0 {
            return Err(native(format!(
                "SetLayeredWindowAttributes failed (error {})",
                last_error()
            )));
        }
        Ok(())
    }

    pub fn make_frameless(&self) -> Result<(), WindowError> {
        // GPUI creates the window without a native title bar (`appears_transparent`)
        // and draws the shell itself; there is no Win32 chrome to hide.
        Ok(())
    }

    #[allow(dead_code)]
    pub fn set_corner_radius(&self, _radius: f64) -> Result<(), WindowError> {
        // Windows 11 rounds top-level windows itself; Windows 10 has no public
        // per-window radius API. GPUI draws the card's rounded corners.
        Ok(())
    }
}

impl WindowController for NativeWindow {
    fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError> {
        let insert_after = if enabled {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let result = unsafe {
            SetWindowPos(
                self.hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        if result == 0 {
            return Err(native("SetWindowPos(TOPMOST) failed"));
        }
        Ok(())
    }

    fn set_opacity(&self, opacity: f32) -> Result<(), WindowError> {
        if !opacity.is_finite() {
            return Err(native("opacity must be a finite number"));
        }
        // GPUI renders through DirectComposition and creates the window with
        // `WS_EX_NOREDIRECTIONBITMAP`. `WS_EX_LAYERED` plus
        // `SetLayeredWindowAttributes` is the only public Win32 whole-window
        // alpha control; whether the DWM applies it to that composition surface
        // must be verified on Windows hardware. Do not patch GPUI's renderer if
        // it does not.
        self.opacity.set(opacity.clamp(MIN_OPACITY, 1.0));
        self.apply_window_state()
    }

    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        self.passthrough.set(enabled);
        self.apply_window_state()
    }

    fn show(&self) -> Result<(), WindowError> {
        unsafe { ShowWindow(self.hwnd, SW_SHOWNA) };
        Ok(())
    }

    fn hide(&self) -> Result<(), WindowError> {
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        Ok(())
    }
}
