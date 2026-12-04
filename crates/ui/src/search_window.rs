//! The add-a-stock palette.
//!
//! Modelled on a trading app's search box: one field, a list of hits that
//! carries each stock's live price, arrow keys to move, Enter to add. The
//! floating list itself is down to click and drag, so everything that needs a
//! field happens here.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::Board;

use crate::theme;

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 420.0;
/// Room for the window's own traffic lights, which a transparent titlebar
/// draws over the content.
const TITLE_INSET: f32 = 30.0;

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
    _observe: Subscription,
    _input: Subscription,
    _keys: Subscription,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("代码、名称或拼音，如 600519 / 茅台 / gzmt")
        });

        let observe = cx.observe(&app, |_this, _, cx| cx.notify());

        // Typing drives the search; Enter is handled by the key interceptor so
        // it always adds the highlighted row.
        let subscription = cx.subscribe(&input, |this, state, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                let query = state.read(cx).value().to_string();
                this.app.update(cx, |app, cx| app.search(query, cx));
            }
        });

        // Keys arrive here before the field sees them: arrows move the
        // highlight, Enter adds it, Escape closes. Typing falls through.
        let weak = cx.weak_entity();
        let self_id = window.window_handle().window_id();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != self_id {
                return;
            }
            let Some(entity) = weak.upgrade() else {
                return;
            };
            match event.keystroke.key.as_str() {
                "escape" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, _| app.set_search_window(None));
                        window.remove_window();
                    });
                }
                "up" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.select_search(-1, cx));
                    });
                }
                "down" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.select_search(1, cx));
                    });
                }
                "enter" => {
                    entity.update(cx, |this, cx| {
                        let app = this.app.clone();
                        app.update(cx, |app, cx| app.add_selected_search(cx));
                    });
                }
                _ => return,
            }
            cx.stop_propagation();
        });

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
            _observe: observe,
            _input: subscription,
            _keys: keys,
        }
    }

    fn add(&mut self, hit: SearchHit, cx: &mut Context<Self>) {
        let already = self.app.read(cx).watchlist.contains(&hit.symbol);
        if already {
            return;
        }
        self.app.update(cx, |app, cx| app.add_symbol(&hit, cx));
    }

    /// One result row: name over code on the left, price over change on the
    /// right - the shape a trading app uses, because a price is what makes a
    /// name recognisable.
    fn row(&self, index: usize, hit: &SearchHit, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let selected = app.search.selected == index;
        let already = app.watchlist.contains(&hit.symbol);
        let quote = app.search.quotes.get(&hit.symbol);
        let style = app.settings.display_style;

        let board = hit.board.map(Board::label).unwrap_or("A股");
        let subtitle = format!("{} · {}", hit.symbol.code, board);

        let right = if already {
            theme::caption(theme::type_size::SMALL)
                .text_color(rgba(theme::TEXT_FAINT))
                .child("已在自选")
                .into_any_element()
        } else if let Some(quote) = quote.filter(|quote| quote.has_price()) {
            let direction = quote.direction();
            let color = theme::change_color(style, direction);
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(1.0))
                .child(theme::mono(
                    crate::format::price(quote.last),
                    theme::type_size::BODY + 2.0,
                    theme::price_color(style, direction),
                ))
                .child(theme::mono(
                    crate::format::percent(quote.change_pct()),
                    theme::type_size::CAPTION,
                    color,
                ))
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .child(
                    theme::caption(theme::type_size::SMALL)
                        .text_color(rgba(theme::TEXT_FAINT))
                        .child("—"),
                )
                .into_any_element()
        };

        let hit_for_add = hit.clone();
        div()
            .id(index)
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(theme::space::M))
            .px(px(theme::space::M))
            .py(px(theme::space::S))
            .rounded(px(7.0))
            .when(selected, |this| this.bg(rgba(theme::SURFACE_HOVER)))
            .when(!already, |this| this.cursor(CursorStyle::PointingHand))
            .when(!already, |this| {
                this.hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            })
            .when(selected, |this| {
                this.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(6.0))
                        .bottom(px(6.0))
                        .w(px(2.0))
                        .rounded_full()
                        .bg(rgba(theme::ACCENT)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(theme::text(theme::type_size::BODY + 2.0).child(hit.name.clone()))
                    .child(
                        theme::caption(theme::type_size::SMALL)
                            .text_color(rgba(theme::TEXT_FAINT))
                            .child(subtitle),
                    ),
            )
            .child(right)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.add(hit_for_add.clone(), cx);
            }))
            .into_any_element()
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();
        let query = app.search.query.clone();

        if let Some(error) = error {
            return div()
                .p(px(theme::space::XL))
                .text_size(px(theme::type_size::SMALL))
                .text_color(rgba(theme::WARN))
                .child(error)
                .into_any_element();
        }
        if hits.is_empty() {
            let message = if loading {
                "搜索中…"
            } else if query.trim().is_empty() {
                "输入代码、名称或拼音首字母"
            } else {
                "没有找到匹配的股票"
            };
            return div()
                .p(px(theme::space::XL))
                .text_size(px(theme::type_size::SMALL))
                .text_color(rgba(theme::TEXT_FAINT))
                .child(message)
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(
                hits.iter()
                    .enumerate()
                    .map(|(index, hit)| self.row(index, hit, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    fn field(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_text = !self.app.read(cx).search.query.trim().is_empty();
        let input = self.input.clone();
        div()
            .flex()
            .items_center()
            .gap(px(theme::space::S))
            .px(px(theme::space::M))
            .py(px(4.0))
            .rounded(px(8.0))
            .bg(rgba(theme::SURFACE))
            .border_1()
            .border_color(rgba(theme::HAIRLINE))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(Input::new(&self.input).w_full().text_size(px(16.0))),
            )
            .when(has_text, |this| {
                this.child(
                    div()
                        .id("search-clear")
                        .px(px(4.0))
                        .rounded(px(4.0))
                        .text_size(px(theme::type_size::SMALL))
                        .text_color(rgba(theme::TEXT_FAINT))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.text_color(rgba(theme::TEXT)))
                        .child("清除")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // Clears the field, which fires Change and therefore
                            // the search with an empty query.
                            input.update(cx, |state, cx| state.set_value("", window, cx));
                            let handle = this.input.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
            })
            .into_any_element()
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field(cx);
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
            .child(div().flex_shrink_0().px(px(10.0)).child(field))
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .py(px(6.0))
                    .child(results),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(theme::type_size::CAPTION))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("↑↓ 选择 · Enter 添加 · Esc 关闭"),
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
