//! The floating window's drag strip, feed status and transient undo action.

use super::MainWindow;
use crate::metrics::{MainLayout, QUOTE_META};
use crate::theme;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::FeedStatus;
use panban_state::PanBanApp;

fn drag_area(id: &'static str, locked: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .when(!locked, |this| {
            this.window_control_area(WindowControlArea::Drag)
        })
        .on_mouse_down(MouseButton::Left, move |_, window, _| {
            if !locked {
                window.start_window_move();
            }
        })
}

fn status_label(app: &PanBanApp) -> Option<(String, bool)> {
    if app.watchlist_error.is_some() {
        return Some(("自选操作失败".into(), true));
    }
    if app.window_error.is_some() {
        return Some(("窗口异常".into(), true));
    }
    if app.storage_error.is_some() {
        return Some(("设置只读".into(), true));
    }
    if app.settings.passthrough {
        return Some(("穿透".into(), false));
    }
    // A failed connection with an empty watchlist still needs the status
    // button: otherwise the only clue is a generic "retry" label and the
    // recorded daemon startup error is unreachable from the main window.
    if app.watchlist.is_empty() && app.connection_error().is_none() {
        return None;
    }
    let status = app.feed_status();
    let delayed = app.delayed_count();
    let (label, warning) = match status {
        FeedStatus::Offline => ("已断开".to_owned(), true),
        _ if app.source_error.is_some() => ("行情异常".to_owned(), true),
        _ if delayed > 0 => (format!("{delayed} 只未更新"), true),
        _ if app.quotes().is_empty() => ("连接中…".to_owned(), false),
        FeedStatus::Closed => (app.session_label().to_owned(), false),
        FeedStatus::Live if app.is_mock() => return Some(("模拟".into(), false)),
        FeedStatus::Live => return None,
        _ => (status.label().to_owned(), true),
    };
    if app.is_mock() && !warning {
        Some((format!("模拟 · {label}"), false))
    } else {
        Some((label, warning))
    }
}

impl MainWindow {
    pub(super) fn drag_strip(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.app.read(cx);
        let locked = state.settings.locked;
        let muted = cx.theme().muted_foreground;
        let mut bar = div()
            .id("main-strip")
            .h(px(layout.strip))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(layout.strip_pad))
            .child(
                drag_area("titlebar-drag", locked)
                    .w(px(19.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        theme::caption(muted, if locked { "·" } else { "⋮⋮" }).text_size(px(11.)),
                    ),
            );
        if state.watchlist_error.is_none()
            && let Some(label) = state.undo_label()
        {
            bar = bar
                .child(
                    div().flex_1().min_w(px(0.)).overflow_hidden().child(
                        theme::caption(
                            muted,
                            if layout.compact {
                                "已移除".to_owned()
                            } else {
                                label
                            },
                        )
                        .text_size(px(QUOTE_META))
                        .truncate(),
                    ),
                )
                .child(
                    Button::new("main-undo")
                        .ghost()
                        .xsmall()
                        .compact()
                        .mr_1()
                        .label("撤销")
                        .text_size(px(10.))
                        .text_color(cx.theme().primary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |app, cx| app.undo_remove(cx));
                        })),
                );
        } else if let Some((label, warning)) = status_label(state) {
            bar = bar.child(
                Button::new("main-status")
                    .ghost()
                    .xsmall()
                    .compact()
                    .label(label.clone())
                    .text_size(px(QUOTE_META))
                    .text_color(if warning {
                        cx.theme().warning_foreground
                    } else {
                        muted
                    })
                    .accessibility_label(format!("查看状态 {label}"))
                    .on_click(cx.listener(|this, _, _, cx| show_status(this.app.clone(), cx))),
            );
        }
        bar.child(
            drag_area("titlebar-drag-spacer", locked)
                .flex_1()
                .min_w(px(0.)),
        )
        .when(!state.settings.passthrough, |bar| {
            bar.child(
                Button::new("main-settings")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Settings2)
                    .size(px(20.))
                    .text_color(muted)
                    .accessibility_label("设置")
                    .on_click(cx.listener(|this, _, _, cx| {
                        crate::settings_window::show(this.app.clone(), cx);
                    })),
            )
        })
        .when(
            !state.watchlist.is_empty() && !state.settings.passthrough,
            |bar| {
                bar.child(
                    Button::new("main-add")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Plus)
                        .size(px(20.))
                        .text_color(muted)
                        .accessibility_label("添加自选")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |app, cx| app.open_search(cx))
                        })),
                )
            },
        )
    }
}

struct StatusPanel {
    app: Entity<PanBanApp>,
    _observe: Subscription,
    _keys: Subscription,
}

const STATUS_WIDTH: f32 = 240.;
const STATUS_LINE: f32 = 16.;

fn status_warning(app: &PanBanApp) -> Option<String> {
    if let Some(error) = app
        .watchlist_error
        .as_deref()
        .or(app.window_error.as_deref())
        .or(app.storage_error.as_deref())
        .or_else(|| app.connection_error())
        .or(app.source_error.as_deref())
    {
        return Some(error.to_owned());
    }
    let names: Vec<_> = app
        .watchlist
        .items()
        .iter()
        .filter(|item| app.quote_warning(&item.symbol).is_some())
        .map(|item| item.name.as_str())
        .collect();
    if names.is_empty() {
        return None;
    }
    let reason = match app.feed_status() {
        FeedStatus::Closed | FeedStatus::Live => "本轮未更新",
        status => status.label(),
    };
    Some(format!("{} · {reason}，保留最近报价", names.join("、")))
}

// Size once when opening. A change to the feed must not move a retry button
// under the pointer, so later or unusually long errors scroll within the panel.
fn status_height(message: Option<&str>, cx: &App) -> f32 {
    let Some(message) = message else { return 108. };
    let mut wrapper = cx
        .text_system()
        .line_wrapper(font(cx.theme().font_family.clone()), px(11.));
    let lines: usize = message
        .lines()
        .take(6)
        .map(|line| {
            1 + wrapper
                .wrap_line(
                    &[LineFragment::text(line)],
                    px(STATUS_WIDTH - 34.),
                    IndentAdjustment::NoIndent,
                )
                .take(5)
                .count()
        })
        .sum();
    114. + lines.clamp(1, 6) as f32 * STATUS_LINE
}

fn show_status(app: Entity<PanBanApp>, cx: &mut App) {
    let state = app.read(cx);
    let height = status_height(status_warning(state).as_deref(), cx);
    let bounds = crate::window_shell::beside_main(state, size(px(STATUS_WIDTH), px(height)), cx);
    let options =
        crate::window_shell::panel_options("盘伴 状态", bounds, state.settings.always_on_top);
    crate::window_shell::open_panel(
        app,
        panban_state::PanelKind::Status,
        options,
        cx,
        |app, window, cx| {
            let handle = window.window_handle();
            let close = app.clone();
            let keys = cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle() == handle
                    && (event.keystroke.key == "escape"
                        || (event.keystroke.key == "w" && event.keystroke.modifiers.secondary(cx)))
                {
                    crate::window_shell::close_later_and_refocus(window, close.clone(), cx);
                    cx.stop_propagation();
                }
            });
            let observe = cx.observe(&app, |_, _, cx| cx.notify());
            StatusPanel {
                app,
                _observe: observe,
                _keys: keys,
            }
        },
    );
}

impl Render for StatusPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let source = if app.is_mock() {
            "模拟行情"
        } else {
            app.data_source().label()
        };
        let status = match app.feed_status() {
            FeedStatus::Closed => app.session_label(),
            status => status.label(),
        };
        let summary = format!("{source} · {status}");
        let muted = cx.theme().muted_foreground;
        let warning = status_warning(app);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(15.))
            .py(px(12.))
            .rounded(cx.theme().window_radius)
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        theme::text(summary)
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(theme::close_button("close-status").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.app.update(cx, |app, cx| {
                                app.dismiss_window_error(cx);
                                app.dismiss_watchlist_error(cx);
                            });
                            crate::window_shell::close_later_and_refocus(
                                window,
                                this.app.clone(),
                                cx,
                            );
                        },
                    ))),
            )
            .child(
                div()
                    .id("status-text")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(20.))
                            .child(theme::caption(muted, "最近获取").text_size(px(11.)))
                            .child(
                                theme::digits(app.last_update_label().to_owned(), muted)
                                    .text_size(px(11.)),
                            ),
                    )
                    .when_some(warning, |this, message| {
                        this.child(
                            div().pt(px(6.)).child(
                                theme::caption(cx.theme().warning_foreground, message)
                                    .text_size(px(11.))
                                    .line_height(px(STATUS_LINE)),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("feed-settings")
                            .ghost()
                            .small()
                            .label("行情设置")
                            .text_color(cx.theme().primary)
                            .text_size(px(11.))
                            .compact()
                            .on_click(cx.listener(|this, _, _, cx| {
                                crate::settings_window::show_feed(this.app.clone(), cx)
                            })),
                    )
                    .child(
                        Button::new("main-retry")
                            .small()
                            .label("重新获取")
                            .text_size(px(11.))
                            .compact()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.update(cx, |app, cx| app.retry_quotes(cx))
                            })),
                    ),
            )
    }
}
