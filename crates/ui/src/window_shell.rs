//! Window chrome shared by the floating, detail and settings windows.
//!
//! Each window adopts its native handle the same way (GPUI's window minus the
//! AppKit buttons, rounded to the panel radius) and opens through a transparent
//! title bar. Keeping that in one place means a fix to one window's chrome is a
//! fix to every window.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_platform::NativeWindow;
use panban_state::{PanBanApp, PanelKind};
use tracing::{error, warn};

pub(crate) use crate::search_window::adjacent_bounds;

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

/// A panel starts invisible. A superseded build must never adopt a handle,
/// start a chart load, show a native window or take keyboard focus.
struct Panel<V: Render> {
    view: Option<Entity<V>>,
    _activation: Option<Subscription>,
}

impl<V: Render> Render for Panel<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.view.clone())
            .with_animation(
                "panel-enter",
                Animation::new(cx.theme().motion_tokens().duration_fast),
                |panel, progress| panel.opacity(progress),
            )
    }
}

pub(crate) fn open_panel<V: Render>(
    app: Entity<PanBanApp>,
    kind: PanelKind,
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(Entity<PanBanApp>, &mut Window, &mut Context<V>) -> V + 'static,
) {
    if app.read(cx).panel_pending(kind) {
        return;
    }
    let ticket = app.update(cx, |app, cx| app.begin_panel(kind, cx));
    let state = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            let mut panel = Panel {
                view: None,
                _activation: None,
            };
            if !state.read(cx).panel_is_current(ticket) {
                return panel;
            }
            let Some(native) = adopt(window, "panel") else {
                state.update(cx, |app, cx| app.panel_failed(ticket, cx));
                return panel;
            };
            let handle = window.window_handle();
            state.update(cx, |app, cx| app.attach_panel(native, handle, cx));
            panel.view = Some(cx.new(|cx| build(state.clone(), window, cx)));
            if kind != PanelKind::Settings {
                panel._activation =
                    Some(cx.observe_window_activation(window, move |_, window, cx| {
                        if window.is_window_active() {
                            return;
                        }
                        let app = state.clone();
                        cx.defer(move |cx| {
                            if handle
                                .update(cx, |_, window, _| window.is_window_active())
                                .unwrap_or(false)
                            {
                                return;
                            }
                            let state = app.read(cx);
                            if state.panel_handle() != Some(handle) {
                                return;
                            }
                            // The watchlist itself handles same-row toggle and switching
                            // symbols. A focus transfer to it must keep the chart alive.
                            if kind == PanelKind::Detail
                                && state.main_window_handle().is_some_and(|main| {
                                    main.update(cx, |_, window, _| {
                                        window.is_window_hovered() || window.is_window_active()
                                    })
                                    .unwrap_or(false)
                                })
                            {
                                return;
                            }
                            app.update(cx, |app, cx| app.dismiss_panel(cx));
                        });
                    }));
            }
            panel
        })
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _)) => {
            cx.update(|cx| {
                if app.read(cx).panel_is_current(ticket)
                    && app.read(cx).panel_handle() == Some(handle)
                {
                    if let Err(error) = handle.update(cx, |_, window, cx| present(window, cx)) {
                        warn!(%error, ?kind, "failed to present panel");
                        app.update(cx, |app, cx| app.panel_failed(ticket, cx));
                    }
                } else {
                    remove_panel(handle, cx);
                }
            });
        }
        Err(error) => {
            error!(%error, ?kind, "failed to open panel");
            app.update(cx, |app, cx| app.panel_failed(ticket, cx));
        }
    })
    .detach();
}

/// Teardown is deferred out of AppKit's active event dispatch.
pub(crate) fn remove_panel(handle: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!(%error, "panel already closed");
        }
    })
    .detach();
}

pub fn close_later_and_refocus(window: &Window, app: Entity<PanBanApp>, cx: &mut App) {
    let handle = window.window_handle();
    if app.read(cx).panel_handle() != Some(handle) {
        return;
    }
    // GPUI queues native activation, which in turn queues a deactivation
    // notification for the old panel. Focus first so that notification
    // reaches a live window before remove_panel runs on the foreground queue.
    let state = app.read(cx);
    if !state.is_hidden()
        && let Some(main) = state.main_window_handle()
        && let Err(error) = main.update(cx, |_, window, _| window.activate_window())
    {
        warn!(%error, "unable to refocus watchlist");
    }
    cx.spawn(async move |cx| {
        app.update(cx, |app, cx| {
            if app.panel_handle() == Some(handle) {
                app.dismiss_panel(cx);
            }
        });
    })
    .detach();
}

pub(crate) fn beside_main(app: &PanBanApp, window_size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    let displays: Vec<_> = cx.displays().iter().map(|d| d.visible_bounds()).collect();
    if let Some(frame) = app
        .stored_main_window
        .filter(|_| !app.is_hidden() && !displays.is_empty())
    {
        let main = Bounds::new(
            point(px(frame.x as f32), px(frame.y as f32)),
            size(px(frame.width as f32), px(frame.height as f32)),
        );
        adjacent_bounds(main, window_size, &displays)
    } else {
        Bounds::centered(None, window_size, cx)
    }
}

/// Fits a panel's requested size inside the display that hosts the main
/// window, leaving the same 12px margin the placement helper uses. A frame
/// saved on a larger display must not open partially off screen.
pub(crate) fn fit_panel_size(app: &PanBanApp, desired: Size<Pixels>, cx: &App) -> Size<Pixels> {
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let display = app
        .stored_main_window
        .filter(|_| !app.is_hidden())
        .and_then(|frame| {
            let main = Bounds::new(
                point(px(frame.x as f32), px(frame.y as f32)),
                size(px(frame.width as f32), px(frame.height as f32)),
            );
            displays
                .iter()
                .find(|display| display.contains(&main.center()))
                .copied()
        })
        .or_else(|| displays.first().copied());
    let Some(display) = display else {
        return desired;
    };
    let margin = px(12.);
    size(
        desired
            .width
            .min((display.size.width - margin * 2.).max(px(0.))),
        desired
            .height
            .min((display.size.height - margin * 2.).max(px(0.))),
    )
}

/// Brings a live window to the user, also when PanBan is not the frontmost app.
/// GPUI's platform backend orders the window front after the application is
/// activated, so presenting a window does not need a raw native handle.
pub fn present(window: &mut Window, cx: &mut App) {
    cx.activate(true);
    window.activate_window();
}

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
        focus: false,
        show: false,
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
