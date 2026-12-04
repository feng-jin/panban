//! Window chrome shared by the floating, detail and settings windows.
//!
//! Each of them adopts the native window the same way (GPUI's window minus the
//! AppKit buttons, rounded to the panel radius) and opens through a transparent
//! title bar. Keeping that in one place means a fix to one window's chrome is a
//! fix to all three.

use gpui_kit::*;
use panban_platform::{NativeWindow, WindowController};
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
///
/// The floating window stays above other apps, so its buttons receive clicks
/// while another app is active. GPUI's `Window::activate_window` makes the
/// window key and orders it front *inside this app*, but macOS keeps a
/// background app's window behind the app the user is looking at — which is
/// how Settings could open underneath the browser and stay there no matter how
/// often the gear was clicked. Activating the app first and ordering the window
/// front regardless is what actually surfaces it; the window-level ordering is
/// also what puts it above PanBan's own floating window.
pub fn present(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
    match NativeWindow::new(&*window) {
        Ok(native) => {
            if let Err(error) = native.show() {
                warn!(%error, "failed to order the window to the front");
            }
        }
        // Adopting can fail on a platform without the expected handle; the app
        // activation above still raised the window as far as GPUI could.
        Err(error) => warn!(%error, "failed to adopt the window to order it front"),
    }
}

/// The transparent, frameless title bar every window opens with.
pub fn titlebar(title: &str) -> TitlebarOptions {
    TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: true,
        traffic_light_position: None,
    }
}
