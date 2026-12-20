//! Window chrome shared by the floating, detail and settings windows.
//!
//! Each window adopts its native handle the same way (GPUI's window minus the
//! AppKit buttons, rounded to the panel radius) and opens through a transparent
//! title bar. Keeping that in one place means a fix to one window's chrome is a
//! fix to every window.

use std::time::Duration;

use gpui_kit::*;
use panban_platform::NativeWindow;
use panban_state::PanBanApp;
use tracing::{debug, warn};

pub(crate) use crate::search_window::adjacent_bounds;

pub const PANEL_ENTER: Duration = Duration::from_millis(120);

/// Adopts the native window behind a live GPUI window and applies the chrome
/// every PanBan window shares.
///
/// Only standard AppKit window attributes are set here. The rounded corners are
/// drawn by the surface itself: GPUI Kit resolves window radii for client
/// decorated windows with `window_corner_radii`, and masking the content view's
/// layer instead would fight the blur subview GPUI manages for a blurred
/// window background.
///
/// `name` only labels the log line; a window that cannot adopt its native
/// handle still renders, it just keeps the system title bar.
pub fn adopt(window: &mut Window, name: &str) -> Option<NativeWindow> {
    match NativeWindow::new(&*window) {
        Ok(native) => {
            if let Err(error) = native.make_frameless() {
                warn!(%error, window = name, "failed to hide the native window chrome");
            }
            Some(native)
        }
        Err(error) => {
            warn!(%error, window = name, "failed to adopt the native window");
            None
        }
    }
}

/// Removes a window after the current display cycle.
///
/// Tearing a window down from inside an event handler makes AppKit invalidate a
/// touch-bar observation it has already dropped, which raises `NSRangeException`
/// and kills the process. Deferring the removal by one tick keeps the teardown
/// out of the cycle that is still walking the view tree. Every user-driven
/// close goes through here.
pub fn close_later(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    debug!(?handle, "closing the window on the next tick");
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    });
}

/// Closes an explicitly dismissed panel and focuses another live PanBan window.
/// Passive dismissal on outside clicks uses `close_later` so focus stays where
/// the user clicked.
pub fn close_later_and_refocus(window: &Window, app: Entity<PanBanApp>, cx: &mut App) {
    let handle = window.window_handle();
    let closing_id = handle.window_id();
    let target = {
        let app = app.read(cx);
        let main = (!app.is_hidden())
            .then(|| app.main_window_handle())
            .flatten();
        [
            app.settings_window(),
            app.detail_window(),
            app.search_window(),
            main,
        ]
        .into_iter()
        .flatten()
        .find(|candidate| candidate.window_id() != closing_id)
    };
    debug!(
        ?handle,
        "closing the panel on the next tick and restoring focus"
    );
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        if let Some(target) = target {
            let _ = target.update(cx, |_, window, _| window.activate_window());
        }
    });
}

/// Brings a live window to the user, also when PanBan is not the frontmost app.
/// GPUI's platform backend orders the window front after the application is
/// activated, so presenting a window does not need a raw native handle.
pub fn present(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
}

/// Height of the in-window title bar the panel views draw themselves.
pub const HEADER_HEIGHT: f32 = 40.0;

/// The options every panel window opens with: frameless blur, no resize, and
/// the window owning its own title bar drag. Resizable panels override those
/// fields with struct update syntax.
///
/// `floating` says the panel belongs to a window that sits above other apps:
/// the level is part of the window's creation, so it never needs a native
/// `setLevel` right after the window opens.
pub fn panel_options(title: &str, bounds: Bounds<Pixels>, floating: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(titlebar(title)),
        kind: if floating {
            WindowKind::Floating
        } else {
            WindowKind::Normal
        },
        focus: true,
        show: true,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_owns_titlebar_drag: true,
        ..Default::default()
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
