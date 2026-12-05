//! The watchlist rows and the scrolling list that holds them.

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;
use panban_state::PanBanApp;
use panban_watchlist::{Board, Symbol};

use super::MainWindow;
use super::REORDER_ANIMATION;
use super::preview::{DragPreview, WatchDrag};
use crate::format;
use crate::metrics::MainLayout;
use crate::rows;
use crate::theme;

pub(super) struct Row {
    symbol: Symbol,
    name: String,
    code: String,
    board: String,
    price: String,
    change: String,
    direction: Direction,
}

impl MainWindow {
    pub(super) fn rows(app: &PanBanApp) -> Vec<Row> {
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
    pub(super) fn row(
        &self,
        layout: MainLayout,
        index: usize,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let style = self.app.read(cx).settings.display_style;
        let symbol = row.symbol.clone();
        // A stable id follows the stock across reorders, so hover/click state
        // does not jump to whichever row happened to occupy this index.
        let row_id = SharedString::from(format!("watch-row-{}-{:?}", symbol.code, symbol.market));
        let click_symbol = symbol.clone();
        let menu_symbol = symbol.clone();
        let menu_app = self.app.clone();
        let menu_width = layout.menu_width * 0.72;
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
                    style,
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
            .child(rows::values(
                row.price,
                row.change,
                row.direction,
                style,
                row_text,
            ))
            .context_menu(move |menu, _, _| {
                let app = menu_app.clone();
                let symbol = menu_symbol.clone();
                menu.min_w(px(menu_width)).max_w(px(menu_width)).item(
                    PopupMenuItem::new("移除自选")
                        .danger()
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| app.remove_symbol(&symbol, cx));
                        }),
                )
            });

        let Some(offset) = self.drag.slide.get(&symbol).copied() else {
            return row.into_any_element();
        };
        let animation_id = ElementId::Name(SharedString::from(format!(
            "watch-slide-{}-{}",
            self.drag.slide_generation, symbol.code
        )));
        div()
            .id(animation_id.clone())
            .flex_shrink_0()
            .child(row)
            .with_animation(
                animation_id,
                Animation::new(REORDER_ANIMATION).with_easing(ease_out_quint()),
                move |row, delta| row.relative().top(px(offset * (1.0 - delta))),
            )
            .into_any_element()
    }
    pub(super) fn list(
        &self,
        layout: MainLayout,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                        .label("添加自选")
                        .small()
                        .primary()
                        .on_click(cx.listener(move |_this, _, _, cx| {
                            app.update(cx, |app, cx| app.open_search(cx));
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
}
