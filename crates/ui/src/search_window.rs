//! The add-a-stock palette.
//!
//! The floating list is deliberately down to two gestures - click a stock to
//! open it, drag it to reorder - so adding moved out of that 129-point surface
//! into a window of its own: type, Enter, repeat, Esc to close.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::Board;

use crate::theme;

const WIDTH: f32 = 360.0;
const HEIGHT: f32 = 350.0;
/// Room for the window's own traffic lights, which a transparent titlebar
/// draws over the content: without it the field sits underneath them.
const TITLE_INSET: f32 = 30.0;

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
    /// Needed to clear the field from the Enter path, which has no window.
    window: AnyWindowHandle,
    _observe: Subscription,
    _input: Subscription,
    _keys: Subscription,
}

impl SearchWindow {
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
                        this.add(hit, cx);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            });

        let observe = cx.observe(&app, |_this, _, cx| cx.notify());

        // The floating window's Escape handler is scoped to that window, so the
        // palette needs its own way out.
        let weak = cx.weak_entity();
        let self_id = window.window_handle().window_id();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            // Interceptors are app-wide: only this palette's Escape belongs to
            // this palette.
            if window.window_handle().window_id() != self_id {
                return;
            }
            if event.keystroke.key != "escape" {
                return;
            }
            let Some(entity) = weak.upgrade() else {
                return;
            };
            entity.update(cx, |this, cx| {
                let app = this.app.clone();
                app.update(cx, |app, _| app.set_search_window(None));
                window.remove_window();
            });
            cx.stop_propagation();
        });

        // Closing by any route has to release the handle, or the next open
        // would try to reuse a dead window.
        let app_for_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            app_for_close.update(cx, |app, _| app.set_search_window(None));
            true
        });

        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);

        Self {
            app,
            input,
            window: window.window_handle(),
            _observe: observe,
            _input: subscription,
            _keys: keys,
        }
    }

    /// Adds a hit and clears the field, so the window can stay open for the
    /// next one - setting up a list means adding several in a row.
    fn add(&mut self, hit: SearchHit, cx: &mut Context<Self>) {
        let already = self.app.read(cx).watchlist.contains(&hit.symbol);
        if already {
            return;
        }
        self.app.update(cx, |app, cx| app.add_symbol(&hit, cx));
        let input = self.input.clone();
        let _ = self.window.update(cx, |_, window, cx| {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        });
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();

        if let Some(error) = error {
            return div()
                .p(px(12.0))
                .text_size(px(12.0))
                .text_color(rgba(theme::WARN))
                .child(error)
                .into_any_element();
        }
        if hits.is_empty() {
            return div()
                .p(px(12.0))
                .text_size(px(12.0))
                .text_color(rgba(theme::TEXT_FAINT))
                .child(if loading {
                    "搜索中…"
                } else {
                    "输入名称或代码开始搜索"
                })
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .children(hits.into_iter().enumerate().map(|(index, hit)| {
                let already = self.app.read(cx).watchlist.contains(&hit.symbol);
                let board = hit.board.map(Board::label).unwrap_or("A股");
                let code = hit.symbol.code.clone();
                let hit_for_add = hit.clone();
                div()
                    .id(index)
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .when(!already, |this| this.cursor(CursorStyle::PointingHand))
                    .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add(hit_for_add.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(theme::text(14.0).child(hit.name.clone()))
                            .child(theme::caption(11.0).child(format!("{code} · {board}"))),
                    )
                    .child(if already {
                        theme::caption(11.0)
                            .text_color(rgba(theme::TEXT_FAINT))
                            .child("已在自选")
                            .into_any_element()
                    } else {
                        theme::caption(11.0)
                            .text_color(rgba(theme::ACCENT))
                            .child("添加")
                            .into_any_element()
                    })
                    .into_any_element()
            }))
            .into_any_element()
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(
                div()
                    .id("search-titlebar")
                    .flex_shrink_0()
                    .h(px(TITLE_INSET))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, window, _| window.start_window_move()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .pb(px(8.0))
                    .child(Input::new(&self.input).w_full().text_size(px(14.0))),
            )
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(4.0))
                    .child(results),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(11.0))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("回车添加第一条 · Esc 关闭"),
            )
    }
}

/// Opens the palette, or brings it forward when it is already open.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    if let Some(handle) = app.read(cx).search_window() {
        if handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
        {
            return Ok(());
        }
        app.update(cx, |app, _| app.set_search_window(None));
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(crate::window_shell::titlebar("盘伴 添加自选")),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    cx.activate(true);
    let app_for_window = app.clone();
    let (handle, _view) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SearchWindow::new(app_for_window, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    app.update(cx, |app, _| app.set_search_window(Some(handle)));
    let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
    Ok(())
}
