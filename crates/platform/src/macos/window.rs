use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{
    NSEvent, NSScreen, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowTitleVisibility,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::RawWindowHandle;
use tracing::debug;

use crate::window::{Frame, WindowController, WindowError};

/// `NSNormalWindowLevel`: participates in normal window ordering.
const NORMAL_LEVEL: NSWindowLevel = 0;
/// `NSFloatingWindowLevel`: stays above ordinary application windows.
const FLOATING_LEVEL: NSWindowLevel = 3;

/// Below this the labels stop being readable; the settings slider never goes
/// lower, this is a second line of defence.
const MIN_OPACITY: f64 = 0.2;

#[derive(Clone, Copy)]
struct ResizeState {
    start_frame: NSRect,
    start_mouse: NSPoint,
    min_width: f64,
    min_height: f64,
}

pub struct NativeWindow {
    window: Retained<NSWindow>,
    mtm: MainThreadMarker,
    resize: Cell<Option<ResizeState>>,
    drag: Cell<Option<DragState>>,
}

#[derive(Clone, Copy)]
struct DragState {
    frame: Frame,
    mouse: NSPoint,
}

impl NativeWindow {
    pub fn from_raw(raw: &RawWindowHandle) -> Result<Self, WindowError> {
        let RawWindowHandle::AppKit(handle) = raw else {
            return Err(WindowError::UnsupportedHandle("expected an AppKit NSView"));
        };
        let mtm = MainThreadMarker::new().ok_or(WindowError::NotMainThread)?;
        // SAFETY: `ns_view` is the live view GPUI attached to its NSWindow and
        // we only borrow it for the duration of this call.
        let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let window = view.window().ok_or(WindowError::NoNativeHandle)?;
        Ok(Self {
            window,
            mtm,
            drag: Cell::new(None),
            resize: Cell::new(None),
        })
    }

    fn screen_height(&self) -> f64 {
        NSScreen::mainScreen(self.mtm).map_or(0.0, |screen| screen.frame().size.height)
    }

    fn ns_rect_for(&self, frame: Frame) -> NSRect {
        let screen_height = self.screen_height();
        // `Frame` is top-left based; Cocoa wants the bottom-left origin, so the
        // height has to come off as well or every resize slides the window.
        NSRect::new(
            NSPoint::new(
                frame.x as f64,
                screen_height - frame.y as f64 - f64::from(frame.height),
            ),
            NSSize::new(f64::from(frame.width), f64::from(frame.height)),
        )
    }

    fn apply_frame(&self, frame: Frame) -> Result<(), WindowError> {
        let rect = self.ns_rect_for(frame);
        self.window.setFrame_display(rect, true);
        Ok(())
    }

    /// Clips the whole window (including GPUI's blurred backdrop) to a rounded
    /// rectangle so the frosted surface matches the card drawn inside it.
    pub fn set_corner_radius(&self, radius: f64) -> Result<(), WindowError> {
        // SAFETY: standard AppKit view/layer calls on the live window's content view.
        unsafe {
            let content_view: *mut AnyObject = msg_send![&*self.window, contentView];
            if content_view.is_null() {
                return Err(WindowError::NoNativeHandle);
            }
            let _: () = msg_send![content_view, setWantsLayer: Bool::YES];
            let layer: *mut AnyObject = msg_send![content_view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: radius];
                let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
            }
        }
        Ok(())
    }

    pub fn make_frameless(&self) -> Result<(), WindowError> {
        for button in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = self.window.standardWindowButton(button) {
                button.setHidden(true);
            }
        }
        self.window.setTitlebarAppearsTransparent(true);
        self.window
            .setTitleVisibility(NSWindowTitleVisibility::Hidden);
        // A desktop companion must not vanish when another app takes focus.
        self.window.setHidesOnDeactivate(false);
        self.window.setMovable(true);
        Ok(())
    }

    pub fn begin_corner_resize(&self, min_width: u32, min_height: u32) -> Result<(), WindowError> {
        self.resize.set(Some(ResizeState {
            start_frame: self.window.frame(),
            start_mouse: NSEvent::mouseLocation(),
            min_width: f64::from(min_width.max(200)),
            min_height: f64::from(min_height.max(200)),
        }));
        Ok(())
    }

    pub fn update_corner_resize(&self) -> Result<(), WindowError> {
        let Some(state) = self.resize.get() else {
            return Ok(());
        };
        let mouse = NSEvent::mouseLocation();
        let width =
            (state.start_frame.size.width + (mouse.x - state.start_mouse.x)).max(state.min_width);
        let height =
            (state.start_frame.size.height - (mouse.y - state.start_mouse.y)).max(state.min_height);
        // Keep the top-left corner anchored: Cocoa's origin is bottom-left.
        let top = state.start_frame.origin.y + state.start_frame.size.height;
        let rect = NSRect::new(
            NSPoint::new(state.start_frame.origin.x, top - height),
            NSSize::new(width, height),
        );
        self.window.setFrame_display(rect, true);
        Ok(())
    }

    pub fn end_corner_resize(&self) -> Result<(), WindowError> {
        self.resize.set(None);
        Ok(())
    }
}

impl WindowController for NativeWindow {
    fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError> {
        if enabled {
            self.window.setLevel(FLOATING_LEVEL);
            self.window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        } else {
            self.window.setLevel(NORMAL_LEVEL);
            self.window
                .setCollectionBehavior(NSWindowCollectionBehavior::Default);
        }
        debug!(
            enabled,
            level = self.window.level(),
            "applied always-on-top"
        );
        Ok(())
    }

    fn set_opacity(&self, opacity: f32) -> Result<(), WindowError> {
        let value = f64::from(opacity).clamp(MIN_OPACITY, 1.0);
        self.window.setAlphaValue(value);
        debug!(value, "applied window opacity");
        Ok(())
    }

    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        self.window.setIgnoresMouseEvents(enabled);
        debug!(enabled, "applied mouse passthrough");
        Ok(())
    }

    fn begin_move(&self) {
        use objc2_app_kit::NSApplication;
        let app = NSApplication::sharedApplication(self.mtm);
        if let Some(event) = app.currentEvent() {
            self.window.performWindowDragWithEvent(&event);
        }
    }

    fn begin_drag(&self) -> Result<(), WindowError> {
        let frame = self.frame()?;
        self.drag.set(Some(DragState {
            frame,
            mouse: NSEvent::mouseLocation(),
        }));
        Ok(())
    }

    fn drag_to_cursor(&self) -> Result<(), WindowError> {
        let Some(state) = self.drag.get() else {
            return Ok(());
        };
        let mouse = NSEvent::mouseLocation();
        // Cocoa y grows upwards; our Frame y grows downwards.
        let frame = Frame {
            x: state.frame.x + (mouse.x - state.mouse.x).round() as i32,
            y: state.frame.y - (mouse.y - state.mouse.y).round() as i32,
            ..state.frame
        };
        self.apply_frame(frame)
    }

    fn end_drag(&self) {
        self.drag.set(None);
    }

    fn set_position(&self, x: i32, y: i32) -> Result<(), WindowError> {
        let mut frame = self.frame()?;
        frame.x = x;
        frame.y = y;
        self.apply_frame(frame)
    }

    fn set_size(&self, width: u32, height: u32) -> Result<(), WindowError> {
        let mut frame = self.frame()?;
        frame.width = width;
        frame.height = height;
        self.apply_frame(frame)
    }

    fn resize_keeping_top_left(&self, width: u32, height: u32) -> Result<(), WindowError> {
        let mut frame = self.frame()?;
        frame.width = width;
        frame.height = height;
        self.apply_frame(frame)
    }

    fn frame(&self) -> Result<Frame, WindowError> {
        let rect = self.window.frame();
        let screen_height = self.screen_height();
        Ok(Frame {
            x: rect.origin.x.round() as i32,
            y: (screen_height - (rect.origin.y + rect.size.height)).round() as i32,
            width: rect.size.width.max(1.0).round() as u32,
            height: rect.size.height.max(1.0).round() as u32,
        })
    }

    fn show(&self) -> Result<(), WindowError> {
        self.window.orderFrontRegardless();
        Ok(())
    }

    fn hide(&self) -> Result<(), WindowError> {
        self.window.orderOut(None);
        Ok(())
    }
}
