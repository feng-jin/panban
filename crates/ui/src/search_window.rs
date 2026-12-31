//! The add-a-security palette.
//!
//! GPUI Kit owns the query field and fixed-height virtualized results.
//! PanBanApp owns the remote search and the watchlist; rows add the
//! stock-specific presentation. Clicking anywhere or pressing Enter confirms the same action.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::empty::{Empty, EmptyHeader, EmptyTitle};
use gpui_kit::component::input::SelectAll;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::{Board, Symbol};

use crate::theme;

const WIDTH: f32 = 320.0;
// GPUI Kit's large Command at the 12px theme font: 33px input + 1px divider,
// 35px item rows (26px content + 2 × 4.5px padding), and the 3px list padding
// on each side.
const HEADER_HEIGHT: f32 = 34.;
const ROW_HEIGHT: f32 = 35.;
const FOOTER_HEIGHT: f32 = 30.;
const RESULTS_PADDING: f32 = 3.;
// The default frame holds five complete results and a one-point outer border.
const HEIGHT: f32 = HEADER_HEIGHT + 5. * ROW_HEIGHT + 2. * RESULTS_PADDING + FOOTER_HEIGHT + 2.;

#[derive(Clone, PartialEq, Eq)]
struct SearchModel {
    query: String,
    hits: Vec<SearchHit>,
    loading: bool,
    error: Option<String>,
    watchlist: Vec<Symbol>,
    write_failed: bool,
}

impl SearchModel {
    fn new(app: &PanBanApp) -> Self {
        Self {
            query: app.search.query.clone(),
            hits: app.search.hits.clone(),
            loading: app.search.loading,
            error: app.search.error.clone(),
            write_failed: app.watchlist_error.is_some(),
            watchlist: app
                .watchlist
                .items()
                .iter()
                .map(|item| item.symbol.clone())
                .collect(),
        }
    }
}

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    command: Entity<CommandState>,
    model: SearchModel,
    input_loading: bool,
    _observe: Subscription,
    _keys: Subscription,
    added: Option<Symbol>,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_id = window.window_handle().window_id();
        let command = cx.new(|cx| CommandState::new(window, cx));
        command.update(cx, |state, cx| state.focus(window, cx));
        let model = SearchModel::new(app.read(cx));
        let input_loading = model.loading;
        if input_loading {
            command.update(cx, |state, cx| state.set_loading(true, window, cx));
        }
        let observe = cx.observe_in(&app, window, |this, app, window, cx| {
            let state = app.read(cx);
            let watchlist_same = state.watchlist.len() == this.model.watchlist.len()
                && state
                    .watchlist
                    .items()
                    .iter()
                    .zip(&this.model.watchlist)
                    .all(|(item, symbol)| &item.symbol == symbol);
            if state.search.query == this.model.query
                && state.search.hits == this.model.hits
                && state.search.loading == this.model.loading
                && state.search.error == this.model.error
                && state.watchlist_error.is_some() == this.model.write_failed
                && watchlist_same
            {
                return;
            }
            let model = SearchModel::new(state);
            if this.input_loading != model.loading {
                this.input_loading = model.loading;
                this.command
                    .update(cx, |state, cx| state.set_loading(model.loading, window, cx));
            }
            if this.model != model {
                if this.model.query != model.query || this.model.hits != model.hits {
                    this.added = None;
                }
                this.model = model;
                cx.notify();
            }
        });

        let key_app = app.clone();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != search_id {
                return;
            }
            let close_shortcut =
                event.keystroke.key == "w" && event.keystroke.modifiers.secondary(cx);
            if event.keystroke.key == "escape" || close_shortcut {
                crate::window_shell::close_later_and_refocus(window, key_app.clone(), cx);
                cx.stop_propagation();
            }
        });
        Self {
            app,
            command,
            model,
            input_loading,
            _observe: observe,
            _keys: keys,
            added: None,
        }
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(symbol) = self
            .app
            .read(cx)
            .search
            .hits
            .get(index)
            .map(|hit| hit.symbol.clone())
        else {
            return;
        };
        if self
            .app
            .update(cx, |app, cx| app.confirm_search_hit(index, cx))
        {
            crate::detail_window::show(self.app.clone(), cx);
        } else if self.app.read(cx).watchlist.contains(&symbol) {
            self.added = Some(symbol);
            self.command.update(cx, |state, cx| state.focus(window, cx));
            window.dispatch_action(Box::new(SelectAll), cx);
            cx.notify();
        }
    }

    fn item(hit: SearchHit, added: bool) -> CommandItem {
        let action = if added { "查看" } else { "添加" };
        let name = hit.name.clone();
        let category = if hit.symbol.is_index() {
            "指数"
        } else {
            hit.board.map(Board::label).unwrap_or("A股")
        };
        let subtitle = format!("{} · {}", hit.symbol.code, category);
        CommandItem::new()
            .label(format!("{action} {}", hit.name))
            .child(move |_, cx| {
                div()
                    .w_full()
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .overflow_hidden()
                            .child(theme::text(name.clone()).text_size(px(12.)).truncate())
                            .child(
                                theme::digits(subtitle.clone(), cx.theme().muted_foreground)
                                    .text_size(px(10.5))
                                    .flex_shrink_0(),
                            ),
                    )
                    .child(
                        theme::caption(
                            if added {
                                cx.theme().muted_foreground
                            } else {
                                cx.theme().primary
                            },
                            if added { "✓ 查看" } else { "＋ 添加" },
                        )
                        .text_size(px(10.5)),
                    )
            })
    }

    fn results(&mut self, cx: &mut Context<Self>) -> Command {
        let model = self.model.clone();
        let items = if model.error.is_some() {
            Vec::new()
        } else {
            model
                .hits
                .iter()
                .cloned()
                .map(|hit| {
                    let added = model.watchlist.contains(&hit.symbol);
                    Self::item(hit, added)
                })
                .collect::<Vec<_>>()
        };
        let query_app = self.app.clone();
        let confirm_view = cx.weak_entity();
        let cancel_app = self.app.clone();
        let retry_app = self.app.clone();
        let retry_query = model.query.clone();
        let error = model.error.clone();
        let muted = cx.theme().muted_foreground;
        let message = if model.write_failed {
            Some((
                "自选操作失败，请在悬浮窗查看".to_owned(),
                cx.theme().warning_foreground,
            ))
        } else {
            self.added
                .as_ref()
                .and_then(|symbol| self.app.read(cx).watchlist.get(symbol))
                .map(|item| (format!("已添加 {}", item.name), cx.theme().primary))
        };
        let close_app = self.app.clone();

        Command::new(&self.command)
            .items(items)
            .filterable(false)
            .large()
            .bordered(false)
            .size_full()
            .bg(cx.theme().background)
            .placeholder("代码、名称或拼音")
            .aria_label("代码、名称或拼音")
            .on_query(move |query, _, cx| {
                query_app.update(cx, |app, cx| app.search(query.to_owned(), cx));
            })
            .on_confirm(move |index, window, cx| {
                let _ = confirm_view.update(cx, |this, cx| this.confirm(index.row, window, cx));
            })
            .on_cancel(move |window, cx| {
                crate::window_shell::close_later_and_refocus(window, cancel_app.clone(), cx);
            })
            .empty(move |_, _, _| {
                let message = match error.clone() {
                    Some(error) => error,
                    None if model.query.trim().is_empty() => {
                        "试试输入「银行」或「600519」".to_string()
                    }
                    None => "没有找到匹配的股票或指数".to_string(),
                };
                let failed = error.is_some();
                let retry_app = retry_app.clone();
                let retry_query = retry_query.clone();
                let mut empty = Empty::new().header(
                    EmptyHeader::new()
                        .title(EmptyTitle::new().text_sm().text_color(muted).child(message)),
                );
                if failed {
                    empty = empty.child(
                        Button::new("search-retry")
                            .ghost()
                            .small()
                            .label("重试")
                            .on_click(move |_, _, cx| {
                                retry_app.update(cx, |app, cx| app.search(retry_query.clone(), cx));
                            }),
                    );
                }
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(empty)
            })
            .footer(move |_, _, cx| Self::footer_content(message.clone(), close_app.clone(), cx))
    }

    fn footer_content(
        message: Option<(String, Hsla)>,
        app: Entity<PanBanApp>,
        cx: &App,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut bar = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(FOOTER_HEIGHT))
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(muted);
        if let Some((msg, color)) = message {
            bar = bar.child(theme::caption(color, msg).text_size(px(10.5)).truncate());
        } else {
            bar = bar
                .child(Kbd::label("↑↓"))
                .child(theme::caption(muted, "选择").text_size(px(10.5)))
                .child(Kbd::label("↵"))
                .child(theme::caption(muted, "添加或查看").text_size(px(10.5)));
        }
        bar.child(div().flex_1())
            .child(
                Button::new("search-close")
                    .ghost()
                    .xsmall()
                    .compact()
                    .accessibility_label("关闭")
                    .on_click(move |_, window, cx| {
                        crate::window_shell::close_later_and_refocus(window, app.clone(), cx);
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(Kbd::label("Esc"))
                            .child(theme::caption(muted, "关闭").text_size(px(10.5))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().window_radius)
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(self.results(cx))
    }
}

/// Places a transient panel beside the floating window, clamped to its display.
pub(crate) fn adjacent_bounds(
    main: Bounds<Pixels>,
    window_size: Size<Pixels>,
    displays: &[Bounds<Pixels>],
) -> Bounds<Pixels> {
    let gap = 12.0;
    let margin = 12.0;
    let width = f32::from(window_size.width);
    let height = f32::from(window_size.height);
    let center_x = f32::from(main.origin.x) + f32::from(main.size.width) * 0.5;
    let center_y = f32::from(main.origin.y) + f32::from(main.size.height) * 0.5;
    let display = displays
        .iter()
        .find(|display| {
            center_x >= f32::from(display.origin.x)
                && center_x <= f32::from(display.origin.x + display.size.width)
                && center_y >= f32::from(display.origin.y)
                && center_y <= f32::from(display.origin.y + display.size.height)
        })
        .or_else(|| displays.first());
    let Some(display) = display else {
        return Bounds::new(
            point(px(f32::from(main.origin.x) - width - gap), main.origin.y),
            window_size,
        );
    };
    let min_x = f32::from(display.origin.x) + margin;
    let max_x = f32::from(display.origin.x + display.size.width) - width - margin;
    let left = f32::from(main.origin.x) - width - gap;
    let right = f32::from(main.origin.x + main.size.width) + gap;
    let proposed_x = if left >= min_x {
        left
    } else if right <= max_x {
        right
    } else {
        f32::from(main.origin.x)
    };
    let min_y = f32::from(display.origin.y) + margin;
    let max_y = f32::from(display.origin.y + display.size.height) - height - margin;
    Bounds::new(
        point(
            px(proposed_x.clamp(min_x, max_x.max(min_x))),
            px(f32::from(main.origin.y).clamp(min_y, max_y.max(min_y))),
        ),
        window_size,
    )
}

/// Opens the palette, or brings it forward when it is already open.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    if let Some(handle) = app.read(cx).search_window()
        && handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
    {
        return;
    }
    let state = app.read(cx);
    let desired = crate::window_shell::fit_panel_size(state, size(px(WIDTH), px(HEIGHT)), cx);
    let bounds = crate::window_shell::beside_main(state, desired, cx);
    let options =
        crate::window_shell::panel_options("盘伴 添加自选", bounds, state.settings.always_on_top);
    crate::window_shell::open_panel(
        app,
        panban_state::PanelKind::Search,
        options,
        cx,
        SearchWindow::new,
    );
}

#[cfg(test)]
mod tests {
    use super::{HEIGHT, WIDTH, adjacent_bounds};
    use crate::metrics::MainLayout;
    use gpui_kit::{Bounds, point, px, size};

    fn display() -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)))
    }

    fn main_at(x: f32, y: f32) -> Bounds<gpui_kit::Pixels> {
        let layout = MainLayout::COMPACT;
        Bounds::new(
            point(px(x), px(y)),
            size(px(layout.width), px(layout.window_height() as f32)),
        )
    }

    #[test]
    fn a_right_hand_main_window_opens_the_palette_on_its_left() {
        let bounds = adjacent_bounds(
            main_at(1742.0, 58.0),
            size(px(WIDTH), px(HEIGHT)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.x), 1410.0);
        assert_eq!(f32::from(bounds.origin.y), 58.0);
    }

    #[test]
    fn a_left_hand_main_window_opens_the_palette_on_its_right() {
        let bounds = adjacent_bounds(
            main_at(28.0, 58.0),
            size(px(WIDTH), px(HEIGHT)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.x), 190.0);
    }

    #[test]
    fn the_palette_stays_inside_the_visible_display() {
        let bounds = adjacent_bounds(
            main_at(1742.0, 1000.0),
            size(px(WIDTH), px(HEIGHT)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.y), 1080.0 - 12.0 - HEIGHT);
        assert!(f32::from(bounds.origin.x) >= 12.0);
        assert!(f32::from(bounds.origin.x + bounds.size.width) <= 1908.0);
    }
}
