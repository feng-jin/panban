//! The floating watchlist window: the product's front door.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_state::{PanBanApp, UiRequest};
use panban_watchlist::Symbol;

use crate::drag::DragState;
use crate::metrics::MainLayout;
use tracing::{error, info, warn};

mod gesture;
mod list;
mod preview;
mod strip;

/// How long a row takes to slide into its new slot after a drop.
pub(super) const REORDER_ANIMATION: Duration = Duration::from_millis(180);

pub struct MainWindow {
    app: Entity<PanBanApp>,
    profile_compact: bool,

    /// Tracks the watchlist scroll offset so the insertion line and the drop
    /// index are computed in content coordinates.
    scroll: ScrollHandle,
    /// Everything the row drag mutates, kept together so the preview, the
    /// insertion line, auto-scroll and the FLIP slide stay in step.
    drag: DragState,
    drag_cancel_seen: u64,
    status_expanded: bool,
    /// Row count at the last frame, so a stock that was just added can be
    /// scrolled into view without the state telling the view to.
    row_count: usize,
    /// One tab stop per watchlist row, keyed by symbol so the handle follows
    /// the stock across reorders. Created when a row first renders, dropped
    /// when the stock leaves the list. The subscription scrolls the row into
    /// view when Tab reaches one that is off screen.
    row_focus: HashMap<Symbol, (FocusHandle, Subscription)>,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Adopt the native window and apply the persisted settings. The handle
        // is keyed to this GPUI window and dropped when the window closes.
        if let Some(native) = crate::window_shell::adopt(window, "main") {
            let handle = window.window_handle();
            app.update(cx, |app, _| app.attach_main_window(native, handle));
        }

        // A window rebuilt while the floating window was hidden stays hidden:
        // changing the density profile is not a request to show it.
        if app.read(cx).is_hidden() {
            app.update(cx, |app, cx| app.hide_main_window(cx));
        }

        // The floating window is hidden, never destroyed: the tray entry and the
        // global hotkey must be able to bring it back. This also keeps the
        // adopted native handle valid for the lifetime of the GPUI window.
        let hide_on_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            hide_on_close.update(cx, |app, cx| app.hide_main_window(cx));
            false
        });

        let initial_bounds = window.bounds();
        app.update(cx, |app, cx| app.record_frame(initial_bounds, cx));
        let drag_cancel_seen = app.read(cx).drag_cancel;

        let bounds_app = app.clone();
        let bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let bounds = window.bounds();
            bounds_app.update(cx, |app, cx| app.record_frame(bounds, cx));
        });
        let observe = cx.observe(&app, |this, app, cx| {
            if app.read(cx).watchlist.is_empty() {
                this.status_expanded = false;
            }
            let cancel = app.read(cx).drag_cancel;
            if cancel != this.drag_cancel_seen {
                this.drag_cancel_seen = cancel;
                this.cancel_drag(cx);
            }
            // A stock that was just added is appended to the list, so bring it
            // into view; otherwise adding to a long list looks like nothing
            // happened.
            let count = app.read(cx).watchlist.len();
            if this.row_count > 0 && count > this.row_count {
                this.scroll.scroll_to_item(count - 1);
            }
            this.row_count = count;
            // The state cannot open a window, so it queues requests; a hidden
            // window does not render, hence the deferred drain as well.
            let entity = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = entity.update(cx, |this, cx| this.drain_ui_requests(cx));
            });
            cx.notify();
        });
        // Read before the entity is moved into the struct.
        let row_count = app.read(cx).watchlist.len();
        let profile_compact = app.read(cx).settings.compact;
        Self {
            app,
            profile_compact,
            scroll: ScrollHandle::new(),
            drag: DragState::default(),
            drag_cancel_seen,
            status_expanded: false,
            row_count,
            row_focus: HashMap::new(),
            _observe: observe,
            _subscriptions: vec![bounds],
        }
    }
}

/// Height a density profile starts at: exactly two rows, with the rest of the
/// list scrolling inside the window.
///
/// This is a default, not an invariant. The window is resizable, so a height the
/// user dragged is theirs: it lives in the window frame, is restored on the next
/// launch, and no watchlist change may write this default back over it.
fn default_height(app: &PanBanApp) -> u32 {
    MainLayout::for_compact(app.settings.compact).window_height()
}

/// Height a restored frame opens at.
///
/// A saved frame is the user's last word on size, so it wins over the profile
/// default; the profile minimum stays a floor so a frame saved under the other
/// density profile cannot reopen the window squashed.
fn restored_height(stored: Option<u32>, default_height: u32, min_height: f32) -> f32 {
    stored
        .map(|height| height as f32)
        .unwrap_or(default_height as f32)
        .max(min_height)
}

/// Height carried into the new density profile. A height that still matches the
/// previous profile's default follows the new default; a user-dragged height is
/// preserved and only lifted to the new minimum.
fn reopened_height(current: Bounds<Pixels>, previous: MainLayout, next: MainLayout) -> f32 {
    let height = f32::from(current.size.height);
    if (height - previous.window_height() as f32).abs() < 1.0 {
        next.window_height() as f32
    } else {
        height.max(next.min_height)
    }
}

impl MainWindow {
    /// Performs the window-level actions the state queued for it.
    fn drain_ui_requests(&mut self, cx: &mut Context<Self>) {
        while let Some(request) = self.app.update(cx, |app, _| app.take_ui_request()) {
            match request {
                UiRequest::RecreateMainWindow => self.recreate_main_window(cx),
                UiRequest::OpenSettings => {
                    let app = self.app.clone();
                    cx.defer(move |cx| crate::settings_window::show(app, cx));
                }
                UiRequest::OpenSettingsAbout => {
                    let app = self.app.clone();
                    cx.defer(move |cx| crate::settings_window::show_about(app, cx));
                }
                UiRequest::OpenSearch => {
                    let app = self.app.clone();
                    cx.defer(move |cx| crate::search_window::show(app, cx));
                }
            }
        }
    }

    /// Rebuilds the floating window for a density change.
    ///
    /// `Window::resize` changes the content size, but this GPUI version has no
    /// public setter for the window origin. Recreating at right-edge-anchored
    /// bounds preserves that anchor without adding a native geometry API. The
    /// width comes from the profile the user is switching to, so their custom
    /// width survives a round trip, and the height they dragged survives it too:
    /// the profile only supplies the floor.
    fn recreate_main_window(&mut self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        let (compact, width, handle) = {
            let state = app.read(cx);
            (
                state.settings.compact,
                state.remembered_width(),
                state.main_window_handle(),
            )
        };
        let Some(handle) = handle else {
            return;
        };
        let Ok(current) = handle.update(cx, |_, window, _| window.bounds()) else {
            return;
        };
        let layout = MainLayout::for_compact(compact);
        let previous_layout = MainLayout::for_compact(self.profile_compact);
        let width = width.clamp(layout.min_width, layout.width.max(layout.min_width));
        let new_size = size(
            px(width),
            px(reopened_height(current, previous_layout, layout)),
        );
        let displays: Vec<Bounds<Pixels>> = cx
            .displays()
            .iter()
            .map(|display| display.visible_bounds())
            .collect();
        let target = clamp_reopened_bounds(current, new_size, &displays);
        cx.defer(move |cx| {
            if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
                warn!(%error, "failed to close the floating window for a density change");
                return;
            }
            crate::main_window::open(app.clone(), Some(target), false, cx);
        });
    }
}

/// Keeps the right edge anchored when the density profile changes, then
/// clamps the proposed frame to the display containing the window. Reopening at
/// these bounds is how the app avoids a second native geometry API.
fn clamp_reopened_bounds(
    current: Bounds<Pixels>,
    new_size: Size<Pixels>,
    displays: &[Bounds<Pixels>],
) -> Bounds<Pixels> {
    let center_x = f32::from(current.origin.x) + f32::from(current.size.width) * 0.5;
    let center_y = f32::from(current.origin.y) + f32::from(current.size.height) * 0.5;
    let display = displays
        .iter()
        .find(|display| {
            center_x >= f32::from(display.origin.x)
                && center_x <= f32::from(display.origin.x + display.size.width)
                && center_y >= f32::from(display.origin.y)
                && center_y <= f32::from(display.origin.y + display.size.height)
        })
        .or_else(|| displays.first());

    let proposed_x = f32::from(current.origin.x + current.size.width) - f32::from(new_size.width);
    let proposed_y = f32::from(current.origin.y);
    let Some(display) = display else {
        return Bounds::new(point(px(proposed_x), px(proposed_y)), new_size);
    };

    let margin = 28.0;
    let min_x = f32::from(display.origin.x) + margin;
    let max_x =
        f32::from(display.origin.x + display.size.width) - f32::from(new_size.width) - margin;
    let min_y = f32::from(display.origin.y) + margin;
    let max_y =
        f32::from(display.origin.y + display.size.height) - f32::from(new_size.height) - margin;
    Bounds::new(
        point(
            px(proposed_x.clamp(min_x, max_x.max(min_x))),
            px(proposed_y.clamp(min_y, max_y.max(min_y))),
        ),
        new_size,
    )
}

/// A one-line warning strip above the list: click-through is on, or the
/// global hotkey failed to register. Both say the same thing the same way.
fn warning_banner(layout: MainLayout, cx: &App, message: impl Into<SharedString>) -> Div {
    div()
        .mx(px((layout.body_side * 0.67).max(2.0)))
        .mb(px((layout.body_side * 0.67).max(2.0)))
        .px(px(layout.body_side + 2.0))
        .py(px((layout.row * 0.15).max(4.0)))
        .rounded(px(layout.row_radius + 1.0))
        .bg(cx.theme().warning)
        .text_size(rems(layout.warning_rem))
        .text_color(cx.theme().warning_foreground)
        .child(message.into())
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_ui_requests(cx);
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let rows = Self::rows(self.app.read(cx));
        let passthrough = self.app.read(cx).settings.passthrough;
        let hotkey_label = self.app.read(cx).hotkey_label.clone();
        let hotkey_error = self.app.read(cx).hotkey_error.clone();

        let mut body = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .px(px(layout.body_side))
            .pb(px(layout.body_bottom))
            .gap(px((layout.body_side * 0.33).max(1.0)));

        if let Some(detail) = self.status_detail(layout, cx) {
            body = body.child(detail);
        }
        // A write failure and the six-second undo affordance share one
        // transient slot: stacking both in the two-row compact window would
        // leave no list at all. The error wins until it is dismissed or the
        // next write starts.
        if let Some(error) = self.watchlist_error_banner(layout, cx) {
            body = body.child(error);
        } else if let Some(undo) = self.undo_banner(layout, cx) {
            body = body.child(undo);
        }

        if passthrough {
            let message = format!("鼠标穿透中 · 按 {hotkey_label} 恢复");
            body = body.child(warning_banner(layout, cx, message));
        }
        if let Some(error) = hotkey_error {
            body = body.child(warning_banner(layout, cx, error));
        }

        body = body.child(self.list(window, layout, rows, cx));

        // The strip carries only status and the add action. All remaining
        // window commands stay in the tray menu.
        let main_panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(layout.radius))
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(self.drag_strip(layout, cx))
            .child(body);

        div()
            .id("main-root")
            .size_full()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .child(main_panel)
            .with_animation(
                "main-panel-enter",
                Animation::new(crate::window_shell::PANEL_ENTER).with_easing(ease_out_quint()),
                |panel, delta| panel.opacity(delta),
            )
    }
}

pub fn open(
    app: Entity<PanBanApp>,
    requested_bounds: Option<Bounds<Pixels>>,
    focus: bool,
    cx: &mut App,
) {
    let layout = MainLayout::for_compact(app.read(cx).settings.compact);
    let window_size = size(px(layout.width), px(default_height(app.read(cx)) as f32));
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let stored = app.read(cx).stored_main_window.filter(|window| {
        panban_state::frame_is_reachable(
            window,
            &displays,
            layout.min_width as u32,
            layout.min_height as u32,
        )
    });
    // The preset width is the default ceiling; a user who narrowed the window
    // (down to the profile minimum) keeps that width across restarts.
    let saved_width = stored
        .as_ref()
        .map(|window| window.width as f32)
        .filter(|width| *width >= layout.min_width && *width <= layout.width)
        .unwrap_or(layout.width);
    // Both dimensions belong to the frame the user left behind; the profile only
    // supplies the default when nothing was saved. Forcing the two-row default
    // here is what used to throw a dragged height away on the next launch.
    let saved_height = restored_height(
        stored.map(|window| window.height),
        default_height(app.read(cx)),
        layout.min_height,
    );
    let bounds = match stored {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(saved_width), px(saved_height)),
        ),
        None => match cx.primary_display() {
            Some(display) => {
                let visible = display.visible_bounds();
                Bounds::new(
                    point(
                        visible.origin.x + visible.size.width - window_size.width - px(28.0),
                        visible.origin.y + px(28.0),
                    ),
                    window_size,
                )
            }
            None => Bounds::centered(None, window_size, cx),
        },
    };

    let bounds = requested_bounds.unwrap_or(bounds);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(crate::window_shell::titlebar(panban_platform::WINDOW_TITLE)),
        kind: WindowKind::Normal,
        focus,
        show: true,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Transparent,
        // The live window cannot change its minimum size after creation, so
        // always allow the compact minimum; the standard profile is a
        // recommended size, not a hard floor.
        window_min_size: Some(size(
            px(MainLayout::COMPACT.min_width),
            px(MainLayout::COMPACT.min_height),
        )),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    });
    // The view adopts the native window and registers its own handle while the
    // build closure runs, so the outcome only decides the log line.
    cx.spawn(async move |_| match opened.await {
        Ok(_) => info!("main window opened"),
        Err(error) => error!(%error, "failed to open the main window"),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{clamp_reopened_bounds, reopened_height, restored_height};
    use crate::metrics::MainLayout;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn density_toggle_keeps_the_right_edge_inside_the_display() {
        let display = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let compact = Bounds::new(point(px(1742.0), px(58.0)), size(px(150.0), px(126.0)));
        let standard = clamp_reopened_bounds(compact, size(px(248.0), px(162.0)), &[display]);
        assert_eq!(f32::from(standard.origin.x), 1644.0);
        assert_eq!(f32::from(standard.origin.y), 58.0);
        let back = clamp_reopened_bounds(standard, size(px(150.0), px(126.0)), &[display]);
        assert_eq!(f32::from(back.origin.x), 1742.0);
    }

    #[test]
    fn a_window_at_the_screen_edge_is_pulled_back_inside() {
        let display = Bounds::new(point(px(0.0), px(0.0)), size(px(1440.0), px(900.0)));
        let current = Bounds::new(point(px(1400.0), px(10.0)), size(px(150.0), px(126.0)));
        let moved = clamp_reopened_bounds(current, size(px(248.0), px(162.0)), &[display]);
        let right = f32::from(moved.origin.x) + f32::from(moved.size.width);
        assert!(
            right <= 1440.0,
            "the window stays on screen, right edge {right}"
        );
        assert!(f32::from(moved.origin.y) >= 28.0);
    }

    #[test]
    fn a_dragged_height_survives_restarts_and_list_changes() {
        let profile = MainLayout::COMPACT;
        // A height the user chose wins over the two-row default.
        assert_eq!(
            restored_height(Some(320), profile.window_height(), profile.min_height),
            320.0
        );
        // Nothing saved yet: the profile default applies.
        assert_eq!(
            restored_height(None, profile.window_height(), profile.min_height),
            profile.window_height() as f32
        );
        // A frame below the profile floor is lifted, never honoured.
        assert_eq!(
            restored_height(Some(40), profile.window_height(), profile.min_height),
            profile.min_height
        );

        // A density change keeps a user-dragged height and lifts only its floor.
        let compact = Bounds::new(point(px(0.0), px(0.0)), size(px(150.0), px(300.0)));
        assert_eq!(
            reopened_height(compact, MainLayout::COMPACT, MainLayout::STANDARD),
            300.0
        );
        let squashed = Bounds::new(point(px(0.0), px(0.0)), size(px(150.0), px(60.0)));
        assert_eq!(
            reopened_height(squashed, MainLayout::COMPACT, MainLayout::STANDARD),
            MainLayout::STANDARD.min_height
        );
    }

    #[test]
    fn default_height_follows_density_in_both_directions() {
        let compact = Bounds::new(
            point(px(0.0), px(0.0)),
            size(
                px(MainLayout::COMPACT.width),
                px(MainLayout::COMPACT.window_height() as f32),
            ),
        );
        let standard_height = reopened_height(compact, MainLayout::COMPACT, MainLayout::STANDARD);
        assert_eq!(standard_height, MainLayout::STANDARD.window_height() as f32);
        let standard = Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(MainLayout::STANDARD.width), px(standard_height)),
        );
        assert_eq!(
            reopened_height(standard, MainLayout::STANDARD, MainLayout::COMPACT),
            MainLayout::COMPACT.window_height() as f32
        );
    }
}
