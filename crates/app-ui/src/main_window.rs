//! The floating watchlist window: the product's front door.

use std::time::Duration;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{Direction, FeedStatus};
use panban_watchlist::{Board, Symbol};

use std::collections::HashMap;

use crate::drag::DragState;
use crate::format;
use crate::metrics::MainLayout;
use crate::rows;
use crate::theme;
use panban_state::{PanBanApp, UiRequest};

const REORDER_ANIMATION: Duration = Duration::from_millis(180);

struct Row {
    symbol: Symbol,
    name: String,
    code: String,
    board: String,
    price: String,
    change: String,
    direction: Direction,
}

/// Payload carried by a watchlist row drag. The move resolves the current
/// position by symbol, so a quote-driven re-render during the drag cannot
/// stale it.
#[derive(Clone)]
struct WatchDrag {
    symbol: Symbol,
    name: String,
    price: String,
    change: String,
    direction: Direction,
}

/// The small card that follows the cursor while a row is dragged.
struct DragPreview {
    name: String,
    code: String,
    price: String,
    change: String,
    direction: Direction,
    font_size: f32,
    width: f32,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let color = theme::change_color(self.direction);
        let font = self.font_size;
        let text = rows::RowText::preview(font);
        div()
            .w(px(self.width))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px((self.font_size * 0.8).max(8.0)))
            .py(px((self.font_size * 0.58).max(5.0)))
            .rounded(px(9.0))
            .bg(rgba(theme::MENU))
            .border_1()
            .border_color(rgba(theme::ACCENT))
            .shadow_lg()
            .child(div().w(px(3.0)).h(px(28.0)).rounded_full().bg(rgba(color)))
            .child(div().flex_1().child(rows::identity(
                self.name.clone(),
                self.code.clone(),
                None::<SharedString>,
                text,
            )))
            .child(rows::values(
                self.price.clone(),
                self.change.clone(),
                self.direction,
                text,
            ))
            // A short fade-in makes the card feel picked up rather than
            // teleported under the cursor.
            .with_animation(
                "watch-drag-preview",
                Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                |preview, delta| preview.opacity(delta),
            )
    }
}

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
            // The state cannot open a window, so it queues requests; a hidden
            // window does not render, hence the deferred drain as well.
            let entity = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = entity.update(cx, |this, cx| this.drain_ui_requests(cx));
            });
            cx.notify();
        });
        Self {
            app,
            input,
            scroll: ScrollHandle::new(),
            drag: DragState::default(),
            drag_cancel_seen,
            _observe: observe,
            _subscriptions: vec![subscription, bounds],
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
                        .map(|q| {
                            if q.has_price() {
                                format::percent(q.change_pct())
                            } else {
                                "--".to_string()
                            }
                        })
                        .unwrap_or_else(|| "--".into()),
                    direction,
                    symbol,
                }
            })
            .collect()
    }

    fn header(
        &self,
        layout: MainLayout,
        passthrough: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = self.app.clone();
        let is_mock = self.app.read(cx).is_mock();
        // Windows drags through `WindowControlArea::Drag` (the OS answers
        // HTCAPTION and moves the window before GPUI sees the click), while
        // macOS uses `start_window_move` below. Registering the native region
        // only when the window is unlocked is therefore the only way the drag
        // lock can hold on Windows without a second geometry API.
        let locked = self.app.read(cx).settings.locked;
        let drag_area = div()
            .id("titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap(px((layout.header * 0.06).max(1.0)))
            .when(!locked, |this| {
                this.window_control_area(WindowControlArea::Drag)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.app.read(cx).settings.locked {
                        return;
                    }
                    window.start_window_move();
                }),
            )
            .child(
                div()
                    .size(px((layout.header * 0.17).max(4.0)))
                    .rounded_full()
                    .bg(rgba(if passthrough {
                        theme::WARN
                    } else {
                        theme::DOWN
                    })),
            )
            .child(
                theme::text(layout.header_font)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("盘伴"),
            )
            .when(!layout.compact, |this| {
                this.child(
                    div()
                        .text_size(px(layout.brand_font))
                        .text_color(rgba(theme::TEXT_FAINT))
                        .child("PANBAN"),
                )
            })
            .when(is_mock, |this| {
                this.child(
                    div()
                        .px(px(layout.header_pad_tight))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgba(theme::WARN_TINT))
                        .text_size(px(layout.badge_font))
                        .text_color(rgba(theme::WARN))
                        .child("模拟"),
                )
            });

        div()
            .h(px(layout.header))
            .flex_shrink_0()
            .pl(px(layout.header_pad))
            .pr(px(layout.header_pad_tight))
            .flex()
            .items_center()
            .child(drag_area)
            .child(
                theme::glyph_button_sized("add-stock", "+", layout.control, layout.glyph_font)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        app.update(cx, |app, cx| app.open_search(cx));
                        // Every entry starts from a clean field.
                        this.input
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        let handle = this.input.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    })),
            )
            .child(
                theme::glyph_button_sized("settings", "⚙", layout.control, layout.glyph_font)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(error) = crate::settings_window::show(this.app.clone(), cx) {
                            tracing::warn!(%error, "failed to open settings window");
                        }
                    })),
            )
            .child(
                theme::glyph_button_sized("hide-to-tray", "×", layout.control, layout.glyph_font)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |app, _| app.hide_main_window());
                    })),
            )
    }

    fn row(
        &self,
        layout: MainLayout,
        index: usize,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let symbol = row.symbol.clone();
        // A stable id follows the stock across reorders, so hover/click state
        // does not jump to whichever row happened to occupy this index.
        let row_id = SharedString::from(format!("watch-row-{}-{:?}", symbol.code, symbol.market));
        let menu_symbol = symbol.clone();
        let click_symbol = symbol.clone();
        let drag = WatchDrag {
            symbol: row.symbol.clone(),
            name: row.name.clone(),
            price: row.price.clone(),
            change: row.change.clone(),
            direction: row.direction,
        };
        let row_text = rows::RowText::from_layout(&layout);
        let view = cx.entity();

        let row = div()
            .id(row_id)
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(layout.row_pad))
            .h(px(layout.row))
            .rounded(px(layout.row_radius))
            .cursor(CursorStyle::PointingHand)
            .when(selected, |this| this.bg(rgba(theme::SURFACE_HOVER)))
            .when(self.drag.source.as_ref() == Some(&symbol), |this| {
                this.opacity(0.3)
            })
            .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                let symbol = click_symbol.clone();
                // Drill into the stock inside this window; no second window.
                this.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                if let Err(error) = crate::detail_window::show(this.app.clone(), cx) {
                    tracing::warn!(%error, "failed to open detail window");
                }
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
            .on_drag(drag, move |drag, _, _, cx| {
                // Capture the order before anything moves: the drop animation
                // interpolates every row from here to its new slot.
                let order = view
                    .read(cx)
                    .app
                    .read(cx)
                    .watchlist
                    .items()
                    .iter()
                    .map(|item| item.symbol.clone())
                    .collect();
                view.update(cx, |this, cx| {
                    this.drag.order = order;
                    this.drag.gap = None;
                    this.drag.source = Some(drag.symbol.clone());
                    this.app.update(cx, |app, _| app.drag_active = true);
                    cx.notify();
                });
                cx.new(|_| DragPreview {
                    name: drag.name.clone(),
                    code: drag.symbol.code.clone(),
                    price: drag.price.clone(),
                    change: drag.change.clone(),
                    direction: drag.direction,
                    font_size: row_text.name,
                    width: layout.preview_width,
                })
            })
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<WatchDrag>, window, cx| {
                    this.update_drag_gap(event.event.position, window, cx);
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &WatchDrag, _, cx| {
                this.finish_drag(dragged, index, cx);
            }))
            .child(rows::identity(
                row.name,
                row.code,
                Some(row.board),
                row_text,
            ))
            .child(rows::values(row.price, row.change, row.direction, row_text));

        let Some(offset) = self.drag.slide.get(&symbol).copied() else {
            return row.into_any_element();
        };
        let animation_id = ElementId::Name(SharedString::from(format!(
            "watch-slide-{}-{}",
            self.drag.slide_generation, symbol.code
        )));
        row.with_animation(
            animation_id,
            Animation::new(REORDER_ANIMATION).with_easing(ease_out_quint()),
            move |row, delta| row.relative().top(px(offset * (1.0 - delta))),
        )
        .into_any_element()
    }

    /// Maps the pointer to an insertion slot. The list is a normal scrolling
    /// viewport, so the slot is computed in content coordinates; this is also
    /// what lets the insertion line sit exactly between two rows.
    fn update_drag_gap(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drag.source.is_none() {
            return;
        }
        self.drag.position = position;
        let layout = MainLayout::for_compact(self.app.read(cx).settings.compact);
        let bounds = self.scroll.bounds();
        let inside = position.x >= bounds.left()
            && position.x <= bounds.right()
            && position.y >= bounds.top()
            && position.y <= bounds.bottom();
        if !inside {
            self.set_autoscroll(None, cx);
            if self.drag.gap.take().is_some() {
                cx.notify();
            }
            return;
        }

        // Holding a dragged row near an edge scrolls the viewport, so the
        // gesture also works for rows that start outside the two-row viewport.
        let edge = (layout.row * 0.35).max(12.0);
        let direction = if position.y < bounds.top() + px(edge) {
            Some(-1.0)
        } else if position.y > bounds.bottom() - px(edge) {
            Some(1.0)
        } else {
            None
        };
        self.set_autoscroll(direction, cx);

        let len = self.app.read(cx).watchlist.len();
        let gap = self.drag_gap_at(position, len, layout);
        if self.drag.gap != gap {
            self.drag.gap = gap;
            cx.notify();
        }
    }

    fn drag_gap_at(
        &self,
        position: Point<Pixels>,
        len: usize,
        layout: MainLayout,
    ) -> Option<usize> {
        let bounds = self.scroll.bounds();
        if position.x < bounds.left()
            || position.x > bounds.right()
            || position.y < bounds.top()
            || position.y > bounds.bottom()
        {
            return None;
        }
        let y = f32::from(position.y - bounds.top() - self.scroll.offset().y);
        if y <= 0.0 {
            return Some(0);
        }
        let step = layout.row_step();
        let index = (y / step).floor() as usize;
        if index >= len {
            return Some(len);
        }
        let within = y - index as f32 * step;
        let gap = if within > layout.row * 0.5 {
            index + 1
        } else {
            index
        };
        Some(gap.min(len))
    }

    fn set_autoscroll(&mut self, direction: Option<f32>, cx: &mut Context<Self>) {
        if self.drag.autoscroll_direction == direction {
            return;
        }
        if let Some(direction) = direction {
            let at_limit = if direction < 0.0 {
                self.scroll.offset().y >= px(0.0)
            } else {
                self.scroll.offset().y <= -self.scroll.max_offset().y
            };
            if at_limit {
                // Cancel a task started for the opposite edge before returning.
                self.stop_autoscroll();
                return;
            }
        }
        self.drag.autoscroll_direction = direction;
        self.drag.autoscroll_generation = self.drag.autoscroll_generation.wrapping_add(1);
        let generation = self.drag.autoscroll_generation;
        let Some(direction) = direction else {
            return;
        };

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.drag.autoscroll_generation != generation
                            || this.drag.source.is_none()
                        {
                            return false;
                        }
                        let current = f32::from(this.scroll.offset().y);
                        let max = f32::from(this.scroll.max_offset().y);
                        // The scroll offset is negative below the first row, so
                        // dragging towards the bottom edge decreases it.
                        let next = (current - direction * 10.0).clamp(-max, 0.0);
                        if (next - current).abs() < 0.5 {
                            this.drag.autoscroll_direction = None;
                            return false;
                        }
                        this.scroll.set_offset(point(px(0.0), px(next)));
                        let len = this.app.read(cx).watchlist.len();
                        let layout = MainLayout::for_compact(this.app.read(cx).settings.compact);
                        let gap = this.drag_gap_at(this.drag.position, len, layout);
                        if this.drag.gap != gap {
                            this.drag.gap = gap;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_autoscroll(&mut self) {
        self.drag.autoscroll_direction = None;
        self.drag.autoscroll_generation = self.drag.autoscroll_generation.wrapping_add(1);
    }

    fn finish_drag(&mut self, dragged: &WatchDrag, row_index: usize, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        let was_active = self.drag.source.take().is_some();
        let gap = self.drag.gap.take();
        if !was_active {
            self.drag.order.clear();
            cx.notify();
            return;
        }
        let gap = gap.unwrap_or(row_index);
        let old_order = std::mem::take(&mut self.drag.order);
        let changed = self.app.update(cx, |app, cx| {
            app.drag_active = false;
            app.move_symbol_to_gap(&dragged.symbol, gap, cx)
        });
        if changed {
            self.animate_reorder(&old_order, cx);
        }
        cx.notify();
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        if self.app.read(cx).drag_active {
            self.app.update(cx, |app, _| app.drag_active = false);
        }
        let had_source = self.drag.source.take().is_some();
        if self.drag.gap.take().is_some() || !self.drag.order.is_empty() || had_source {
            self.drag.order.clear();
            cx.notify();
        }
    }

    /// FLIP: after the model has already reordered, start every row at its old
    /// vertical offset and animate it back to zero. Rows that did not move get
    /// no animation element at all.
    fn animate_reorder(&mut self, old_order: &[Symbol], cx: &mut Context<Self>) {
        let new_order: Vec<Symbol> = self
            .app
            .read(cx)
            .watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect();
        let old_positions: HashMap<Symbol, usize> = old_order
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, symbol)| (symbol, index))
            .collect();

        let step = MainLayout::for_compact(self.app.read(cx).settings.compact).row_step();
        self.drag.slide.clear();
        for (new_index, symbol) in new_order.iter().enumerate() {
            let Some(old_index) = old_positions.get(symbol).copied() else {
                continue;
            };
            let offset = (old_index as f32 - new_index as f32) * step;
            if offset.abs() > 0.5 {
                self.drag.slide.insert(symbol.clone(), offset);
            }
        }
        self.drag.slide_generation = self.drag.slide_generation.wrapping_add(1);

        // Drop the offsets once the rows have settled, so ordinary renders do
        // not keep wrapping every row in an animation element.
        let generation = self.drag.slide_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.drag.slide_generation == generation {
                    this.drag.slide.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn list(&self, layout: MainLayout, rows: Vec<Row>, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            let app = self.app.clone();
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(layout.body_side + 4.0))
                .child(
                    div()
                        .text_size(px(layout.empty_font))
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
                            this.input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            let handle = this.input.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
                .into_any_element();
        }

        let row_count = rows.len();
        let children: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| self.row(layout, index, row, cx))
            .collect();
        let mut list = div()
            .id("watchlist")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(layout.gap))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel_drag(cx)),
            )
            .children(children);

        if let Some(gap) = self.drag.gap {
            // A thin accent line sits exactly on the gap boundary, in content
            // coordinates, so it scrolls with the rows and never shifts layout.
            let step = layout.row_step();
            let content_height = row_count as f32 * step - layout.gap;
            let top = (gap as f32 * step - 1.5).clamp(0.0, (content_height - 3.0).max(0.0));
            list = list.child(
                div()
                    .absolute()
                    .left(px(layout.body_side))
                    .right(px(layout.body_side))
                    .top(px(top))
                    .h(px(3.0))
                    .rounded_full()
                    .bg(rgba(theme::ACCENT)),
            );
        }
        list.into_any_element()
    }

    fn search_overlay(&self, layout: MainLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let hits = app.search.hits.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();

        let results = if let Some(error) = error {
            div()
                .p(px(layout.body_side + 2.0))
                .text_size(px(layout.list_font))
                .text_color(rgba(theme::WARN))
                .child(error)
        } else if hits.is_empty() {
            div()
                .p(px(layout.body_side + 2.0))
                .text_size(px(layout.list_font))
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
                        .px(px(layout.row_pad))
                        .py(px((layout.row_pad * 0.75).max(4.0)))
                        .rounded(px(layout.row_radius))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if already {
                                return;
                            }
                            this.app
                                .update(cx, |app, cx| app.add_symbol(&hit_for_add, cx));
                        }))
                        .child(rows::identity(
                            name,
                            code,
                            Some(board),
                            rows::RowText::search(&layout),
                        ))
                        .child(if already {
                            div()
                                .text_size(px(layout.secondary_font))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .child("已添加")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(layout.list_font + 2.0))
                                .text_color(rgba(theme::ACCENT))
                                .child("+")
                                .into_any_element()
                        })
                }))
        };

        div()
            .id("search-page")
            .size_full()
            .rounded(px(layout.radius))
            .bg(rgba(theme::PANEL_SOLID))
            .flex()
            .flex_col()
            .p(px(layout.body_side + 2.0))
            .gap(px(layout.body_side + 1.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(layout.body_side))
                    .child(
                        div().flex_1().child(
                            Input::new(&self.input)
                                .w_full()
                                .text_size(px(layout.list_font + 1.0)),
                        ),
                    )
                    .child(
                        theme::glyph_button_sized(
                            "close-search",
                            "×",
                            layout.control,
                            layout.glyph_font,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |app, cx| app.close_search(cx));
                        })),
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
                    .text_size(px(layout.secondary_font))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child(if layout.compact {
                        "回车添加 · × 返回"
                    } else {
                        "回车添加第一条结果 · 点击右上角 × 返回"
                    }),
            )
    }

    fn footer(&self, layout: MainLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let status = app.feed_status();
        let count = app.watchlist.len();
        let color = match status {
            FeedStatus::Live => theme::SUCCESS,
            FeedStatus::Closed => theme::TEXT_FAINT,
            FeedStatus::Delayed => theme::WARN,
            FeedStatus::Stale | FeedStatus::Offline => theme::DANGER,
        };
        let label = status.label().to_string();
        let updated = app.last_update_label.clone();
        let session = app.session.label().to_string();
        let status_text = if status == FeedStatus::Closed {
            session
        } else {
            label
        };
        // The compact footer drops "自选" so the timestamp keeps a visible gap
        // at the 140pt minimum width.
        let footer_text = if layout.compact {
            format!("{count}只 · {status_text}")
        } else {
            format!("自选 {count} 只 · {status_text}")
        };

        div()
            .h(px(layout.footer))
            .flex_shrink_0()
            .px(px(layout.footer_pad))
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(rgba(theme::HAIRLINE))
            .bg(rgba(theme::PANEL_SOLID))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px((layout.footer_pad * 0.6).max(3.0)))
                    .child(
                        div()
                            .size(px((layout.footer_font * 0.5).max(3.0)))
                            .rounded_full()
                            .bg(rgba(color)),
                    )
                    .child(
                        div()
                            .text_size(px(layout.footer_font))
                            .text_color(rgba(theme::TEXT_MUTED))
                            .child(footer_text),
                    ),
            )
            .child(theme::mono(updated, layout.footer_font, theme::TEXT_FAINT))
    }

    fn row_menu(&self, layout: MainLayout, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.app.read(cx).row_menu.clone()?;
        let symbol = menu.symbol.clone();
        let name = self
            .app
            .read(cx)
            .watchlist
            .get(&symbol)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| symbol.code.clone());
        let frame = self.app.read(cx).last_frame;
        let window_width = frame
            .map(|frame| frame.width as f32)
            .unwrap_or(layout.width);
        let window_height = frame
            .map(|frame| frame.height as f32)
            .unwrap_or(layout.window_height() as f32);
        let x = menu
            .x
            .min((window_width - layout.menu_width - 4.0).max(4.0));
        // Flip above the row when the menu would fall outside the window.
        let y = if menu.y + layout.menu_height > window_height - 4.0 {
            (menu.y - layout.menu_height).max(4.0)
        } else {
            menu.y
        };
        let remove_symbol = symbol.clone();
        let move_up_symbol = symbol.clone();
        let move_down_symbol = symbol.clone();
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
                        .w(px(layout.menu_width))
                        .p(px(layout.menu_pad))
                        .rounded(px(layout.row_radius + 1.0))
                        .bg(rgba(theme::MENU))
                        .border_1()
                        .border_color(rgba(theme::HAIRLINE))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(layout.menu_title_font))
                                .text_color(rgba(theme::TEXT_FAINT))
                                .px(px(layout.menu_pad + 2.0))
                                .py(px((layout.menu_item_pad * 0.6).max(1.0)))
                                .child(name),
                        )
                        .child(
                            div()
                                .id("menu-open")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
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
                                .id("menu-up")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("上移")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let symbol = move_up_symbol.clone();
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |app, cx| {
                                                app.move_symbol(&symbol, -1, cx)
                                            });
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-down")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::TEXT))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("下移")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener({
                                        let symbol = move_down_symbol.clone();
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |app, cx| {
                                                app.move_symbol(&symbol, 1, cx)
                                            });
                                        }
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .id("menu-remove")
                                .px(px(layout.menu_pad + 2.0))
                                .py(px(layout.menu_item_pad))
                                .rounded(px((layout.row_radius - 1.0).max(3.0)))
                                .text_size(px(layout.menu_font))
                                .text_color(rgba(theme::UP))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(rgba(theme::SURFACE_HOVER)))
                                .child("删除自选")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |app, cx| {
                                            app.remove_symbol(&remove_symbol, cx)
                                        });
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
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
        let row_menu = self.row_menu(layout, cx);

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

        let main_panel = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(layout.radius))
            .bg(rgba(theme::PANEL))
            .overflow_hidden()
            .child(self.header(layout, passthrough, cx))
            .child(body)
            .child(self.footer(layout, cx));

        // Search replaces the whole panel: no overlay, so a click can never slip
        // through to the list or the header buttons underneath.
        let panel = if search_open {
            self.search_overlay(layout, cx).into_any_element()
        } else {
            main_panel.into_any_element()
        };

        let panel = match row_menu {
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
        titlebar: Some(crate::window_shell::titlebar("盘伴 PanBan")),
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
