//! The floating watchlist window: the product's front door.

use std::collections::HashMap;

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
    /// Row count at the last frame, so a stock that was just added can be
    /// scrolled into view without the state telling the view to.
    row_count: usize,
    /// Last observed order, shared by drag, keyboard and context-menu moves.
    row_order: Vec<Symbol>,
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
        } else {
            app.update(cx, |app, cx| {
                app.window_error = Some("主窗口无法接管系统窗口，部分交互可能不可用".into());
                cx.notify();
            });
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
        // The panel owns deactivation. The main window loses key status
        // before AppKit finishes making a new panel key.
        let appearance = cx.observe_window_appearance(window, |_, _, cx| crate::theme::install(cx));
        let observe = cx.observe(&app, |this, app, cx| {
            let cancel = app.read(cx).drag_cancel;
            if cancel != this.drag_cancel_seen {
                this.drag_cancel_seen = cancel;
                this.cancel_drag(cx);
                if let Some(main) = app.read(cx).main_window_handle() {
                    cx.defer(move |cx| {
                        let _ = main.update(cx, |_, w, cx| cx.stop_active_drag(w));
                    });
                }
            }
            // Add and undo select their own symbol. A restored row can be
            // anywhere in the list, so don't scroll blindly to the last row.
            let state = app.read(cx);
            let count = state.watchlist.len();
            if this.row_count > 0
                && count > this.row_count
                && let Some(symbol) = state.detail.symbol.as_ref()
                && let Some(index) = this.row_index(symbol, cx)
            {
                this.scroll.scroll_to_item(index);
            }
            this.row_count = count;
            let order = app.read(cx).symbols();
            let previous_order = std::mem::replace(&mut this.row_order, order);
            if previous_order.len() == this.row_order.len() && previous_order != this.row_order {
                this.animate_reorder(&previous_order, cx);
            }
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
        let row_order = app.read(cx).symbols();
        let profile_compact = app.read(cx).settings.compact;
        let drain_view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = drain_view.update(cx, |this, cx| this.drain_ui_requests(cx));
        });
        Self {
            app,
            profile_compact,
            scroll: ScrollHandle::new(),
            drag: DragState::default(),
            drag_cancel_seen,
            row_count,
            row_order,
            row_focus: HashMap::new(),
            _observe: observe,
            _subscriptions: vec![bounds, appearance],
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
                UiRequest::ClosePanel(handle) => crate::window_shell::remove_panel(handle, cx),
                UiRequest::OpenSettings => crate::settings_window::show(self.app.clone(), cx),
                UiRequest::OpenSettingsAbout => {
                    crate::settings_window::show_about(self.app.clone(), cx)
                }
                UiRequest::OpenSearch => crate::search_window::show(self.app.clone(), cx),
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
        let width = width.max(layout.min_width);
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

    let margin = 0.0;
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

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let rows = Self::rows(self.app.read(cx));
        let body = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .px(px(layout.body_side))
            .pb(px(layout.body_bottom))
            .child(self.list(window, layout, rows, cx));

        let main_panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(layout.radius))
            .bg(crate::theme::watch_background(cx))
            .overflow_hidden()
            .child(self.drag_strip(layout, cx))
            .child(body)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(layout.radius))
                    .border_1()
                    .border_color(cx.theme().border),
            );

        div()
            .id("main-root")
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if this.app.read(cx).panel_kind() != Some(panban_state::PanelKind::Detail) {
                        return;
                    }
                    // A quote row will switch or toggle the chart on click. A tap
                    // on the grip or the unused space below the list just closes it.
                    let bounds = this.scroll.bounds();
                    let bottom = bounds.origin.y
                        + this.scroll.offset().y
                        + px(layout.row_step() * this.row_count as f32);
                    if !bounds.contains(&event.position) || event.position.y >= bottom {
                        this.app.update(cx, |app, cx| app.dismiss_panel(cx));
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .child(main_panel)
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
    // Changing defaults must not discard a user's saved size.
    let saved_width = stored
        .as_ref()
        .map(|window| window.width as f32)
        .filter(|width| *width >= layout.min_width)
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
        show: !app.read(cx).is_hidden(),
        is_movable: true,
        is_resizable: true,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(size(px(layout.min_width), px(layout.min_height))),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let error_app = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    });
    // The view adopts the native window and registers its own handle while the
    // build closure runs, so the outcome only decides the log line.
    cx.spawn(async move |cx| match opened.await {
        Ok(_) => info!("main window opened"),
        Err(error) => {
            error!(%error, "failed to open the main window");
            cx.update(|cx| {
                error_app.update(cx, |app, cx| {
                    app.window_error = Some("主窗口打开失败，请重启桌面端".into());
                    cx.notify();
                });
            });
        }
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
        assert_eq!(f32::from(moved.origin.y), 10.0);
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
        let squashed = Bounds::new(point(px(0.0), px(0.0)), size(px(150.0), px(44.0)));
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
