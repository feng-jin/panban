//! Individual stock window: intraday and daily-K charts with a crosshair.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_chart::{IntradayData, PriceRange, Viewport};
use panban_platform::{NativeWindow, WindowController};
use panban_watchlist::Board;

use crate::app::{DetailTab, PanBanApp};
use crate::charts;
use crate::format;
use crate::theme;

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 260.0;
const MIN_WIDTH: f32 = 280.0;
const MIN_HEIGHT: f32 = 220.0;
const DEFAULT_KLINE_BARS: usize = 120;

pub struct DetailWindow {
    app: Entity<PanBanApp>,
    hover: Option<Point<Pixels>>,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    kline_view: Viewport,
    intraday_view: Viewport,
    dragging: bool,
    drag_anchor: f32,
    _observe: Subscription,
}

impl DetailWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Ok(native) = NativeWindow::new(&*window) {
            let _ = native.make_frameless();
            let _ = native.set_corner_radius(f64::from(theme::RADIUS_PANEL));
            let _ = native.set_opacity(app.read(cx).settings.opacity);
            let _ = native.set_always_on_top(app.read(cx).settings.always_on_top);
        }
        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            hover: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            kline_view: Viewport::full(0),
            intraday_view: Viewport::full(0),
            dragging: false,
            drag_anchor: 0.0,
            _observe: observe,
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let symbol = app.detail.symbol.clone();
        let (name, code, board, price_text, change_text, direction) = match &symbol {
            Some(symbol) => {
                let name = app
                    .watchlist
                    .get(symbol)
                    .map(|item| item.name.clone())
                    .or_else(|| app.quotes.get(symbol).map(|quote| quote.name.clone()))
                    .unwrap_or_else(|| symbol.code.clone());
                let quote = app.quotes.get(symbol);
                let intraday = app.detail.intraday.ready();
                let (price, change, direction) = if let Some(quote) = quote {
                    (
                        format::price(quote.last),
                        format::percent(quote.change_pct()),
                        quote.direction(),
                    )
                } else if let Some(data) = intraday {
                    let last = data.last().map(|point| point.price).unwrap_or(0.0);
                    let change = data.change_pct().unwrap_or(0.0);
                    (
                        format::price(last),
                        format::percent(change),
                        panban_core::direction_for(change),
                    )
                } else {
                    ("--".into(), "--".into(), panban_core::Direction::Flat)
                };
                (
                    name,
                    symbol.code.clone(),
                    symbol.board().map(Board::label).unwrap_or("A股"),
                    price,
                    change,
                    direction,
                )
            }
            None => (
                "未选择股票".into(),
                String::new(),
                "",
                "--".into(),
                "--".into(),
                panban_core::Direction::Flat,
            ),
        };
        let color = PanBanApp::change_color(direction);

        div()
            .h(px(50.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .id("detail-titlebar")
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(1.0))
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                theme::text(14.0)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(theme::mono(code, 10.0, theme::TEXT_FAINT))
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(board),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.0))
                    .child(theme::mono(price_text, 18.0, color))
                    .child(theme::mono(change_text, 10.5, color)),
            )
            .child(
                theme::glyph_button("detail-close", "×").on_click(cx.listener(
                    |this, _, window, cx| {
                        if let Ok(native) = NativeWindow::new(&*window)
                            && let Ok(frame) = native.frame()
                        {
                            this.app
                                .update(cx, |app, _| app.persist_detail_frame(frame));
                        }
                        window.remove_window();
                    },
                )),
            )
            .into_any_element()
    }

    fn tabs(&self, tab: DetailTab, cx: &mut Context<Self>) -> AnyElement {
        let tab_button = |id: &'static str,
                          label: &'static str,
                          selected: bool,
                          tab: DetailTab,
                          cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(10.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .text_size(px(11.0))
                .cursor(CursorStyle::PointingHand)
                .text_color(rgba(if selected {
                    theme::TEXT
                } else {
                    theme::TEXT_MUTED
                }))
                .bg(rgba(if selected {
                    theme::SURFACE_HOVER
                } else {
                    0x00000000
                }))
                .hover(|style| style.text_color(rgba(theme::TEXT)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app
                        .update(cx, |app, cx| app.select_detail_tab(tab, cx));
                }))
        };

        let (volume_text, adjustment) = {
            let app = self.app.read(cx);
            let (volume, adjustment) = match app.detail.tab {
                DetailTab::Intraday => (
                    app.detail
                        .intraday
                        .ready()
                        .and_then(|data| data.last().map(|point| point.volume))
                        .unwrap_or(0.0),
                    None,
                ),
                DetailTab::Kline => {
                    let data = app.detail.kline.ready();
                    (
                        data.and_then(|data| data.last().map(|bar| bar.volume))
                            .unwrap_or(0.0),
                        data.map(|data| data.adjustment.label()),
                    )
                }
            };
            (format::volume(volume), adjustment.map(str::to_string))
        };

        div()
            .h(px(30.0))
            .px(px(16.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(tab_button(
                        "tab-intraday",
                        "分时",
                        tab == DetailTab::Intraday,
                        DetailTab::Intraday,
                        cx,
                    ))
                    .child(tab_button(
                        "tab-kline",
                        "日K",
                        tab == DetailTab::Kline,
                        DetailTab::Kline,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(theme::caption(9.5).child(format!("成交量 {volume_text}")))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(rgba(theme::TEXT_FAINT))
                            .child(adjustment.unwrap_or_default()),
                    ),
            )
            .into_any_element()
    }

    fn loading(&self, message: &str) -> AnyElement {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.0))
            .text_color(rgba(theme::TEXT_MUTED))
            .child(message.to_string())
            .into_any_element()
    }

    fn failure(&self, message: String, cx: &mut Context<Self>) -> AnyElement {
        let symbol = self.app.read(cx).detail.symbol.clone();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgba(theme::WARN))
                    .child(message),
            )
            .child(
                Button::new("retry-detail")
                    .label("重试")
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(symbol) = symbol.clone() {
                            this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                        }
                    })),
            )
            .into_any_element()
    }

    fn price_axis(&self, price: PriceRange) -> impl IntoElement {
        let labels: Vec<String> = (0..5)
            .map(|index| {
                let ratio = 1.0 - index as f64 / 4.0;
                let value = price.min + price.span() * ratio;
                format!("{value:.2}")
            })
            .collect();
        div()
            .absolute()
            .top(px(0.0))
            .right(px(0.0))
            .bottom(px(charts::TIME_AXIS_HEIGHT))
            .w(px(charts::AXIS_WIDTH))
            .flex()
            .flex_col()
            .justify_between()
            .items_end()
            .pr(px(6.0))
            .py(px(2.0))
            .children(
                labels
                    .into_iter()
                    .map(|label| theme::mono(label, 9.0, theme::TEXT_FAINT)),
            )
    }

    fn time_axis(&self, labels: Vec<String>) -> impl IntoElement {
        div()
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
                    .map(|label| theme::mono(label, 9.0, theme::TEXT_FAINT)),
            )
    }

    fn tooltip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hover = self.hover?;
        let bounds = self.chart_bounds.get();
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let data = app.detail.intraday.ready()?;
                let index = charts::intraday_index_at(bounds, data.points.len(), hover.x)?;
                let point = data.points.get(index)?;
                let change = (point.price - data.pre_close) / data.pre_close * 100.0;
                let color = PanBanApp::change_color(panban_core::direction_for(change));
                Some(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(charts::AXIS_WIDTH + 6.0))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(theme::mono(
                            format::intraday_time(point.timestamp),
                            9.5,
                            theme::TEXT_MUTED,
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(theme::mono(format::price(point.price), 10.5, color))
                                .child(theme::mono(format::percent(change), 10.0, color)),
                        )
                        .child(theme::mono(
                            format!(
                                "均价 {} · 量 {}",
                                format::price(point.avg_price),
                                format::volume(point.volume)
                            ),
                            9.0,
                            theme::TEXT_FAINT,
                        ))
                        .into_any_element(),
                )
            }
            DetailTab::Kline => {
                let data = app.detail.kline.ready()?;
                let index = charts::kline_index_at(
                    bounds,
                    self.kline_view.len(),
                    self.kline_view.start,
                    hover.x,
                )?;
                let bar = data.bars.get(index)?;
                let color = PanBanApp::change_color(panban_core::direction_for(
                    (bar.close - bar.open) / bar.open * 100.0,
                ));
                Some(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(charts::AXIS_WIDTH + 6.0))
                        .px(px(6.0))
                        .py(px(3.0))
                        .rounded(px(5.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(theme::mono(
                            format::day_label(bar.timestamp),
                            9.5,
                            theme::TEXT_MUTED,
                        ))
                        .child(theme::mono(
                            format!(
                                "开 {}  高 {}",
                                format::price(bar.open),
                                format::price(bar.high)
                            ),
                            9.5,
                            theme::TEXT,
                        ))
                        .child(theme::mono(
                            format!(
                                "低 {}  收 {}",
                                format::price(bar.low),
                                format::price(bar.close)
                            ),
                            9.5,
                            color,
                        ))
                        .child(theme::mono(
                            format!("量 {}", format::volume(bar.volume)),
                            9.0,
                            theme::TEXT_FAINT,
                        ))
                        .into_any_element(),
                )
            }
        }
    }

    fn chart(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (tab, intraday, kline) = {
            let app = self.app.read(cx);
            (
                app.detail.tab,
                app.detail.intraday.ready().cloned(),
                app.detail.kline.ready().cloned(),
            )
        };

        let (price, body): (PriceRange, AnyElement) = match tab {
            DetailTab::Intraday => {
                let state_error = self
                    .app
                    .read(cx)
                    .detail
                    .intraday
                    .error()
                    .map(str::to_string);
                let loading = self.app.read(cx).detail.intraday.is_loading();
                match intraday {
                    Some(data) if !data.points.is_empty() => {
                        let total = data.points.len();
                        if self.intraday_view.is_empty() {
                            self.intraday_view = Viewport::full(total);
                        }
                        self.intraday_view.clamp(total);
                        if self.intraday_view.is_full(total) {
                            self.intraday_view = Viewport::full(total);
                        }
                        let range = self.intraday_view;
                        let visible = IntradayData {
                            symbol: data.symbol.clone(),
                            pre_close: data.pre_close,
                            points: data.points[range.start.min(total)..range.end.min(total)]
                                .to_vec(),
                        };
                        let price = PriceRange::from_intraday(&visible).padded(0.04);
                        let chart = charts::intraday_chart(
                            visible.clone(),
                            price,
                            self.hover,
                            self.chart_bounds.clone(),
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.loading("当日暂无分时数据").into_any_element(),
                    ),
                    None if loading => (
                        PriceRange::new(0.0, 1.0),
                        self.loading("正在加载分时数据…").into_any_element(),
                    ),
                    None => (
                        PriceRange::new(0.0, 1.0),
                        self.failure(state_error.unwrap_or_else(|| "分时数据不可用".into()), cx),
                    ),
                }
            }
            DetailTab::Kline => {
                let state_error = self.app.read(cx).detail.kline.error().map(str::to_string);
                let loading = self.app.read(cx).detail.kline.is_loading();
                match kline {
                    Some(data) if !data.bars.is_empty() => {
                        let total = data.bars.len();
                        if self.kline_view.is_empty() {
                            let start = total.saturating_sub(DEFAULT_KLINE_BARS);
                            self.kline_view = Viewport { start, end: total };
                        }
                        self.kline_view.clamp(total);
                        let visible: Range<usize> = self.kline_view.start..self.kline_view.end;
                        let price = PriceRange::from_bars(&data.bars[visible.clone()]).padded(0.06);
                        let chart = charts::kline_chart(
                            data.clone(),
                            visible,
                            price,
                            self.hover,
                            self.chart_bounds.clone(),
                        )
                        .into_any_element();
                        (price, chart)
                    }
                    Some(_) => (
                        PriceRange::new(0.0, 1.0),
                        self.loading("暂无日K数据").into_any_element(),
                    ),
                    None if loading => (
                        PriceRange::new(0.0, 1.0),
                        self.loading("正在加载日K数据…").into_any_element(),
                    ),
                    None => (
                        PriceRange::new(0.0, 1.0),
                        self.failure(state_error.unwrap_or_else(|| "日K数据不可用".into()), cx),
                    ),
                }
            }
        };

        let time_labels = self.time_labels(cx);
        let tooltip = self.tooltip(cx);
        let axis = self.price_axis(price);
        let time_axis = self.time_axis(time_labels);

        div()
            .relative()
            .flex_1()
            .mx(px(10.0))
            .child(
                div()
                    .id("chart-surface")
                    .relative()
                    .size_full()
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let bounds = this.chart_bounds.get();
                        let x = f32::from(event.position.x) - f32::from(bounds.origin.x);
                        let y = f32::from(event.position.y) - f32::from(bounds.origin.y);
                        this.hover = Some(point(px(x), px(y)));
                        if this.dragging {
                            this.pan_to(x, bounds, cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.dragging = true;
                            this.drag_anchor = f32::from(event.position.x);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = false;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.dragging = false;
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        this.zoom(event, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(body)
                    .child(axis)
                    .child(time_axis)
                    .children(tooltip),
            )
            .into_any_element()
    }

    fn time_labels(&self, cx: &mut Context<Self>) -> Vec<String> {
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let Some(data) = app.detail.intraday.ready() else {
                    return Vec::new();
                };
                if data.points.is_empty() {
                    return Vec::new();
                }
                let indices = [0, data.points.len() / 2, data.points.len() - 1];
                indices
                    .into_iter()
                    .filter_map(|index| data.points.get(index))
                    .map(|point| format::intraday_time(point.timestamp))
                    .collect()
            }
            DetailTab::Kline => {
                let Some(data) = app.detail.kline.ready() else {
                    return Vec::new();
                };
                let range = &self.kline_view;
                if range.is_empty() {
                    return Vec::new();
                }
                [
                    range.start,
                    (range.start + range.end) / 2,
                    range.end.saturating_sub(1),
                ]
                .into_iter()
                .filter_map(|index| data.bars.get(index))
                .map(|bar| format::day_label(bar.timestamp))
                .collect()
            }
        }
    }

    fn pan_to(&mut self, x: f32, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let delta_px = x - self.drag_anchor;
        let app = self.app.read(cx);
        let (tab, total) = match app.detail.tab {
            DetailTab::Intraday => (
                DetailTab::Intraday,
                app.detail
                    .intraday
                    .ready()
                    .map_or(0, |data| data.points.len()),
            ),
            DetailTab::Kline => (
                DetailTab::Kline,
                app.detail.kline.ready().map_or(0, |data| data.bars.len()),
            ),
        };
        if total == 0 {
            return;
        }
        let width = f32::from(bounds.size.width) - charts::AXIS_WIDTH;
        let view = match tab {
            DetailTab::Intraday => &mut self.intraday_view,
            DetailTab::Kline => &mut self.kline_view,
        };
        let step = (width / view.len().max(1) as f32).max(1.0);
        let samples = (-delta_px / step).round() as i32;
        if samples != 0 {
            view.pan(samples, total);
            self.drag_anchor = x;
        }
    }

    fn zoom(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * 16.0,
        };
        if delta.abs() < 0.01 {
            return;
        }
        let bounds = self.chart_bounds.get();
        let plot_width = (f32::from(bounds.size.width) - charts::AXIS_WIDTH).max(1.0);
        let x = f32::from(event.position.x) - f32::from(bounds.origin.x);
        let ratio = ((x - 2.0) / plot_width).clamp(0.0, 1.0);
        let app = self.app.read(cx);
        match app.detail.tab {
            DetailTab::Intraday => {
                let total = app
                    .detail
                    .intraday
                    .ready()
                    .map_or(0, |data| data.points.len());
                self.intraday_view.zoom(delta, ratio, total, 20);
            }
            DetailTab::Kline => {
                let total = app.detail.kline.ready().map_or(0, |data| data.bars.len());
                self.kline_view.zoom(delta, ratio, total, 20);
            }
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let hover = self.hover;
        let bounds = self.chart_bounds.get();
        let row = |label: &'static str, value: String, color: u32| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(9.0))
                        .text_color(rgba(theme::TEXT_FAINT))
                        .child(label),
                )
                .child(theme::mono(value, 9.5, color))
        };

        let (open, high, low, close, volume, amount) = match app.detail.tab {
            DetailTab::Intraday => {
                let data = app.detail.intraday.ready();
                let point = data.and_then(|data| {
                    hover
                        .and_then(|hover| {
                            charts::intraday_index_at(bounds, data.points.len(), hover.x)
                        })
                        .and_then(|index| data.points.get(index))
                        .or_else(|| data.last())
                });
                let price = point.map(|point| point.price).unwrap_or(0.0);
                let volume = point.map(|point| point.volume).unwrap_or(0.0);
                let amount = point.map(|point| point.amount).unwrap_or(0.0);
                let quote = app
                    .detail
                    .symbol
                    .as_ref()
                    .and_then(|symbol| app.quotes.get(symbol));
                (
                    quote.map(|quote| quote.open).unwrap_or(price),
                    quote.map(|quote| quote.high).unwrap_or(price),
                    quote.map(|quote| quote.low).unwrap_or(price),
                    price,
                    volume,
                    amount,
                )
            }
            DetailTab::Kline => {
                let data = app.detail.kline.ready();
                let bar = data.and_then(|data| {
                    hover
                        .and_then(|hover| {
                            charts::kline_index_at(
                                bounds,
                                self.kline_view.len(),
                                self.kline_view.start,
                                hover.x,
                            )
                        })
                        .and_then(|index| data.bars.get(index))
                        .or_else(|| data.last())
                });
                (
                    bar.map(|bar| bar.open).unwrap_or(0.0),
                    bar.map(|bar| bar.high).unwrap_or(0.0),
                    bar.map(|bar| bar.low).unwrap_or(0.0),
                    bar.map(|bar| bar.close).unwrap_or(0.0),
                    bar.map(|bar| bar.volume).unwrap_or(0.0),
                    bar.map(|bar| bar.amount).unwrap_or(0.0),
                )
            }
        };
        let direction = panban_core::direction_for(close - open);
        let color = PanBanApp::change_color(direction);

        div()
            .h(px(30.0))
            .px(px(16.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(row("开", format::price(open), color))
            .child(row("高", format::price(high), color))
            .child(row("低", format::price(low), color))
            .child(row("收", format::price(close), color))
            .child(row("量", format::volume(volume), theme::TEXT_MUTED))
            .child(row("额", format::amount(amount), theme::TEXT_MUTED))
            .child(div().flex_1())
            .child(row(
                "数据",
                match &app.detail.symbol {
                    Some(symbol) => symbol.secid(),
                    None => "--".into(),
                },
                theme::TEXT_FAINT,
            ))
            .into_any_element()
    }
}

impl Render for DetailWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.app.read(cx).detail.tab;
        let header = self.header(cx);
        let tabs = self.tabs(tab, cx);
        let chart = self.chart(cx);
        let footer = self.footer(cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(header)
            .child(tabs)
            .child(chart)
            .child(footer)
    }
}

/// Focuses the detail window (switching its stock) or creates it.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    if app.read(cx).detail.symbol.is_none() {
        return Ok(());
    }
    if let Some(handle) = app.read(cx).detail_window {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return Ok(());
        }
        app.update(cx, |app, _| app.detail_window = None);
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = match app.read(cx).stored_detail_window {
        Some(window) => Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(
                px(window.width.max(MIN_WIDTH as u32) as f32),
                px(window.height.max(MIN_HEIGHT as u32) as f32),
            ),
        ),
        None => Bounds::centered(None, window_size, cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 个股".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: true,
        window_background: WindowBackgroundAppearance::Blurred,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let app_for_window = app.clone();
    let (handle, _view) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| DetailWindow::new(app_for_window, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    app.update(cx, |app, _| app.detail_window = Some(handle));
    Ok(())
}
