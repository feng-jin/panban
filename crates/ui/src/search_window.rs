//! The add-a-stock palette.
//!
//! GPUI Kit owns the query field and fixed-height virtualized results.
//! PanBanApp owns the remote search and the watchlist; rows add the
//! stock-specific presentation. Clicking anywhere or pressing Enter confirms the same action.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyHeader, EmptyTitle};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::SearchHit;
use panban_state::PanBanApp;
use panban_watchlist::{Board, Symbol};

use crate::theme;

const WIDTH: f32 = 320.0;
const HEADER_HEIGHT: f32 = 42.;
const ROW_HEIGHT: f32 = 38.;
const FOOTER_HEIGHT: f32 = 30.;
const RESULTS_PADDING: f32 = 4.;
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

#[derive(Clone, Copy)]
struct RowPalette {
    accent: Hsla,
    selection: Hsla,
    hover: Hsla,
    muted: Hsla,
    radius: Pixels,
}

pub struct SearchWindow {
    app: Entity<PanBanApp>,
    query: Entity<InputState>,
    model: SearchModel,
    selected: usize,
    scroll: UniformListScrollHandle,
    input_loading: bool,
    _observe: Subscription,
    _query: Subscription,
    _keys: Subscription,
    added: Option<Symbol>,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_id = window.window_handle().window_id();
        let query = cx.new(|cx| InputState::new(window, cx));
        query.update(cx, |input, cx| {
            input.set_placeholder("代码、名称或拼音", window, cx)
        });
        let model = SearchModel::new(app.read(cx));
        let input_loading = model.loading;
        let scroll = UniformListScrollHandle::new();
        let observe = cx.observe_in(&app, window, |this, app, window, cx| {
            let model = SearchModel::new(app.read(cx));
            if this.input_loading != model.loading {
                this.input_loading = model.loading;
                this.query
                    .update(cx, |input, cx| input.set_loading(model.loading, window, cx));
            }
            if this.model != model {
                let reset_results =
                    this.model.query != model.query || this.model.hits != model.hits;
                if reset_results {
                    this.added = None;
                    this.selected = 0;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                this.model = model;
                cx.notify();
            }
        });
        let query_subscription =
            cx.subscribe_in(&query, window, |this, _, event: &InputEvent, _, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let query = this.query.read(cx).value().to_string();
                this.selected = 0;
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                this.app.update(cx, |app, cx| app.search(query, cx));
            });

        let focus = query.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let key_app = app.clone();
        let search_view = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != search_id {
                return;
            }
            let close_shortcut =
                event.keystroke.key == "w" && event.keystroke.modifiers.secondary(cx);
            if event.keystroke.key == "escape" || close_shortcut {
                crate::window_shell::close_later_and_refocus(window, key_app.clone(), cx);
                cx.stop_propagation();
                return;
            }
            if event.keystroke.modifiers.secondary(cx) {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" => {
                    let _ = search_view.update(cx, |this, cx| this.select_by(-1, cx));
                    cx.stop_propagation();
                }
                "down" => {
                    let _ = search_view.update(cx, |this, cx| this.select_by(1, cx));
                    cx.stop_propagation();
                }
                "enter" => {
                    let _ =
                        search_view.update(cx, |this, cx| this.confirm(this.selected, window, cx));
                    cx.stop_propagation();
                }
                _ => {}
            }
        });
        Self {
            app,
            query,
            model,
            selected: 0,
            scroll,
            input_loading,
            _observe: observe,
            _query: query_subscription,
            _keys: keys,
            added: None,
        }
    }

    fn select_by(&mut self, step: isize, cx: &mut Context<Self>) {
        let len = self.app.read(cx).search.hits.len();
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + step).rem_euclid(len as isize) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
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
            let focus = self.query.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            self.query
                .update(cx, |input, cx| input.select_all(window, cx));
            cx.notify();
        }
    }

    fn item(
        view: &Entity<Self>,
        hit: SearchHit,
        added: bool,
        selected: bool,
        index: usize,
        palette: RowPalette,
    ) -> Stateful<Div> {
        let identity = SharedString::from(format!("{}-{:?}", hit.symbol.code, hit.symbol.market));
        let name = hit.name.clone();
        let subtitle = format!(
            "{} · {}",
            hit.symbol.code,
            hit.board.map(Board::label).unwrap_or("A股")
        );
        let confirm_view = view.clone();
        let action = if added { "查看" } else { "添加" };
        let hover_view = view.clone();

        div()
            .id(SharedString::from(format!("search-row-{identity}")))
            .role(Role::ListBoxOption)
            .aria_label(format!("{action} {}", hit.name))
            .aria_selected(selected)
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(10.))
            .rounded(palette.radius)
            .flex()
            .items_center()
            .gap_2p5()
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                palette.selection
            } else {
                transparent_black()
            })
            .when(!selected, |this| {
                this.hover(move |style| style.bg(palette.hover))
            })
            .on_mouse_move(move |_, _, cx| {
                if hover_view.read(cx).selected != index {
                    let id = hover_view.entity_id();
                    hover_view.update(cx, |this, _| this.selected = index);
                    cx.notify(id);
                }
            })
            .on_click(move |_, window, cx| {
                confirm_view.update(cx, |this, cx| this.confirm(index, window, cx));
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .overflow_hidden()
                    .child(theme::text(name).text_size(px(12.)).truncate())
                    .child(
                        theme::digits(subtitle, palette.muted)
                            .text_size(px(10.5))
                            .flex_shrink_0(),
                    ),
            )
            .child(
                theme::caption(
                    if added { palette.muted } else { palette.accent },
                    if added { "✓ 查看" } else { "＋ 添加" },
                )
                .text_size(px(10.5)),
            )
    }

    fn results(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let app = self.app.read(cx);
        let query = app.search.query.clone();
        let loading = app.search.loading;
        let error = app.search.error.clone();
        let items = if error.is_some() {
            Vec::new()
        } else {
            app.search
                .hits
                .iter()
                .cloned()
                .map(|hit| {
                    let added = app.watchlist.contains(&hit.symbol);
                    (hit, added)
                })
                .collect::<Vec<_>>()
        };
        let palette = RowPalette {
            accent: cx.theme().primary,
            selection: cx.theme().accent,
            hover: cx.theme().muted,
            muted: cx.theme().muted_foreground,
            radius: cx.theme().radius,
        };
        let muted = palette.muted;
        let container = div()
            .id("search-results")
            .role(Role::ListBox)
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden();
        if items.is_empty() {
            let failed = error.is_some();
            let message = match error {
                Some(error) => Some(error),
                None if loading => Some("搜索中…".to_string()),
                None if query.trim().is_empty() => Some("试试输入「银行」或「600519」".to_string()),
                None => Some("没有找到匹配的股票".to_string()),
            };
            let mut empty = Empty::new().header(
                EmptyHeader::new().title(
                    EmptyTitle::new()
                        .text_sm()
                        .text_color(muted)
                        .when_some(message, |this, message| this.child(message)),
                ),
            );
            if failed {
                let retry_app = self.app.clone();
                empty = empty.child(
                    Button::new("search-retry")
                        .ghost()
                        .small()
                        .label("重试")
                        .on_click(move |_, _, cx| {
                            retry_app.update(cx, |app, cx| app.search(query.clone(), cx));
                        }),
                );
            }
            return container.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(empty),
            );
        }

        let view = cx.entity();
        container
            .child(
                uniform_list("search-result-list", items.len(), move |range, _, cx| {
                    range
                        .map(|index| {
                            let (hit, added) = items[index].clone();
                            Self::item(
                                &view,
                                hit,
                                added,
                                index == view.read(cx).selected,
                                index,
                                palette,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .size_full()
                .p(px(RESULTS_PADDING))
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
    }

    fn footer(&self, cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let state = self.app.read(cx);
        let message = if self.model.write_failed {
            Some((
                "自选操作失败，请在悬浮窗查看".to_owned(),
                cx.theme().warning_foreground,
            ))
        } else {
            self.added
                .as_ref()
                .and_then(|s| state.watchlist.get(s))
                .map(|item| (format!("已添加 {}", item.name), cx.theme().primary))
        };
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
            .child(Kbd::label("Esc"))
            .child(theme::caption(muted, "关闭").text_size(px(10.5)))
    }
}

impl Render for SearchWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(px(HEADER_HEIGHT))
                    .px(px(12.))
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            Input::new(&self.query)
                                .aria_label("代码、名称或拼音")
                                .appearance(false)
                                .text_size(px(13.))
                                .p_0()
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        ),
                    )
                    .child(theme::close_button("search-close").on_click(cx.listener(
                        |this, _, window, cx| {
                            crate::window_shell::close_later_and_refocus(
                                window,
                                this.app.clone(),
                                cx,
                            );
                        },
                    ))),
            )
            .child(self.results(cx))
            .child(self.footer(cx))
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
    let bounds = crate::window_shell::beside_main(state, size(px(WIDTH), px(HEIGHT)), cx);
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
        assert_eq!(f32::from(bounds.origin.y), 796.0);
        assert!(f32::from(bounds.origin.x) >= 12.0);
        assert!(f32::from(bounds.origin.x + bounds.size.width) <= 1908.0);
    }
}
