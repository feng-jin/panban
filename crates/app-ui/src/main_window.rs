//! The floating watchlist window: the product's front door.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::PriceRange;
use panban_core::{Direction, FeedStatus};
use panban_platform::{NativeWindow, WindowController};
use panban_watchlist::{Board, Symbol};

use crate::app::{DetailTab, PanBanApp};
use crate::charts;
use crate::format;
use crate::theme;

pub const DEFAULT_WIDTH: f32 = 248.0;
pub const DEFAULT_HEIGHT: f32 = 372.0;
pub const MIN_WIDTH: f32 = 216.0;
pub const MIN_HEIGHT: f32 = 160.0;

struct Row {
    symbol: Symbol,
    name: String,
    code: String,
    board: String,
    price: String,
    change: String,
    direction: Direction,
}

pub struct MainWindow {
    app: Entity<PanBanApp>,
    input: Entity<InputState>,
    /// Crosshair position inside the inline chart, in chart-local pixels.
    hover: Option<Point<Pixels>>,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Splitter drag: (grab y, list height at grab time).
    drag: Option<(f32, f32)>,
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

        // Adopt the native window and apply the persisted settings.
        match NativeWindow::new(&*window) {
            Ok(native) => {
                if let Err(error) = native.make_frameless() {
                    tracing::error!(%error, "failed to hide native window chrome");
                }
                if let Err(error) = native.set_corner_radius(f64::from(theme::RADIUS_PANEL)) {
                    tracing::error!(%error, "failed to round the native window");
                }
                app.update(cx, |app, _| app.attach_main_window(native));
            }
            Err(error) => {
                tracing::error!(%error, "failed to adopt the native window");
            }
        }

        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            input,
            hover: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            _observe: observe,
            _subscriptions: vec![subscription],
        }
    }

    fn rows(app: &PanBanApp) -> Vec<Row> {
        app.watchlist
            .items()
            .iter()
            .map(|item| {
                let symbol = item.symbol.clone();
                let quote = app.quotes.get(&symbol);
                let direction = quote.map(|q| q.direction()).unwrap_or(Direction::Flat);
                Row {
                    code: symbol.code.clone(),
                    board: symbol
                        .board()
                        .map(Board::label)
                        .unwrap_or("A股")
                        .to_string(),
                    name: quote
                        .map(|q| q.name.clone())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| item.name.clone()),
                    price: quote
                        .map(|q| format::price(q.last))
                        .unwrap_or_else(|| "--".into()),
                    change: quote
                        .map(|q| format::percent(q.change_pct()))
                        .unwrap_or_else(|| "--".into()),
                    direction,
                    symbol,
                }
            })
            .collect()
    }

    fn header(&self, passthrough: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.clone();
        let is_mock = self.app.read(cx).is_mock();
        let drag_area = div()
            .id("titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(div().size(px(6.0)).rounded_full().bg(rgba(if passthrough {
                theme::WARN
            } else {
                theme::DOWN
            })))
            .child(
                theme::text(13.0)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("盘伴"),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("PANBAN"),
            )
            .when(is_mock, |this| {
                this.child(
                    div()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgba(theme::WARN_TINT))
                        .text_size(px(8.5))
                        .text_color(rgba(theme::WARN))
                        .child("模拟"),
                )
            });

        div()
            .h(px(36.0))
            .flex_shrink_0()
            .pl(px(10.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .child(drag_area)
            .child(theme::glyph_button("add-stock", "+").on_click(cx.listener(
                move |this, _, window, cx| {
                    app.update(cx, |app, cx| app.open_search(cx));
                    let handle = this.input.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                },
            )))
            .child(theme::glyph_button("settings", "⚙").on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Err(error) = crate::settings_window::show(this.app.clone(), cx) {
                        tracing::warn!(%error, "failed to open settings window");
                    }
                },
            )))
            .child(
                theme::glyph_button("toggle-chart", "▤").on_click(cx.listener(
                    |this, _, window, cx| {
                        let expanding = !this.app.read(cx).chart_visible;
                        this.app.update(cx, |app, cx| {
                            if expanding {
                                app.expand_chart(cx);
                            } else {
                                app.toggle_chart(cx);
                            }
                        });
                        resize_after_content_change(this, window, cx);
                    },
                )),
            )
            .child(
                theme::glyph_button("hide-to-tray", "×").on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |app, _| app.hide_main_window());
                })),
            )
    }

    fn row(&self, index: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let color = PanBanApp::change_color(row.direction);
        let selected = self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let symbol = row.symbol.clone();
        let click_app = self.app.clone();
        let menu_symbol = symbol.clone();

        div()
            .id(index)
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .cursor(CursorStyle::PointingHand)
            .when(selected, |this| this.bg(rgba(theme::SURFACE_HOVER)))
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                let symbol = symbol.clone();
                // Drill into the stock inside this window; no second window.
                this.app.update(cx, |app, cx| app.open_inline(symbol, cx));
                let _ = &click_app;
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let x = f32::from(event.position.x);
                    let y = f32::from(event.position.y);
                    this.app.update(cx, |app, cx| {
                        app.open_row_menu(menu_symbol.clone(), x, y, cx)
                    });
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        theme::text(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .child(row.name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(theme::mono(row.code, 9.5, theme::TEXT_FAINT))
                            .child(
                                div()
                                    .text_size(px(8.5))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(row.board),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.0))
                    .child(theme::mono(row.price, 13.0, color))
                    .child(theme::mono(row.change, 9.5, color)),
            )
            .into_any_element()
    }

    fn list(&self, rows: Vec<Row>, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            let app = self.app.clone();
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgba(theme::TEXT_MUTED))
                        .child("还没有自选股"),
                )
                .child(
                    Button::new("empty-add")
                        .label("搜索股票")
                        .small()
                        .primary()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            app.update(cx, |app, cx| app.open_search(cx));
                            let handle = this.input.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
                .into_any_element();
        }

        let _count = rows.len();
        let children: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| self.row(index, row, cx))
            .collect();
        let list_height = self.app.read(cx).list_height;
        div()
            .id("watchlist")
            .flex_shrink_0()
            .h(px(list_height))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(children)
            .into_any_element()
    }

    fn search_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();

        let results = if let Some(error) = error {
            div()
                .p(px(10.0))
                .text_size(px(11.0))
                .text_color(rgba(theme::WARN))
                .child(error)
        } else if hits.is_empty() {
            div()
                .p(px(10.0))
                .text_size(px(11.0))
                .text_color(rgba(theme::TEXT_FAINT))
                .child(if loading {
                    "搜索中…"
                } else {
                    "输入名称或代码开始搜索"
                })
        } else {
            div()
                .flex()
                .flex_col()
                .children(hits.into_iter().enumerate().map(|(index, hit)| {
                    let name = hit.name.clone();
                    let code = hit.symbol.code.clone();
                    let board = hit.board.map(Board::label).unwrap_or("A股");
                    let hit_for_add = hit.clone();
                    let already = self.app.read(cx).watchlist.contains(&hit_for_add.symbol);
                    div()
                        .id(1000 + index)
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(7.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if already {
                                return;
                            }
                            this.app
                                .update(cx, |app, cx| app.add_symbol(&hit_for_add, cx));
                            resize_after_content_change(this, window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(theme::text(12.0).child(name))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(theme::mono(code, 9.5, theme::TEXT_FAINT))
                                        .child(
                                            div()
                                                .text_size(px(9.0))
                                                .text_color(rgba(theme::TEXT_FAINT))
                                                .child(board),
                                        ),
                                ),
                        )
                        .child(if already {
                            div()
                                .text_size(px(10.0))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .child("已添加")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(14.0))
                                .text_color(rgba(theme::ACCENT))
                                .child("+")
                                .into_any_element()
                        })
                }))
        };

        div()
            .absolute()
            .inset_0()
            .rounded(px(0.0))
            .bg(rgba(theme::PANEL_SOLID))
            .flex()
            .flex_col()
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().child(Input::new(&self.input).w_full()))
                    .child(
                        theme::glyph_button("close-search", "×").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.app.update(cx, |app, cx| app.close_search(cx));
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(results),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("回车添加第一条结果 · 点击右上角 × 返回"),
            )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let status = app.feed_status();
        let count = app.watchlist.len();
        let color = match status {
            FeedStatus::Live => theme::DOWN,
            FeedStatus::Closed => theme::TEXT_FAINT,
            FeedStatus::Delayed => theme::WARN,
            FeedStatus::Stale | FeedStatus::Offline => theme::UP,
        };
        let label = status.label().to_string();
        let updated = app.last_update_label.clone();
        let session = app.session.label().to_string();
        let status_text = if status == FeedStatus::Closed {
            session
        } else {
            label
        };

        div()
            .h(px(26.0))
            .flex_shrink_0()
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(rgba(theme::HAIRLINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(5.0)).rounded_full().bg(rgba(color)))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgba(theme::TEXT_MUTED))
                            .child(format!("自选 {count} 只 · {status_text}")),
                    ),
            )
            .child(theme::mono(updated, 10.0, theme::TEXT_FAINT))
    }

    fn row_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.app.read(cx).row_menu.clone()?;
        let symbol = menu.symbol.clone();
        let name = self
            .app
            .read(cx)
            .watchlist
            .get(&symbol)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| symbol.code.clone());
        let x = menu.x;
        let y = menu.y;
        let remove_symbol = symbol.clone();
        let open_symbol = symbol.clone();

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("row-menu-dismiss")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app.update(cx, |app, cx| app.close_row_menu(cx));
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(150.0))
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .px(px(6.0))
                                .py(px(3.0))
                                .child(name),
                        )
                        .child(
                            div()
                                .id("menu-open")
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("独立窗口查看")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.open_detached(open_symbol.clone(), cx)
                                        });
                                        if let Err(error) =
                                            crate::detail_window::show(this.app.clone(), cx)
                                        {
                                            tracing::warn!(%error, "failed to open detail window");
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-remove")
                                .px(px(6.0))
                                .py(px(5.0))
                                .rounded(px(5.0))
                                .text_size(px(11.0))
                                .text_color(rgba(theme::UP))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("删除自选")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.remove_symbol(&remove_symbol, cx)
                                        });
                                        resize_after_content_change(this, window, cx);
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl MainWindow {
    /// The detail view lives inside the floating window: a click drills in,
    /// the back arrow returns to the list. No second window, no focus steal.
    /// Draggable seam between the list and the chart.
    fn splitter(&self, cx: &mut Context<Self>) -> AnyElement {
        let height = self.app.read(cx).list_height;
        div()
            .id("splitter")
            .h(px(9.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some((f32::from(event.position.y), height));
                }),
            )
            .child(
                div()
                    .h(px(1.0))
                    .w_full()
                    .mx(px(6.0))
                    .bg(rgba(theme::HAIRLINE)),
            )
            .into_any_element()
    }

    /// Chart of the selected row: tabs, the plot and a compact OHLC footer.
    fn chart_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (volume, ohlc, tab) = {
            let app = self.app.read(cx);
            let Some(symbol) = app.detail.symbol.clone() else {
                return div().into_any_element();
            };
            let quote = app.quotes.get(&symbol);
            let cell = |value: f64| {
                if value > 0.0 {
                    format::price(value)
                } else {
                    "--".to_string()
                }
            };
            let ohlc = quote
                .map(|quote| {
                    [
                        ("开", cell(quote.open)),
                        ("高", cell(quote.high)),
                        ("低", cell(quote.low)),
                        ("收", cell(quote.last)),
                    ]
                })
                .unwrap_or_else(|| ["开", "高", "低", "收"].map(|label| (label, "--".to_string())));
            let volume = quote
                .map(|quote| format::volume(quote.volume))
                .unwrap_or_else(|| "--".into());
            (volume, ohlc, app.detail.tab)
        };

        div()
            .h(px(PanBanApp::CHART_HEIGHT))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .px(px(8.0))
            .pb(px(4.0))
            .child(
                div()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().items_center().gap(px(3.0)).children(
                            [
                                (DetailTab::Intraday, "分时", "inline-tab-intraday"),
                                (DetailTab::Kline, "日K", "inline-tab-kline"),
                            ]
                            .map(|(target, label, id)| {
                                let selected = tab == target;
                                div()
                                    .id(id)
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .text_size(px(9.5))
                                    .cursor(CursorStyle::PointingHand)
                                    .bg(rgba(if selected {
                                        theme::SURFACE_HOVER
                                    } else {
                                        theme::PANEL
                                    }))
                                    .text_color(rgba(if selected {
                                        theme::TEXT
                                    } else {
                                        theme::TEXT_MUTED
                                    }))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.hover = None;
                                        this.app.update(cx, |app, cx| {
                                            app.select_detail_tab(target, cx)
                                        });
                                    }))
                            }),
                        ),
                    )
                    .child(theme::mono(format!("量 {volume}"), 8.5, theme::TEXT_FAINT)),
            )
            .child(self.inline_chart(cx))
            .child(
                div()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(ohlc.map(|(label, value)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(8.5))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(label),
                            )
                            .child(theme::mono(value, 9.5, theme::TEXT_MUTED))
                    })),
            )
            .into_any_element()
    }

    fn inline_chart(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (tab, intraday, kline) = {
            let app = self.app.read(cx);
            (
                app.detail.tab,
                app.detail.intraday.ready().cloned(),
                app.detail.kline.ready().cloned(),
            )
        };
        let hover = self.hover;
        let bounds = self.chart_bounds.clone();

        let (price, labels, body): (PriceRange, Vec<String>, AnyElement) = match tab {
            DetailTab::Intraday => match intraday {
                Some(data) if !data.points.is_empty() => {
                    let price = PriceRange::from_intraday(&data).padded(0.04);
                    let chart = charts::intraday_chart(data.clone(), price, hover, bounds.clone())
                        .into_any_element();
                    let labels = time_labels(
                        data.points.first().map(|point| point.timestamp),
                        data.points
                            .get(data.points.len() / 2)
                            .map(|point| point.timestamp),
                        data.points.last().map(|point| point.timestamp),
                        false,
                    );
                    (price, labels, chart)
                }
                Some(_) => (
                    PriceRange::new(0.0, 1.0),
                    Vec::new(),
                    inline_state("当日暂无分时数据", None, cx),
                ),
                None => {
                    let loading = self.app.read(cx).detail.intraday.is_loading();
                    let error = self
                        .app
                        .read(cx)
                        .detail
                        .intraday
                        .error()
                        .map(str::to_string);
                    if loading {
                        (
                            PriceRange::new(0.0, 1.0),
                            Vec::new(),
                            inline_state("加载中…", None, cx),
                        )
                    } else {
                        (
                            PriceRange::new(0.0, 1.0),
                            Vec::new(),
                            inline_state("分时数据不可用", error.as_deref(), cx),
                        )
                    }
                }
            },
            DetailTab::Kline => match kline {
                Some(data) if !data.bars.is_empty() => {
                    let total = data.bars.len();
                    let start = total.saturating_sub(90);
                    let visible = start..total;
                    let slice = &data.bars[start..];
                    let price = PriceRange::from_bars(slice).padded(0.06);
                    let chart =
                        charts::kline_chart(data.clone(), visible, price, hover, bounds.clone())
                            .into_any_element();
                    let labels = time_labels(
                        data.bars.get(start).map(|bar| bar.timestamp),
                        data.bars
                            .get(start + (total - start) / 2)
                            .map(|bar| bar.timestamp),
                        data.bars.last().map(|bar| bar.timestamp),
                        true,
                    );
                    (price, labels, chart)
                }
                Some(_) => (
                    PriceRange::new(0.0, 1.0),
                    Vec::new(),
                    inline_state("暂无日K数据", None, cx),
                ),
                None => {
                    let loading = self.app.read(cx).detail.kline.is_loading();
                    let error = self.app.read(cx).detail.kline.error().map(str::to_string);
                    if loading {
                        (
                            PriceRange::new(0.0, 1.0),
                            Vec::new(),
                            inline_state("加载中…", None, cx),
                        )
                    } else {
                        (
                            PriceRange::new(0.0, 1.0),
                            Vec::new(),
                            inline_state("日K数据不可用", error.as_deref(), cx),
                        )
                    }
                }
            },
        };

        let price_labels: Vec<String> = (0..5)
            .map(|index| {
                let ratio = 1.0 - index as f64 / 4.0;
                let value = price.min + price.span() * ratio;
                format!("{value:.2}")
            })
            .collect();
        let price_axis = div()
            .absolute()
            .top(px(0.0))
            .right(px(0.0))
            .bottom(px(charts::TIME_AXIS_HEIGHT))
            .w(px(charts::AXIS_WIDTH))
            .flex()
            .flex_col()
            .justify_between()
            .items_end()
            .pr(px(4.0))
            .py(px(2.0))
            .children(
                price_labels
                    .into_iter()
                    .map(|label| theme::mono(label, 8.0, theme::TEXT_FAINT)),
            );
        let time_axis = div()
            .absolute()
            .bottom(px(0.0))
            .left(px(2.0))
            .right(px(charts::AXIS_WIDTH))
            .h(px(charts::TIME_AXIS_HEIGHT))
            .flex()
            .items_center()
            .justify_between()
            .children(
                labels
                    .into_iter()
                    .map(|label| theme::mono(label, 8.0, theme::TEXT_FAINT)),
            );

        let mut chart = div()
            .relative()
            .flex_1()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let bounds = this.chart_bounds.get();
                this.hover = Some(point(
                    px(f32::from(event.position.x) - f32::from(bounds.origin.x)),
                    px(f32::from(event.position.y) - f32::from(bounds.origin.y)),
                ));
                cx.notify();
            }))
            .on_mouse_exit(cx.listener(|this, _, _, cx| {
                this.hover = None;
                cx.notify();
            }))
            .child(body)
            .child(price_axis)
            .child(time_axis);

        if let Some(tooltip) = self.inline_tooltip(cx) {
            chart = chart.child(tooltip);
        }
        chart.into_any_element()
    }

    fn inline_tooltip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hover = self.hover?;
        let bounds = self.chart_bounds.get();
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let data = app.detail.intraday.ready()?;
                let index = charts::intraday_index_at(bounds, data.points.len(), hover.x)?;
                let point = data.points.get(index)?;
                let change = if data.pre_close > 0.0 {
                    (point.price - data.pre_close) / data.pre_close * 100.0
                } else {
                    0.0
                };
                let color = PanBanApp::change_color(panban_core::direction_for(change));
                Some(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .px(px(5.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(rgba(theme::MENU))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(theme::mono(
                            format::intraday_time(point.timestamp),
                            8.5,
                            theme::TEXT_MUTED,
                        ))
                        .child(theme::mono(format::price(point.price), 9.0, color))
                        .child(theme::mono(format::percent(change), 8.5, color))
                        .into_any_element(),
                )
            }
            DetailTab::Kline => {
                let data = app.detail.kline.ready()?;
                let total = data.bars.len();
                let start = total.saturating_sub(90);
                let index = charts::kline_index_at(bounds, 90.min(total), start, hover.x)?;
                let bar = data.bars.get(index)?;
                let change = if bar.open > 0.0 {
                    (bar.close - bar.open) / bar.open * 100.0
                } else {
                    0.0
                };
                let color = PanBanApp::change_color(panban_core::direction_for(change));
                Some(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .px(px(5.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(rgba(theme::MENU))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(theme::mono(
                            format::day_label(bar.timestamp),
                            8.5,
                            theme::TEXT_MUTED,
                        ))
                        .child(theme::mono(format::price(bar.close), 9.0, color))
                        .child(theme::mono(format::percent(change), 8.5, color))
                        .into_any_element(),
                )
            }
        }
    }
}

/// Applies the content height, keeping the top-left corner where it is.
fn resize_after_content_change(
    this: &mut MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) {
    let origin = window.bounds().origin;
    let height = this.app.read(cx).desired_height();
    let width = window.bounds().size.width;
    window.resize(size(width, px(height as f32)));
    let entity = cx.entity();
    window.on_next_frame(move |_window, cx| {
        entity.update(cx, |this, cx| {
            let app = this.app.read(cx);
            if let Some(native) = &app.main_window
                && let Err(error) = native.set_position(
                    f32::from(origin.x).round() as i32,
                    f32::from(origin.y).round() as i32,
                )
            {
                tracing::warn!(%error, "failed to restore the window position");
            }
        });
    });
}

fn time_labels(
    first: Option<i64>,
    mid: Option<i64>,
    last: Option<i64>,
    kline: bool,
) -> Vec<String> {
    let label = |timestamp: i64| {
        if kline {
            format::day_label(timestamp)
        } else {
            format::intraday_time(timestamp)
        }
    };
    [first, mid, last]
        .into_iter()
        .flatten()
        .map(label)
        .collect()
}

fn inline_state(
    label: &'static str,
    error: Option<&str>,
    _cx: &mut Context<MainWindow>,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(rgba(theme::TEXT_MUTED))
                .child(label),
        )
        .children(error.map(|message| {
            div()
                .px(px(10.0))
                .text_size(px(8.5))
                .text_color(rgba(theme::WARN))
                .child(message.to_string())
        }))
        .into_any_element()
}

impl Render for MainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = Self::rows(self.app.read(cx));
        let passthrough = self.app.read(cx).settings.passthrough;
        let hotkey_label = self.app.read(cx).hotkey_label.clone();
        let hotkey_error = self.app.read(cx).hotkey_error.clone();
        let search_open = self.app.read(cx).search.open;
        let row_menu = self.row_menu(cx);

        let mut body = div()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .px(px(6.0))
            .pb(px(6.0))
            .gap(px(2.0));

        if passthrough {
            body = body.child(
                div()
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(10.5))
                    .text_color(rgba(theme::WARN))
                    .child(format!("鼠标穿透中 · 按 {hotkey_label} 恢复")),
            );
        }
        if let Some(error) = hotkey_error {
            body = body.child(
                div()
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(rgba(theme::WARN_TINT))
                    .text_size(px(10.0))
                    .text_color(rgba(theme::WARN))
                    .child(error),
            );
        }

        body = body.child(self.list(rows, cx));
        if self.app.read(cx).chart_visible {
            body = body.child(self.splitter(cx));
            body = body.child(self.chart_pane(cx));
        }

        let panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some((start_y, start_height)) = this.drag else {
                    return;
                };
                let delta = f32::from(event.position.y) - start_y;
                let next = (start_height + delta).clamp(80.0, 420.0);
                if (next - this.app.read(cx).list_height).abs() > 0.5 {
                    this.app.update(cx, |app, _| app.set_list_height(next));
                    resize_after_content_change(this, window, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        this.app.update(cx, |app, _| app.persist_settings());
                        cx.notify();
                    }
                }),
            )
            .child(self.header(passthrough, cx))
            .child(body)
            .child(self.footer(cx));

        let panel = if search_open {
            panel.child(self.search_overlay(cx))
        } else {
            panel
        };
        let panel = if let Some(menu) = row_menu {
            panel.child(menu)
        } else {
            panel
        };

        div().size_full().child(panel)
    }
}

/// Opens the floating window (or reports why it could not be created).
/// A saved frame is only used when part of it still lands on a connected
/// display; otherwise the window opens at the default position.
fn frame_is_reachable(window: &panban_storage::StoredWindow, displays: &[Bounds<Pixels>]) -> bool {
    if window.width < MIN_WIDTH as u32 || window.height < MIN_HEIGHT as u32 {
        return false;
    }
    let saved = Bounds::new(
        point(px(window.x as f32), px(window.y as f32)),
        size(px(window.width as f32), px(window.height as f32)),
    );
    displays.iter().any(|display| {
        saved.origin.x < display.origin.x + display.size.width
            && saved.origin.x + saved.size.width > display.origin.x
            && saved.origin.y < display.origin.y + display.size.height
            && saved.origin.y + saved.size.height > display.origin.y
    })
}

pub fn open(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    let window_size = size(px(DEFAULT_WIDTH), px(app.read(cx).desired_height() as f32));
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let stored = app
        .read(cx)
        .stored_main_window
        .filter(|window| frame_is_reachable(window, &displays));
    let bounds = match stored {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(DEFAULT_WIDTH), px(app.read(cx).desired_height() as f32)),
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

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 PanBan".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Blurred,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MainWindow::new(app, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    Ok(())
}
