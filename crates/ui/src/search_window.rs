//! The add-a-stock palette.
//!
//! GPUI Kit owns the query field and fixed-height virtualized results.
//! PanBanApp owns the remote search and the watchlist; rows add the
//! stock-specific presentation and the open-detail / add-remove actions.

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
use tracing::{error, info};

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 300.0;
const ROW_HEIGHT: f32 = 44.0;

#[derive(Clone, PartialEq, Eq)]
struct SearchModel {
    query: String,
    hits: Vec<SearchHit>,
    loading: bool,
    error: Option<String>,
    watchlist: Vec<Symbol>,
}

impl SearchModel {
    fn new(app: &PanBanApp) -> Self {
        Self {
            query: app.search.query.clone(),
            hits: app.search.hits.clone(),
            loading: app.search.loading,
            error: app.search.error.clone(),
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
    _deactivate: Subscription,
}

impl SearchWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Some(native) = crate::window_shell::adopt(window, "search") {
            let handle = window.window_handle();
            app.update(cx, |app, _| app.attach_search_window(native, handle));
        }
        let search_id = window.window_handle().window_id();
        let query = cx.new(|cx| InputState::new(window, cx));
        query.update(cx, |input, cx| {
            input.set_placeholder("代码、名称或拼音", window, cx)
        });
        let model = SearchModel::new(app.read(cx));
        let input_loading = model.loading;
        let scroll = UniformListScrollHandle::new();
        let observe = cx.observe(&app, |this, app, cx| {
            let model = SearchModel::new(app.read(cx));
            if this.model != model {
                let reset_results =
                    this.model.query != model.query || this.model.hits != model.hits;
                if reset_results {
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

        let app_for_close = app.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            app_for_close.update(cx, |app, _| app.clear_search_window(search_id));
            true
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
                key_app.update(cx, |app, _| app.clear_search_window(search_id));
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
                    let _ = search_view.update(cx, |this, cx| {
                        Self::confirm(&this.app, this.selected, window, cx)
                    });
                    cx.stop_propagation();
                }
                _ => {}
            }
        });
        let deactivate_app = app.clone();
        let deactivate = cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                return;
            }
            let is_current = deactivate_app
                .read(cx)
                .search_window()
                .is_some_and(|handle| handle.window_id() == search_id);
            if is_current {
                deactivate_app.update(cx, |app, _| app.clear_search_window(search_id));
                crate::window_shell::close_later(window, cx);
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
            _deactivate: deactivate,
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

    fn confirm(app: &Entity<PanBanApp>, index: usize, window: &mut Window, cx: &mut App) {
        let open_existing = app.update(cx, |app, cx| app.confirm_search_hit(index, cx));
        if open_existing {
            crate::detail_window::show(app.clone(), cx);
            app.update(cx, |app, _| {
                app.clear_search_window(window.window_handle().window_id())
            });
            crate::window_shell::close_later(window, cx);
        }
    }

    fn item(
        view: &Entity<Self>,
        app: &Entity<PanBanApp>,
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
        let open_app = app.clone();
        let open_symbol = hit.symbol.clone();
        let toggle_app = app.clone();
        let toggle_hit = hit.clone();
        let confirm_app = app.clone();
        let hover_view = view.clone();

        div()
            .id(SharedString::from(format!("search-row-{identity}")))
            .role(Role::ListBoxOption)
            .aria_label(hit.name.clone())
            .aria_selected(selected)
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .py_1p5()
            .rounded(palette.radius)
            .flex()
            .items_center()
            .gap_2p5()
            .cursor_default()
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
                Self::confirm(&confirm_app, index, window, cx);
            })
            .child(
                div()
                    .id(SharedString::from(format!("search-open-{identity}")))
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        open_app.update(cx, |app, cx| app.open_detail(open_symbol.clone(), cx));
                        crate::detail_window::show(open_app.clone(), cx);
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                theme::text(name.clone())
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(theme::caption(palette.muted, subtitle.clone()).text_xs()),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("search-toggle-{identity}")))
                    .ghost()
                    .xsmall()
                    .compact()
                    .size(px(22.0))
                    .icon(if added {
                        IconName::Minus
                    } else {
                        IconName::Plus
                    })
                    .text_color(if added { palette.muted } else { palette.accent })
                    // No tooltip: the Kit draws one as a popup window,
                    // and dismissing it while the palette closes aborts
                    // AppKit. The accessible name states the action.
                    .accessibility_label(if added {
                        "移除自选"
                    } else {
                        "添加自选"
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        toggle_app.update(cx, |app, cx| {
                            if added {
                                app.remove_symbol(&toggle_hit.symbol, cx);
                            } else {
                                app.add_symbol(&toggle_hit, cx);
                            }
                        });
                    }),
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
                None if query.trim().is_empty() => {
                    Some("输入代码、名称或拼音，回车添加".to_string())
                }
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
        let list_app = self.app.clone();
        container
            .child(
                uniform_list("search-result-list", items.len(), move |range, _, cx| {
                    range
                        .map(|index| {
                            let (hit, added) = items[index].clone();
                            Self::item(
                                &view,
                                &list_app,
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
                .p_1()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
    }

    fn header(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.clone();
        div()
            .h(px(crate::window_shell::HEADER_HEIGHT))
            .pl_4()
            .pr_2p5()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("search-titlebar")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(
                        theme::text("添加自选")
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                theme::close_button("search-close").on_click(move |_, window, cx| {
                    app.update(cx, |app, _| {
                        app.clear_search_window(window.window_handle().window_id())
                    });
                    crate::window_shell::close_later_and_refocus(window, app.clone(), cx);
                }),
            )
    }

    fn footer(&self, cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_5()
            .py_2p5()
            .text_xs()
            .text_color(muted)
            .child(Kbd::label("↑↓"))
            .child(theme::caption(muted, "选择").text_xs())
            .child(Kbd::label("Enter"))
            .child(theme::caption(muted, "添加/查看").text_xs())
            .child(Kbd::label("Esc"))
            .child(theme::caption(muted, "关闭").text_xs())
    }
}

impl Render for SearchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.input_loading != self.model.loading {
            self.input_loading = self.model.loading;
            let loading = self.input_loading;
            self.query
                .update(cx, |input, cx| input.set_loading(loading, window, cx));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(self.header(cx))
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Input::new(&self.query)
                            .small()
                            .aria_label("代码、名称或拼音")
                            .appearance(false)
                            .p_0()
                            .prefix(
                                Icon::new(IconName::Search).text_color(cx.theme().muted_foreground),
                            ),
                    ),
            )
            .child(self.results(cx))
            .child(self.footer(cx))
            .with_animation(
                "search-panel-enter",
                Animation::new(crate::window_shell::PANEL_ENTER).with_easing(ease_out_quint()),
                |panel, delta| panel.opacity(delta),
            )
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
    if let Some(handle) = app.read(cx).search_window() {
        if handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
        {
            return;
        }
        app.update(cx, |app, _| app.release_closed_window(handle.window_id()));
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let main_bounds = app.read(cx).stored_main_window.map(|window| {
        Bounds::new(
            point(px(window.x as f32), px(window.y as f32)),
            size(px(window.width as f32), px(window.height as f32)),
        )
    });
    let displays: Vec<Bounds<Pixels>> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let bounds = main_bounds
        .filter(|_| !displays.is_empty())
        .map(|main| adjacent_bounds(main, window_size, &displays))
        .unwrap_or_else(|| Bounds::centered(None, window_size, cx));
    info!("opening the search window");
    let floating = app.read(cx).settings.always_on_top;
    let options = crate::window_shell::panel_options("盘伴 添加自选", bounds, floating);

    cx.activate(true);
    let app_for_window = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SearchWindow::new(app_for_window, window, cx))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _view)) => {
            let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
        }
        Err(error) => error!(%error, "failed to open the search window"),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::adjacent_bounds;
    use gpui_kit::{Bounds, point, px, size};

    fn display() -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)))
    }

    fn main_at(x: f32, y: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(150.0), px(98.0)))
    }

    #[test]
    fn a_right_hand_main_window_opens_the_palette_on_its_left() {
        let bounds = adjacent_bounds(
            main_at(1742.0, 58.0),
            size(px(320.0), px(360.0)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.x), 1410.0);
        assert_eq!(f32::from(bounds.origin.y), 58.0);
    }

    #[test]
    fn a_left_hand_main_window_opens_the_palette_on_its_right() {
        let bounds = adjacent_bounds(
            main_at(28.0, 58.0),
            size(px(320.0), px(360.0)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.x), 190.0);
    }

    #[test]
    fn the_palette_stays_inside_the_visible_display() {
        let bounds = adjacent_bounds(
            main_at(1742.0, 1000.0),
            size(px(320.0), px(360.0)),
            &[display()],
        );
        assert_eq!(f32::from(bounds.origin.y), 708.0);
        assert!(f32::from(bounds.origin.x) >= 12.0);
        assert!(f32::from(bounds.origin.x + bounds.size.width) <= 1908.0);
    }
}
