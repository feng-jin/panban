//! The floating window's drag strip, feed status and transient undo action.

use super::MainWindow;
use crate::metrics::MainLayout;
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

fn status_label(app: &PanBanApp, expanded: bool) -> Option<(String, bool)> {
    if app.watchlist.is_empty() {
        return None;
    }
    let status = app.feed_status();
    let mut warning = false;
    let label = if app.quotes.is_empty() {
        if app.source_error.is_some() {
            warning = true;
            "连接异常".to_string()
        } else {
            "连接中…".to_string()
        }
    } else {
        match status {
            FeedStatus::Live if expanded => "行情正常".to_string(),
            FeedStatus::Live => {
                if app.is_mock() {
                    "模拟".to_string()
                } else {
                    return None;
                }
            }
            FeedStatus::Closed => app.session.label().to_string(),
            FeedStatus::Delayed | FeedStatus::Stale | FeedStatus::Offline => {
                warning = true;
                status.label().to_string()
            }
        }
    };
    if app.is_mock() && label != "模拟" {
        Some((format!("模拟 · {label}"), warning))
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
        let locked = self.app.read(cx).settings.locked;
        let status = status_label(self.app.read(cx), self.status_expanded);
        let control = (layout.strip - 2.0).max(20.0);
        let app = self.app.clone();

        let mut handle = drag_area("titlebar-drag", locked);
        handle = handle
            .w(px(control))
            .flex()
            .items_center()
            .justify_center()
            .child(
                theme::caption(cx.theme().muted_foreground, "⋮⋮")
                    .text_size(rems(layout.secondary_rem)),
            );
        let mut spacer = drag_area("titlebar-drag-spacer", locked);
        spacer = spacer.flex_1().min_w(px(0.0));

        div()
            .id("main-strip")
            .h(px(layout.strip))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(layout.strip_pad))
            .child(handle)
            .when_some(status, |this, (label, warning)| {
                this.child(
                    Button::new("main-status")
                        .ghost()
                        .xsmall()
                        .compact()
                        .label(label.clone())
                        .text_size(rems(layout.badge_rem))
                        .text_color(if warning {
                            cx.theme().warning_foreground
                        } else {
                            cx.theme().muted_foreground
                        })
                        .accessibility_label(format!("行情状态：{label}"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status_expanded = !this.status_expanded;
                            cx.notify();
                        })),
                )
            })
            .child(spacer)
            .child(
                Button::new("main-add")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Plus)
                    .size(px(control))
                    .accessibility_label("添加自选")
                    .on_click(move |_, _, cx| {
                        app.update(cx, |app, cx| app.open_search(cx));
                    }),
            )
    }

    pub(super) fn status_detail(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.status_expanded || self.app.read(cx).watchlist.is_empty() {
            return None;
        }
        let app = self.app.read(cx);
        let summary = format!(
            "{} · 最近更新 {}",
            app.data_source.label(),
            app.last_update_label
        );
        let retry_app = self.app.clone();
        let settings_app = self.app.clone();
        Some(
            div()
                .id("main-status-detail")
                .mx(px((layout.body_side * 0.67).max(2.0)))
                .p(px(layout.body_side + 2.0))
                .rounded(px(layout.row_radius + 1.0))
                .bg(cx.theme().muted)
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    theme::caption(cx.theme().muted_foreground, summary)
                        .text_size(rems(layout.badge_rem))
                        .truncate(),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("main-retry")
                                .ghost()
                                .xsmall()
                                .compact()
                                .label("重试")
                                .on_click(move |_, _, cx| {
                                    retry_app.update(cx, |app, cx| app.retry_quotes(cx));
                                }),
                        )
                        .child(
                            Button::new("main-feed-settings")
                                .ghost()
                                .xsmall()
                                .compact()
                                .label("行情设置")
                                .on_click(move |_, _, cx| {
                                    crate::settings_window::show_advanced(settings_app.clone(), cx)
                                }),
                        ),
                ),
        )
    }

    pub(super) fn undo_banner(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let label = self.app.read(cx).undo_label()?;
        let app = self.app.clone();
        Some(
            div()
                .id("main-undo")
                .mx(px((layout.body_side * 0.67).max(2.0)))
                .px(px(layout.body_side + 2.0))
                .py(px(2.0))
                .rounded(px(layout.row_radius + 1.0))
                .bg(cx.theme().muted)
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div().flex_1().min_w(px(0.0)).child(
                        theme::caption(cx.theme().muted_foreground, label)
                            .text_size(rems(layout.badge_rem))
                            .truncate(),
                    ),
                )
                .child(
                    Button::new("main-undo-action")
                        .ghost()
                        .xsmall()
                        .compact()
                        .label("撤销")
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| app.undo_remove(cx));
                        }),
                ),
        )
    }

    /// The failure of the last watchlist write, shown in the floating window
    /// itself so it cannot hide behind a closed search palette.
    ///
    /// The default compact window is only about 150pt wide and 100pt tall. A
    /// long provider or daemon message must not take the list away, so it is
    /// clamped to two lines; the close button, the next write, or a successful
    /// write clears it.
    pub(super) fn watchlist_error_banner(
        &self,
        layout: MainLayout,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let message = self.app.read(cx).watchlist_error.clone()?;
        Some(
            div()
                .id("main-watchlist-error")
                .role(Role::Alert)
                .mx(px((layout.body_side * 0.67).max(2.0)))
                .px(px(layout.body_side + 2.0))
                .py(px(2.0))
                .rounded(px(layout.row_radius + 1.0))
                .bg(cx.theme().warning)
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div().flex_1().min_w(px(0.0)).overflow_hidden().child(
                        theme::caption(cx.theme().warning_foreground, message)
                            .text_size(rems(layout.badge_rem))
                            .line_clamp(2),
                    ),
                )
                .child(
                    theme::close_button("main-watchlist-error-close")
                        .accessibility_label("关闭自选操作错误")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app
                                .update(cx, |app, cx| app.dismiss_watchlist_error(cx));
                        })),
                ),
        )
    }
}
