use std::cell::Cell;

use raw_window_handle::RawWindowHandle;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST,
    LWA_ALPHA, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED,
    WS_EX_TRANSPARENT,
};

use crate::window::{Frame, WindowController, WindowError};

#[derive(Clone, Copy)]
struct ResizeState {
    start: Frame,
    start_cursor: POINT,
    min_width: i32,
    min_height: i32,
}

pub struct NativeWindow {
    hwnd: HWND,
    resize: Cell<Option<ResizeState>>,
    drag: Cell<Option<DragState>>,
    opacity: Cell<f32>,
}

#[derive(Clone, Copy)]
struct DragState {
    frame: Frame,
    cursor: POINT,
}

fn native(message: impl Into<String>) -> WindowError {
    WindowError::Native(message.into())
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
            resize: Cell::new(None),
            drag: Cell::new(None),
            opacity: Cell::new(1.0),
        })
    }

    fn scale(&self) -> f32 {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    fn rect(&self) -> Result<RECT, WindowError> {
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(self.hwnd, &mut rect) } == 0 {
            return Err(native("GetWindowRect failed"));
        }
        Ok(rect)
    }

    fn set_frame(&self, frame: Frame) -> Result<(), WindowError> {
        let result = unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                frame.x,
                frame.y,
                frame.width as i32,
                frame.height as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if result == 0 {
            return Err(native("SetWindowPos failed"));
        }
        Ok(())
    }

    fn ex_style(&self) -> isize {
        unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) }
    }

    fn set_ex_style(&self, style: isize) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
        }
    }

    fn apply_layered_alpha(&self, opacity: f32) {
        let opacity = opacity.clamp(0.2, 1.0);
        self.opacity.set(opacity);
        let style = self.ex_style() | WS_EX_LAYERED as isize;
        self.set_ex_style(style);
        let alpha = (opacity * 255.0).round() as u8;
        unsafe {
            SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA);
        }
    }

    pub fn make_frameless(&self) -> Result<(), WindowError> {
        // The window is created with a client-side frame by GPUI; nothing else
        // to hide here, but keeping the hook symmetrical with macOS makes the
        // call sites platform-agnostic.
        Ok(())
    }

    pub fn set_corner_radius(&self, _radius: f64) -> Result<(), WindowError> {
        // Windows 11 rounds top-level windows itself; Windows 10 has no public
        // per-window radius API. GPUI draws the card's rounded corners.
        Ok(())
    }

    pub fn begin_drag(&self) -> Result<(), WindowError> {
        let mut cursor: POINT = unsafe { std::mem::zeroed() };
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err(native("GetCursorPos failed"));
        }
        self.drag.set(Some(DragState {
            frame: self.frame()?,
            cursor,
        }));
        Ok(())
    }

    pub fn drag_to_cursor(&self) -> Result<(), WindowError> {
        let Some(state) = self.drag.get() else {
            return Ok(());
        };
        let mut cursor: POINT = unsafe { std::mem::zeroed() };
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err(native("GetCursorPos failed"));
        }
        self.set_frame(Frame {
            x: state.frame.x + (cursor.x - state.cursor.x),
            y: state.frame.y + (cursor.y - state.cursor.y),
            ..state.frame
        })
    }

    pub fn end_drag(&self) {
        self.drag.set(None);
    }

    pub fn begin_corner_resize(&self, min_width: u32, min_height: u32) -> Result<(), WindowError> {
        let mut cursor: POINT = unsafe { std::mem::zeroed() };
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err(native("GetCursorPos failed"));
        }
        let frame = self.frame()?;
        self.resize.set(Some(ResizeState {
            start: frame,
            start_cursor: cursor,
            min_width: min_width.max(200) as i32,
            min_height: min_height.max(200) as i32,
        }));
        Ok(())
    }

    pub fn update_corner_resize(&self) -> Result<(), WindowError> {
        let Some(state) = self.resize.get() else {
            return Ok(());
        };
        let mut cursor: POINT = unsafe { std::mem::zeroed() };
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return Err(native("GetCursorPos failed"));
        }
        let frame = Frame {
            x: state.start.x,
            y: state.start.y,
            width: (state.start.width as i32 + (cursor.x - state.start_cursor.x))
                .max(state.min_width) as u32,
            height: (state.start.height as i32 + (cursor.y - state.start_cursor.y))
                .max(state.min_height) as u32,
        };
        self.set_frame(frame)
    }

    pub fn end_corner_resize(&self) -> Result<(), WindowError> {
        self.resize.set(None);
        Ok(())
    }
}

impl WindowController for NativeWindow {
    fn begin_move(&self) {
        let _ = self.begin_drag();
    }

    fn begin_drag(&self) -> Result<(), WindowError> {
        self.begin_drag()
    }

    fn drag_to_cursor(&self) -> Result<(), WindowError> {
        self.drag_to_cursor()
    }

    fn end_drag(&self) {
        self.end_drag()
    }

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
        self.apply_layered_alpha(opacity);
        Ok(())
    }

    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        let mut style = self.ex_style();
        if enabled {
            style |= WS_EX_LAYERED as isize | WS_EX_TRANSPARENT as isize;
        } else {
            style &= !(WS_EX_TRANSPARENT as isize);
        }
        self.set_ex_style(style);
        // Changing the extended style drops the layered-window alpha; restore it.
        self.apply_layered_alpha(self.opacity.get());
        Ok(())
    }

    fn set_position(&self, x: i32, y: i32) -> Result<(), WindowError> {
        let rect = self.rect()?;
        let scale = self.scale();
        let frame = Frame {
            x,
            y,
            width: ((rect.right - rect.left) as f32 / scale).round() as u32,
            height: ((rect.bottom - rect.top) as f32 / scale).round() as u32,
        };
        self.set_frame(frame)
    }

    fn resize_keeping_top_left(&self, width: u32, height: u32) -> Result<(), WindowError> {
        // Win32 rectangles are already top-left based, so a size change keeps
        // the origin.
        self.set_size(width, height)
    }

    fn set_size(&self, width: u32, height: u32) -> Result<(), WindowError> {
        let frame = self.frame()?;
        self.set_frame(Frame {
            width,
            height,
            ..frame
        })
    }

    fn frame(&self) -> Result<Frame, WindowError> {
        let rect = self.rect()?;
        let scale = self.scale();
        Ok(Frame {
            x: (rect.left as f32 / scale).round() as i32,
            y: (rect.top as f32 / scale).round() as i32,
            width: ((rect.right - rect.left).max(1) as f32 / scale).round() as u32,
            height: ((rect.bottom - rect.top).max(1) as f32 / scale).round() as u32,
        })
    }

    fn show(&self) -> Result<(), WindowError> {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNA);
        }
        Ok(())
    }

    fn hide(&self) -> Result<(), WindowError> {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        Ok(())
    }
}
