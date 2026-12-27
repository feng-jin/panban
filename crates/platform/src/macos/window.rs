use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2_app_kit::{
    NSFloatingWindowLevel, NSNormalWindowLevel, NSView, NSWindow, NSWindowButton,
    NSWindowCollectionBehavior,
};
use raw_window_handle::RawWindowHandle;
use tracing::{debug, trace};

use crate::window::WindowError;

/// Below this the labels stop being readable; the settings slider never goes
/// lower, this is a second line of defence.
// Matches the product's 50% floor: below this the dark panel loses
// text/grid contrast on light desktops.
const MIN_OPACITY: f64 = 0.5;

/// A handle to the NSWindow behind a live GPUI window.
///
/// The reference is deliberately weak. GPUI owns the window, and a strong one
/// here would make the last release happen while our view is being dropped —
/// that is, inside the window teardown GPUI runs from an AppKit display cycle.
/// Releasing the last reference there tears down the view hierarchy while
/// AppKit is still walking it, which is how an `NSTouchBarFinderObservation`
/// double invalidation aborts the process.
pub struct NativeWindow {
    window: Weak<NSWindow>,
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
        Ok(Self {
            window: Weak::from_retained(&window),
        })
    }

    /// The live window, or an error once GPUI has released it.
    fn window(&self) -> Result<Retained<NSWindow>, WindowError> {
        self.window.load().ok_or(WindowError::NoNativeHandle)
    }

    pub fn make_frameless(&self) -> Result<(), WindowError> {
        let window = self.window()?;
        for button in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = window.standardWindowButton(button) {
                button.setHidden(true);
            }
        }
        // GPUI's TitlebarOptions and WindowOptions already own transparency,
        // title visibility and movability. Only the missing AppKit behavior is
        // applied here.
        // A desktop companion must not vanish when another app takes focus.
        window.setHidesOnDeactivate(false);
        Ok(())
    }
}

impl NativeWindow {
    pub(crate) fn set_always_on_top(&self, enabled: bool) -> Result<(), WindowError> {
        let window = self.window()?;
        if enabled {
            window.setLevel(NSFloatingWindowLevel);
            // Follow the user across Spaces and float over full-screen apps,
            // which is what a desktop companion is expected to do.
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        } else {
            window.setLevel(NSNormalWindowLevel);
            window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
        }
        debug!(enabled, level = window.level(), "applied always-on-top");
        Ok(())
    }

    pub(crate) fn set_opacity(&self, opacity: f32) -> Result<(), WindowError> {
        if !opacity.is_finite() {
            return Err(WindowError::Native(
                "opacity must be a finite number".into(),
            ));
        }
        let value = f64::from(opacity).clamp(MIN_OPACITY, 1.0);
        self.window()?.setAlphaValue(value);
        trace!(value, "applied window opacity");
        Ok(())
    }

    pub(crate) fn set_mouse_passthrough(&self, enabled: bool) -> Result<(), WindowError> {
        self.window()?.setIgnoresMouseEvents(enabled);
        debug!(enabled, "applied mouse passthrough");
        Ok(())
    }

    pub(crate) fn show(&self) -> Result<(), WindowError> {
        self.window()?.orderFrontRegardless();
        Ok(())
    }

    pub(crate) fn hide(&self) -> Result<(), WindowError> {
        self.window()?.orderOut(None);
        Ok(())
    }
}
