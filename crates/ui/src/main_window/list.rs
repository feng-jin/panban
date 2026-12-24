//! The watchlist rows and the scrolling list that holds them.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;
use panban_state::PanBanApp;
use panban_watchlist::Symbol;

use super::MainWindow;
use super::REORDER_ANIMATION;
use super::preview::{DragPreview, WatchDrag};
use crate::format;
use crate::metrics::MainLayout;
use crate::rows::QuoteRow;
use crate::theme;

pub(super) struct Row {
    symbol: Symbol,
    quote: QuoteRow,
}

impl MainWindow {
    /// Position of a stock in the current order, for scrolling a row the
    /// keyboard reached into view.
    pub(super) fn row_index(&self, symbol: &Symbol, cx: &App) -> Option<usize> {
        self.app
            .read(cx)
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
    }

    fn handle_row_key(
        &mut self,
        symbol: &Symbol,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let direction: isize = match key {
            "up" => -1,
            "down" => 1,
            _ => 0,
        };
        if direction != 0 {
            if event.keystroke.modifiers.alt {
                let old_order = self.app.read(cx).symbols();
                let changed = self
                    .app
                    .update(cx, |app, cx| app.nudge_symbol(symbol, direction, cx));
                if changed {
                    self.animate_reorder(&old_order, cx);
                }
            } else {
                let Some(index) = self.row_index(symbol, cx) else {
                    return true;
                };
                let symbols = self.app.read(cx).symbols();
                let target = index
                    .saturating_add_signed(direction)
                    .min(symbols.len() - 1);
                self.scroll.scroll_to_item(target);
                if let Some((focus, _)) = self.row_focus.get(&symbols[target]) {
                    window.focus(focus, cx);
                }
            }
            return true;
        }
        if matches!(key, "enter" | "space") {
            crate::detail_window::toggle(self.app.clone(), symbol.clone(), cx);
            return true;
        }
        false
    }

    pub(super) fn rows(app: &PanBanApp) -> Vec<Row> {
        app.watchlist
            .items()
            .iter()
            .map(|item| {
                let symbol = item.symbol.clone();
                let quote = app.quotes.get(&symbol);
                let direction = quote.map(|q| q.direction()).unwrap_or(Direction::Flat);
                let warning = app.quote_warning(&symbol);
                let name = quote
                    .map(|q| q.name.clone())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| item.name.clone());
                let price = quote
                    .map(|q| format::price(q.last))
                    .unwrap_or_else(|| "--".into());
                let change = warning
                    .map(String::from)
                    .or_else(|| {
                        quote
                            .filter(|q| q.has_price() && q.prev_close > 0.)
                            .map(|q| format::percent(q.change_pct()))
                    })
                    .unwrap_or_else(|| "--".into());
                Row {
                    symbol,
                    quote: QuoteRow {
                        name,
                        price,
                        change,
                        direction,
                        delayed: warning.is_some(),
                    },
                }
            })
            .collect()
    }
    pub(super) fn row(
        &mut self,
        window: &mut Window,
        layout: MainLayout,
        index: usize,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.app.read(cx).detail_window().is_some()
            && self.app.read(cx).detail.symbol.as_ref() == Some(&row.symbol);
        let row_count = self.app.read(cx).watchlist.len();
        let style = self.app.read(cx).settings.display_style;
        let symbol = row.symbol.clone();
        // A stable id follows the stock across reorders, so hover/click state
        // does not jump to whichever row happened to occupy this index.
        let row_id = SharedString::from(format!("watch-row-{}-{:?}", symbol.code, symbol.market));
        let click_symbol = symbol.clone();
        let menu_symbol = symbol.clone();
        let menu_app = self.app.clone();
        let drag = WatchDrag {
            symbol: symbol.clone(),
            quote: row.quote.clone(),
        };
        let view = cx.entity();
        let key_view = view.clone();
        let key_symbol = symbol.clone();
        let focus = self
            .row_focus
            .entry(symbol.clone())
            .or_insert_with(|| {
                let handle = cx.focus_handle().tab_stop(true);
                // Tab can reach a row that is scrolled out of the two visible
                // slots, so bringing it into view is part of focusing it.
                let reveal = view.downgrade();
                let target = symbol.clone();
                let subscription = window.on_focus_in(&handle, cx, move |_, cx| {
                    if let Some(view) = reveal.upgrade()
                        && let Some(index) = view.read(cx).row_index(&target, cx)
                    {
                        view.read(cx).scroll.scroll_to_item(index);
                    }
                });
                (handle, subscription)
            })
            .0
            .clone();
        // Only keyboard focus draws the ring: a click focuses the row without
        // leaving a frame around it.
        let focus_visible = focus.is_focused(window) && window.last_input_was_keyboard();
        let label = format!(
            "{} {} {}",
            row.quote.name, row.quote.price, row.quote.change
        );

        let row = div()
            .id(row_id)
            .role(Role::Button)
            .aria_label(label)
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| {
                let handled = key_view.update(cx, |this, cx| {
                    this.handle_row_key(&key_symbol, event, window, cx)
                });
                if handled {
                    cx.stop_propagation();
                }
            })
            // Keep keyboard focus inside the row, including at the scroll edges.
            .border_1()
            .border_color(if focus_visible {
                cx.theme().ring
            } else {
                transparent_black()
            })
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(layout.row_pad - 1.))
            .h(px(layout.row))
            .rounded(px(layout.row_radius))
            .cursor(CursorStyle::PointingHand)
            .when(selected, |this| this.bg(cx.theme().accent))
            .when(self.drag.source.as_ref() == Some(&symbol), |this| {
                this.opacity(0.3)
            })
            .hover(|style| style.bg(cx.theme().secondary_hover))
            .on_click(cx.listener(move |this, _, _window, cx| {
                crate::detail_window::toggle(this.app.clone(), click_symbol.clone(), cx);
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
                    drag: drag.clone(),
                    style,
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
            .child(row.quote.render(&symbol.code, layout, style, cx))
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                open_menu(menu_app.clone(), menu_symbol.clone(), index, row_count, cx);
                cx.stop_propagation();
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
        &mut self,
        window: &mut Window,
        layout: MainLayout,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A row's tab stop lives as long as the stock stays in the list.
        let live: Vec<Symbol> = rows.iter().map(|row| row.symbol.clone()).collect();
        self.row_focus.retain(|symbol, _| live.contains(symbol));
        if rows.is_empty() {
            let app = self.app.clone();
            let state = app.read(cx);
            let failed = state.connection_error.is_some();
            let loading = !state.watchlist_loaded && !failed;
            let label = if failed {
                "自选加载失败 · 重试"
            } else {
                "＋ 添加自选"
            };
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .when(loading, |this| {
                    this.child(theme::caption(cx.theme().muted_foreground, "读取自选…").text_sm())
                })
                .when(!loading, |this| {
                    this.child(
                        Button::new("empty-add")
                            .label(label)
                            .small()
                            .ghost()
                            .text_color(if failed {
                                cx.theme().warning_foreground
                            } else {
                                cx.theme().primary
                            })
                            .on_click(move |_, _, cx| {
                                app.update(cx, |app, cx| {
                                    if failed {
                                        app.retry_quotes(cx);
                                    } else {
                                        app.open_search(cx);
                                    }
                                })
                            }),
                    )
                })
                .into_any_element();
        }

        let row_count = rows.len();
        let children: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| self.row(window, layout, index, row, cx))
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
                    .bg(cx.theme().primary),
            );
        }
        list.into_any_element()
    }
}

// GPUI Kit's inline context menu is clipped by a two-row host. Give the same
// semantic menu a small window so all actions (including remove) are reachable.
struct MenuWindow {
    menu: Entity<PopupMenu>,
    _dismiss: Subscription,
}

impl Render for MenuWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.menu.clone()
    }
}

const MENU_ROW: f32 = 25.;

fn menu_action(
    label: &'static str,
    shortcut: Option<&'static str>,
    destructive: bool,
) -> PopupMenuItem {
    let hint =
        shortcut.map(|key| Kbd::format(&Keystroke::parse(key).expect("known menu shortcut")));
    PopupMenuItem::element(move |_, cx| {
        div()
            .w_full()
            .h(px(MENU_ROW))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.5))
            .when(destructive, |this| this.text_color(cx.theme().danger))
            .child(label)
            .when_some(hint.clone(), |this, hint| {
                this.child(div().text_size(px(10.5)).child(hint))
            })
    })
    .accessibility_label(label)
}

fn open_menu(app: Entity<PanBanApp>, symbol: Symbol, index: usize, row_count: usize, cx: &mut App) {
    let state = app.read(cx);
    let bounds =
        crate::window_shell::beside_main(state, size(px(160.), px(5. * MENU_ROW + 44.)), cx);
    let options =
        crate::window_shell::panel_options("自选操作", bounds, state.settings.always_on_top);
    let name = state
        .watchlist
        .get(&symbol)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| symbol.code.clone());
    crate::window_shell::open_panel(
        app,
        panban_state::PanelKind::Menu,
        options,
        cx,
        move |menu_app, window, cx| {
            let menu_symbol = symbol;
            let menu = PopupMenu::build(window, cx, |menu, _, _| {
                let detail_app = menu_app.clone();
                let detail_symbol = menu_symbol.clone();
                let front_app = menu_app.clone();
                let front_symbol = menu_symbol.clone();
                let up_app = menu_app.clone();
                let up_symbol = menu_symbol.clone();
                let down_app = menu_app.clone();
                let down_symbol = menu_symbol.clone();
                let remove_app = menu_app.clone();
                let remove_symbol = menu_symbol.clone();
                menu.min_w(px(158.))
                    .max_w(px(158.))
                    .accessibility_label("自选操作")
                    .label(name)
                    .item(menu_action("查看详情", Some("enter"), false).on_click(
                        move |_, _, cx| {
                            detail_app
                                .update(cx, |app, cx| app.open_detail(detail_symbol.clone(), cx));
                            crate::detail_window::show(detail_app.clone(), cx);
                        },
                    ))
                    .item(PopupMenuItem::separator())
                    .item(
                        menu_action("移到最前", None, false)
                            .disabled(index == 0)
                            .on_click(move |_, _, cx| {
                                front_app.update(cx, |app, cx| {
                                    app.move_symbol_to_index(&front_symbol, 0, cx);
                                });
                            }),
                    )
                    .item(
                        menu_action("上移", Some("alt-up"), false)
                            .disabled(index == 0)
                            .on_click(move |_, _, cx| {
                                up_app.update(cx, |app, cx| {
                                    app.nudge_symbol(&up_symbol, -1, cx);
                                });
                            }),
                    )
                    .item(
                        menu_action("下移", Some("alt-down"), false)
                            .disabled(index + 1 >= row_count)
                            .on_click(move |_, _, cx| {
                                down_app.update(cx, |app, cx| {
                                    app.nudge_symbol(&down_symbol, 1, cx);
                                });
                            }),
                    )
                    .item(PopupMenuItem::separator())
                    .item(
                        menu_action("移除自选", None, true).on_click(move |_, _, cx| {
                            remove_app.update(cx, |app, cx| app.remove_symbol(&remove_symbol, cx));
                        }),
                    )
            });
            window.focus(&menu.focus_handle(cx), cx);
            let handle = window.window_handle();
            let dismiss = cx.subscribe(&menu, move |_, _, _: &DismissEvent, cx| {
                if menu_app.read(cx).panel_handle() == Some(handle) {
                    menu_app.update(cx, |app, cx| app.dismiss_panel(cx));
                }
            });
            MenuWindow {
                menu,
                _dismiss: dismiss,
            }
        },
    );
}
