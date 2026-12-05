use objc2::MainThreadMarker;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSFloatingWindowLevel, NSNormalWindowLevel, NSView, NSWindow, NSWindowButton,
    NSWindowCollectionBehavior,
};
use raw_window_handle::RawWindowHandle;
use tracing::{debug, trace};

use crate::window::{WindowController, WindowError};

/// Below this the labels stop being readable; the settings slider never goes
/// lower, this is a second line of defence.
// Matches the product's 50% floor: below this the dark panel loses
// text/grid contrast on light desktops.
const MIN_OPACITY: f64 = 0.5;

pub struct NativeWindow {
    window: Retained<NSWindow>,
}

impl NativeWindow {
    pub fn from_raw(raw: &RawWindowHandle) -> Result<Self, WindowError> {
        let RawWindowHandle::AppKit(handle) = raw else {
            return Err(WindowError::UnsupportedHandle("expected an AppKit NSView"));
        };
        if MainThreadMarker::new().is_none() {
            return Err(WindowError::NotMainThread);
        }
        // SAFETY: `ns_view` is the live view GPUI attached to its NSWindow and
        // we only borrow it for the duration of this call.
        let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let window = view.window().ok_or(WindowError::NoNativeHandle)?;
        Ok(Self { window })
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
            if layer.is_null() {
                return Err(WindowError::Native(
                    "the content view has no backing layer".into(),
                ));
            }
            let _: () = msg_send![layer, setCornerRadius: radius];
            let _: () = msg_send![layer, setMasksToBounds: Bool::YES];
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
        // GPUI's TitlebarOptions and WindowOptions already own transparency,
        // title visibility and movability. Only the missing AppKit behavior is
        // applied here.
        // A desktop companion must not vanish when another app takes focus.
        self.window.setHidesOnDeactivate(false);
        Ok(())
    }
}

impl WindowController for NativeWindow {
    fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError> {
        if enabled {
            self.window.setLevel(NSFloatingWindowLevel);
            // Follow the user across Spaces and float over full-screen apps,
            // which is what a desktop companion is expected to do.
            self.window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        } else {
            self.window.setLevel(NSNormalWindowLevel);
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
        if !opacity.is_finite() {
            return Err(WindowError::Native(
                "opacity must be a finite number".into(),
            ));
        }
        let value = f64::from(opacity).clamp(MIN_OPACITY, 1.0);
        self.window.setAlphaValue(value);
        trace!(value, "applied window opacity");
        Ok(())
    }

    fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        self.window.setIgnoresMouseEvents(enabled);
        debug!(enabled, "applied mouse passthrough");
        Ok(())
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
