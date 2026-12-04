//! The floating watchlist window: the product's front door.

use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_state::{PanBanApp, UiRequest};

use crate::drag::DragState;
use crate::metrics::MainLayout;
use crate::theme;

mod chrome;
mod gesture;
mod list;
mod menu;
mod preview;

/// How long a row takes to slide into its new slot after a drop.
pub(super) const REORDER_ANIMATION: Duration = Duration::from_millis(180);

pub struct MainWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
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
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx
            .new(|cx| InputState::new(window, cx).placeholder("输入名称或代码，如 茅台 / 600519"));
        let subscription =
            cx.subscribe(&input, |this, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let query = state.read(cx).value().to_string();
                    this.app.update(cx, |app, cx| app.search(query, cx));
                }
                InputEvent::PressEnter { .. } => {
                    let first = this.app.read(cx).search.hits.first().cloned();
                    if let Some(hit) = first {
                        this.app.update(cx, |app, cx| app.add_symbol(&hit, cx));
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            });

        // Adopt the native window and apply the persisted settings. The handle
        // is keyed to this GPUI window and dropped when the window closes.
        let layout = MainLayout::for_compact(app.read(cx).settings.compact);
        if let Some(native) = crate::window_shell::adopt(window, layout.radius, "main") {
            let handle = window.window_handle();
            app.update(cx, |app, _| app.attach_main_window(native, handle));
        }

        // The floating window is hidden, never destroyed: the tray entry and the
        // global hotkey must be able to bring it back. This also keeps the
        // adopted native handle valid for the lifetime of the GPUI window.
        let hide_on_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            hide_on_close.update(cx, |app, _| app.hide_main_window());
            false
        });

        let initial_bounds = window.bounds();
        app.update(cx, |app, _| app.record_frame(initial_bounds));
        let drag_cancel_seen = app.read(cx).drag_cancel;

        let bounds_app = app.clone();
        let bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let bounds = window.bounds();
            bounds_app.update(cx, |app, _| app.record_frame(bounds));
        });
        let observe = cx.observe(&app, |this, app, cx| {
            let cancel = app.read(cx).drag_cancel;
            if cancel != this.drag_cancel_seen {
                this.drag_cancel_seen = cancel;
                this.cancel_drag(cx);
            }
            // A stock that was just added is appended to the list, so bring it
            // into view; otherwise adding to a long list looks like nothing
            // happened.
            let count = app.read(cx).watchlist.len();
            if count > this.row_count {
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
        Self {
            app,
            input,
            scroll: ScrollHandle::new(),
            drag: DragState::default(),
            drag_cancel_seen,
            row_count,
            _observe: observe,
            _subscriptions: vec![subscription, bounds],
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

/// Height carried into the new density profile: the user's current height, lifted
/// to the new profile's minimum when the old profile allowed a shorter window.
fn reopened_height(current: Bounds<Pixels>, layout: MainLayout) -> f32 {
    f32::from(current.size.height).max(layout.min_height)
}

impl MainWindow {
    /// Performs the window-level actions the state queued for it.
    fn drain_ui_requests(&mut self, cx: &mut Context<Self>) {
        while let Some(request) = self.app.update(cx, |app, _| app.take_ui_request()) {
            match request {
                UiRequest::RecreateMainWindow => self.recreate_main_window(cx),
                UiRequest::OpenSettings => {
                    let app = self.app.clone();
                    cx.defer(move |cx| {
                        if let Err(error) = crate::settings_window::show(app, cx) {
                            tracing::warn!(%error, "failed to open settings window");
                        }
                    });
                }
                UiRequest::FocusSearch => {
                    // The tray opened the overlay; nothing else can put the
                    // caret in its field without borrowing this window.
                    let handle = self.app.read(cx).main_window_handle();
                    let focus = self.input.read(cx).focus_handle(cx);
                    cx.defer(move |cx| {
                        if let Some(handle) = handle {
                            let _ = handle.update(cx, |_, window, cx| window.focus(&focus, cx));
                        }
                    });
                }
            }
        }
    }

    /// Rebuilds the floating window for a density change.
    ///
    /// GPUI has no programmatic move or resize to a different layout profile, so
    /// the window is recreated at right-edge-anchored bounds that are clamped to
    /// the display containing it. The width comes from the profile the user is
    /// switching to, so their custom width survives a round trip, and the height
    /// they dragged survives it too: the profile only supplies the floor.
    fn recreate_main_window(&mut self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        let (compact, width, hidden, handle) = {
            let state = app.read(cx);
            (
                state.settings.compact,
                state.remembered_width(),
                state.is_hidden(),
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
        let width = width.clamp(layout.min_width, layout.width.max(layout.min_width));
        let new_size = size(px(width), px(reopened_height(current, layout)));
        let displays: Vec<Bounds<Pixels>> = cx
            .displays()
            .iter()
            .map(|display| display.visible_bounds())
            .collect();
        let target = clamp_reopened_bounds(current, new_size, &displays);
        cx.defer(move |cx| {
            if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
                tracing::warn!(%error, "failed to close the floating window for a density change");
                return;
            }
            if let Err(error) = crate::main_window::open(app.clone(), Some(target), false, cx) {
                tracing::warn!(
                    %error,
                    "failed to reopen the floating window after a density change"
                );
            } else if hidden {
                app.update(cx, |app, _| app.hide_main_window());
            }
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

impl Render for MainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_ui_requests(cx);
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let rows = Self::rows(self.app.read(cx));
        let passthrough = self.app.read(cx).settings.passthrough;
        let hotkey_label = self.app.read(cx).hotkey_label.clone();
        let hotkey_error = self.app.read(cx).hotkey_error.clone();
        let search_open = self.app.read(cx).search.open;
        let context_menu = self.context_menu(layout, cx);

        let mut body = div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .px(px(layout.body_side))
            .pb(px(layout.body_bottom))
            .gap(px((layout.body_side * 0.33).max(1.0)));

        if passthrough {
            body = body.child(
                div()
                    .mx(px((layout.body_side * 0.67).max(2.0)))
                    .mb(px((layout.body_side * 0.67).max(2.0)))
                    .px(px(layout.body_side + 2.0))
                    .py(px((layout.row * 0.15).max(4.0)))
                    .rounded(px(layout.row_radius + 1.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(layout.warning_font))
                    .text_color(rgba(theme::WARN))
                    .child(format!("鼠标穿透中 · 按 {hotkey_label} 恢复")),
            );
        }
        if let Some(error) = hotkey_error {
            body = body.child(
                div()
                    .mx(px((layout.body_side * 0.67).max(2.0)))
                    .mb(px((layout.body_side * 0.67).max(2.0)))
                    .px(px(layout.body_side + 2.0))
                    .py(px((layout.row * 0.15).max(4.0)))
                    .rounded(px(layout.row_radius + 1.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px((layout.warning_font * 0.95).max(8.0)))
                    .text_color(rgba(theme::WARN))
                    .child(error),
            );
        }

        body = body.child(self.list(layout, rows, cx));

        // Nothing but the drag strip and the list. Every action the header and
        // footer used to carry lives in the tray menu, so there is no chrome to
        // appear, disappear or move the list under the pointer.
        let main_panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(layout.radius))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            // Rows stop right-clicks themselves, so anything that reaches the
            // panel is either the strip or the space under the last row: the
            // widget's own menu.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    this.app
                        .update(cx, |app, cx| app.open_window_menu(x, y, cx));
                }),
            )
            .child(self.drag_strip(layout, cx))
            .child(body);

        // Search replaces the whole panel: no overlay, so a click can never slip
        // through to the list or the header buttons underneath.
        let panel = if search_open {
            self.search_overlay(layout, cx).into_any_element()
        } else {
            main_panel.into_any_element()
        };

        let panel = match context_menu {
            Some(menu) => div()
                .size_full()
                .relative()
                .child(panel)
                .child(menu)
                .into_any_element(),
            None => panel,
        };

        div()
            .id("main-root")
            .size_full()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .child(panel)
    }
}

pub fn open(
    app: Entity<PanBanApp>,
    requested_bounds: Option<Bounds<Pixels>>,
    focus: bool,
    cx: &mut App,
) -> anyhow::Result<()> {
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
        window_background: WindowBackgroundAppearance::Blurred,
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

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    Ok(())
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

        // A density change keeps the height and only lifts it to the new floor.
        let compact = Bounds::new(point(px(0.0), px(0.0)), size(px(150.0), px(300.0)));
        assert_eq!(reopened_height(compact, MainLayout::STANDARD), 300.0);
        let squashed = Bounds::new(point(px(0.0), px(0.0)), size(px(150.0), px(60.0)));
        assert_eq!(
            reopened_height(squashed, MainLayout::STANDARD),
            MainLayout::STANDARD.min_height
        );
    }
}
