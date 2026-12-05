//! Window chrome shared by the floating, detail and settings windows.
//!
//! Each window adopts its native handle the same way (GPUI's window minus the
//! AppKit buttons, rounded to the panel radius) and opens through a transparent
//! title bar. Keeping that in one place means a fix to one window's chrome is a
//! fix to every window.

use gpui_kit::*;
use panban_platform::NativeWindow;
use tracing::warn;

/// Adopts the native window behind a live GPUI window and applies the chrome
/// every PanBan window shares.
///
/// `name` only labels the log line; a window that cannot adopt its native
/// handle still renders, it just keeps the system title bar.
pub fn adopt(window: &mut Window, radius: f32, name: &str) -> Option<NativeWindow> {
    match NativeWindow::new(&*window) {
        Ok(native) => {
            if let Err(error) = native.make_frameless() {
                warn!(%error, window = name, "failed to hide the native window chrome");
            }
            if let Err(error) = native.set_corner_radius(f64::from(radius)) {
                warn!(%error, window = name, "failed to round the native window");
            }
            Some(native)
        }
        Err(error) => {
            warn!(%error, window = name, "failed to adopt the native window");
            None
        }
    }
}

/// Brings a live window to the user, also when PanBan is not the frontmost app.
/// GPUI's platform backend orders the window front after the application is
/// activated, so presenting a window does not need a raw native handle.
pub fn present(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
}

/// The transparent, frameless title bar every window opens with.
pub fn titlebar(title: &str) -> TitlebarOptions {
    TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: true,
        traffic_light_position: None,
    }
}
