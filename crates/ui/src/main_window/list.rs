//! The watchlist rows and the scrolling list that holds them.

use std::collections::HashSet;

use gpui_kit::base::{A11yDisabledExt as _, Transition};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;
use panban_state::PanBanApp;
use panban_watchlist::Symbol;

use super::MainWindow;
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
                self.app
                    .update(cx, |app, cx| app.nudge_symbol(symbol, direction, cx));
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
        // Keyboard users cannot right-click; Delete/Backspace removes the
        // focused row through the same undoable path as the context menu.
        if matches!(key, "delete" | "backspace") {
            let symbols = self.app.read(cx).symbols();
            let Some(index) = symbols.iter().position(|candidate| candidate == symbol) else {
                return true;
            };
            let target = symbols
                .get(index + 1)
                .or_else(|| {
                    index
                        .checked_sub(1)
                        .and_then(|previous| symbols.get(previous))
                })
                .cloned();
            let symbol = symbol.clone();
            self.app
                .update(cx, |app, cx| app.remove_symbol(&symbol, cx));
            if let Some(target) = target {
                if let Some(target_index) = self.row_index(&target, cx) {
                    self.scroll.scroll_to_item(target_index);
                }
                if let Some((focus, _)) = self.row_focus.get(&target) {
                    window.focus(focus, cx);
                }
            }
            return true;
        }
        if (key == "f10" && event.keystroke.modifiers.shift) || key == "contextmenu" {
            let Some(index) = self.row_index(symbol, cx) else {
                return true;
            };
            let row_count = self.app.read(cx).watchlist.len();
            open_menu(self.app.clone(), symbol.clone(), index, row_count, cx);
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
                let quote = app.quotes().get(&symbol);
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
            layout,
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
            .aria_selected(selected)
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
                view.update(cx, |this, cx| {
                    this.drag.gap = None;
                    this.drag.source = Some(drag.symbol.clone());
                    this.app.update(cx, |app, cx| app.set_drag_active(true, cx));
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

        let offset = self
            .drag
            .slide
            .get_mut(&symbol)
            .map(|slide| {
                let motion = cx.theme().motion_tokens();
                slide.sample(
                    Transition::new(motion.duration_normal).easing(motion.easing_move.clone()),
                    window,
                    cx,
                )
            })
            .unwrap_or(0.0);
        row.relative().top(px(offset)).into_any_element()
    }
    pub(super) fn list(
        &mut self,
        window: &mut Window,
        layout: MainLayout,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A row's tab stop lives as long as the stock stays in the list.
        let live: HashSet<Symbol> = rows.iter().map(|row| row.symbol.clone()).collect();
        self.row_focus.retain(|symbol, _| live.contains(symbol));
        self.drag.slide.retain(|symbol, _| live.contains(symbol));
        if rows.is_empty() {
            let app = self.app.clone();
            let state = app.read(cx);
            let failed = state.connection_error().is_some();
            let loading = !state.watchlist_loaded() && !failed;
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

// GPUI Kit's PopupMenu is an overlay inside a host window: its height cap
// subtracts an 8px margin on every side, so a dedicated menu window can never
// be exactly as tall as the menu. The watchlist host is only two rows tall,
// so the stock menu renders in its own window and draws the menu itself,
// keeping the semantic roles, focus, keyboard navigation and dismissal here.

const MENU_WIDTH: f32 = 160.;
const MENU_PADDING: f32 = 4.;
const MENU_BORDER: f32 = 1.;
const MENU_TITLE: f32 = 22.;
const MENU_ROW: f32 = 24.;
/// A 1px line with 3px margins above and below.
const MENU_SEPARATOR: f32 = 7.;

#[derive(Clone, Copy)]
enum MenuCommand {
    Detail,
    MoveToFront,
    MoveUp,
    MoveDown,
    Remove,
}

enum MenuEntry {
    Title(String),
    Separator,
    Action {
        label: &'static str,
        shortcut: Option<String>,
        keyshortcuts: Option<&'static str>,
        destructive: bool,
        disabled: bool,
        command: MenuCommand,
    },
}

/// Collects the menu's entries and its exact height, so adding a row grows
/// the window by the same amount and never leaves an empty strip below it.
struct MenuSpec {
    entries: Vec<MenuEntry>,
    height: f32,
}

impl MenuSpec {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            height: 2. * MENU_PADDING + 2. * MENU_BORDER,
        }
    }

    fn title(&mut self, title: String) {
        self.entries.push(MenuEntry::Title(title));
        self.height += MENU_TITLE;
    }

    fn action(
        &mut self,
        label: &'static str,
        shortcut: Option<&'static str>,
        destructive: bool,
        disabled: bool,
        command: MenuCommand,
    ) {
        let keyshortcuts = shortcut;
        let shortcut =
            shortcut.map(|key| Kbd::format(&Keystroke::parse(key).expect("known menu shortcut")));
        self.entries.push(MenuEntry::Action {
            label,
            shortcut,
            keyshortcuts,
            destructive,
            disabled,
            command,
        });
        self.height += MENU_ROW;
    }

    fn separator(&mut self) {
        self.entries.push(MenuEntry::Separator);
        self.height += MENU_SEPARATOR;
    }
}

struct MenuWindow {
    app: Entity<PanBanApp>,
    symbol: Symbol,
    entries: Vec<MenuEntry>,
    focus: FocusHandle,
    handle: AnyWindowHandle,
    selected: Option<usize>,
    typed_prefix: String,
}

impl MenuWindow {
    fn new(
        app: Entity<PanBanApp>,
        symbol: Symbol,
        entries: Vec<MenuEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            app,
            symbol,
            entries,
            focus,
            handle: window.window_handle(),
            selected: None,
            typed_prefix: String::new(),
        }
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        let handle = self.handle;
        self.app.update(cx, |app, cx| {
            if app.panel_handle() == Some(handle) {
                app.dismiss_panel(cx);
            }
        });
    }

    fn run(&mut self, command: MenuCommand, cx: &mut Context<Self>) {
        match command {
            MenuCommand::Detail => {
                let symbol = self.symbol.clone();
                self.app.update(cx, |app, cx| app.open_detail(symbol, cx));
                crate::detail_window::show(self.app.clone(), cx);
            }
            MenuCommand::MoveToFront => {
                let symbol = self.symbol.clone();
                self.app
                    .update(cx, |app, cx| app.move_symbol_to_index(&symbol, 0, cx));
            }
            MenuCommand::MoveUp => {
                let symbol = self.symbol.clone();
                self.app
                    .update(cx, |app, cx| app.nudge_symbol(&symbol, -1, cx));
            }
            MenuCommand::MoveDown => {
                let symbol = self.symbol.clone();
                self.app
                    .update(cx, |app, cx| app.nudge_symbol(&symbol, 1, cx));
            }
            MenuCommand::Remove => {
                let symbol = self.symbol.clone();
                self.app
                    .update(cx, |app, cx| app.remove_symbol(&symbol, cx));
            }
        }
        self.dismiss(cx);
    }

    fn enabled_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry {
                MenuEntry::Action {
                    disabled: false, ..
                } => Some(index),
                _ => None,
            })
            .collect()
    }

    fn select_step(&mut self, step: isize, cx: &mut Context<Self>) {
        let enabled = self.enabled_indices();
        let Some(&first) = enabled.first() else {
            return;
        };
        let next = match self
            .selected
            .and_then(|selected| enabled.iter().position(|&index| index == selected))
        {
            Some(position) => {
                let len = enabled.len() as isize;
                enabled[(position as isize + step).clamp(0, len - 1) as usize]
            }
            None if step >= 0 => first,
            None => *enabled.last().expect("enabled is not empty"),
        };
        if self.selected != Some(next) {
            self.selected = Some(next);
            cx.notify();
        }
    }

    fn select_edge(&mut self, first: bool, cx: &mut Context<Self>) {
        let enabled = self.enabled_indices();
        let next = if first {
            enabled.first().copied()
        } else {
            enabled.last().copied()
        };
        if self.selected != next {
            self.selected = next;
            cx.notify();
        }
    }

    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(MenuEntry::Action {
            disabled: false,
            command,
            ..
        }) = self.entries.get(index)
        else {
            return;
        };
        let command = *command;
        self.run(command, cx);
    }

    fn handle_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let single_char = key.chars().count() == 1
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform;
        if !single_char {
            self.typed_prefix.clear();
        }
        let handled = match key {
            "escape" => {
                self.dismiss(cx);
                true
            }
            "enter" | "space" => {
                let index = self
                    .selected
                    .or_else(|| self.enabled_indices().first().copied());
                if let Some(index) = index {
                    self.activate(index, cx);
                }
                true
            }
            "up" => {
                self.select_step(-1, cx);
                true
            }
            "down" => {
                self.select_step(1, cx);
                true
            }
            "home" => {
                self.select_edge(true, cx);
                true
            }
            "end" => {
                self.select_edge(false, cx);
                true
            }
            _ if single_char => {
                self.typed_prefix.push_str(&key.to_lowercase());
                let prefix = self.typed_prefix.to_lowercase();
                if let Some(index) =
                    self.entries
                        .iter()
                        .enumerate()
                        .find_map(|(index, entry)| match entry {
                            MenuEntry::Action {
                                label,
                                disabled: false,
                                ..
                            } if label.to_lowercase().starts_with(&prefix) => Some(index),
                            _ => None,
                        })
                {
                    self.selected = Some(index);
                    cx.notify();
                }
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &MenuEntry,
        position: usize,
        set_size: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match entry {
            MenuEntry::Title(title) => div()
                .id(("stock-menu-title", index))
                .role(Role::Label)
                .aria_label(title.clone())
                .h(px(MENU_TITLE))
                .w_full()
                .px(px(8.))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(title.clone())
                .into_any_element(),
            MenuEntry::Separator => div()
                .h(px(1.))
                .w_full()
                .my(px(3.))
                .mx(px(-MENU_PADDING))
                .bg(cx.theme().border)
                .into_any_element(),
            MenuEntry::Action {
                label,
                shortcut,
                keyshortcuts,
                destructive,
                disabled,
                ..
            } => {
                let selected = self.selected == Some(index);
                let active = selected && !*disabled;
                let base = if *disabled {
                    cx.theme().muted_foreground
                } else if *destructive {
                    cx.theme().danger
                } else {
                    cx.theme().foreground
                };
                let fg = if active && !*destructive {
                    cx.theme().accent_foreground
                } else {
                    base
                };
                let mut row = div()
                    .id(("stock-menu-action", index))
                    .role(Role::MenuItem)
                    .aria_label(*label)
                    .aria_position_in_set(position)
                    .aria_size_of_set(set_size)
                    .aria_selected(selected)
                    .when_some(*keyshortcuts, |this, keys| this.aria_keyshortcuts(keys))
                    .h(px(MENU_ROW))
                    .w_full()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .text_size(px(11.5))
                    .text_color(fg)
                    .cursor(if *disabled {
                        CursorStyle::Arrow
                    } else {
                        CursorStyle::PointingHand
                    })
                    .when(active, |this| {
                        this.bg(if *destructive {
                            cx.theme().danger.opacity(0.12)
                        } else {
                            cx.theme().accent
                        })
                    })
                    .child(*label)
                    .when_some(shortcut.clone(), |this, hint| {
                        this.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if active && !*destructive {
                                    fg
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(hint),
                        )
                    });
                if !*disabled {
                    row = row
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            let next = if *hovered { Some(index) } else { None };
                            if next.is_some() && this.selected != next {
                                this.selected = next;
                                cx.notify();
                            } else if next.is_none() && this.selected == Some(index) {
                                this.selected = None;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx)));
                }
                row.a11y_disabled(*disabled).into_any_element()
            }
        }
    }
}

impl Render for MenuWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let set_size = self
            .entries
            .iter()
            .filter(|entry| matches!(entry, MenuEntry::Action { .. }))
            .count();
        let mut position = 0;
        let children = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let entry_position = if matches!(entry, MenuEntry::Action { .. }) {
                    position += 1;
                    position
                } else {
                    0
                };
                self.render_entry(index, entry, entry_position, set_size, cx)
            })
            .collect::<Vec<_>>();
        div()
            .id("stock-menu")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .role(Role::Menu)
            .aria_label("自选操作")
            .bg(cx.theme().popover)
            .rounded(cx.theme().window_radius)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .p(px(MENU_PADDING))
            .on_key_down(cx.listener(Self::handle_key))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss(cx)))
            .children(children)
    }
}

fn open_menu(app: Entity<PanBanApp>, symbol: Symbol, index: usize, row_count: usize, cx: &mut App) {
    let state = app.read(cx);
    let name = state
        .watchlist
        .get(&symbol)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| symbol.code.clone());
    let always_on_top = state.settings.always_on_top;
    let mut spec = MenuSpec::new();
    spec.title(name);
    spec.action("查看详情", Some("enter"), false, false, MenuCommand::Detail);
    spec.separator();
    spec.action(
        "移到最前",
        None,
        false,
        index == 0,
        MenuCommand::MoveToFront,
    );
    spec.action(
        "上移",
        Some("alt-up"),
        false,
        index == 0,
        MenuCommand::MoveUp,
    );
    spec.action(
        "下移",
        Some("alt-down"),
        false,
        index + 1 >= row_count,
        MenuCommand::MoveDown,
    );
    spec.separator();
    spec.action("移除自选", None, true, false, MenuCommand::Remove);

    let bounds = crate::window_shell::beside_main(state, size(px(MENU_WIDTH), px(spec.height)), cx);
    let options = crate::window_shell::panel_options("自选操作", bounds, always_on_top);
    crate::window_shell::open_panel(
        app,
        panban_state::PanelKind::Menu,
        options,
        cx,
        move |menu_app, window, cx| MenuWindow::new(menu_app, symbol, spec.entries, window, cx),
    );
}

#[cfg(test)]
mod tests {
    use super::{
        MENU_BORDER, MENU_PADDING, MENU_ROW, MENU_SEPARATOR, MENU_TITLE, MenuCommand, MenuSpec,
    };

    #[test]
    fn the_stock_menu_window_is_exactly_the_menu_height() {
        let mut spec = MenuSpec::new();
        spec.title("贵州茅台".into());
        spec.action("查看详情", None, false, false, MenuCommand::Detail);
        spec.separator();
        for command in [
            MenuCommand::MoveToFront,
            MenuCommand::MoveUp,
            MenuCommand::MoveDown,
        ] {
            spec.action("移动", None, false, false, command);
        }
        spec.separator();
        spec.action("移除自选", None, true, false, MenuCommand::Remove);

        let expected =
            2. * MENU_PADDING + 2. * MENU_BORDER + MENU_TITLE + 5. * MENU_ROW + 2. * MENU_SEPARATOR;
        assert_eq!(spec.height, expected);
        assert_eq!(spec.height, 166.);
    }
}
