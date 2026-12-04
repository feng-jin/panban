//! The footer strip: refresh state, last update time and the session.

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::FeedStatus;

use super::MainWindow;
use crate::metrics::MainLayout;
use crate::theme;

impl MainWindow {
    pub(super) fn footer(&self, layout: MainLayout, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let status = app.feed_status();
        let count = app.watchlist.len();
        let style = app.settings.display_style;
        let color = match status {
            // A green "live" line is the one colour that would still be on
            // screen all day; the quieter styles keep it neutral and leave
            // colour for the states that actually need attention.
            FeedStatus::Live => {
                if style == panban_state::DisplayStyle::Standard {
                    theme::SUCCESS
                } else {
                    theme::TEXT_MUTED
                }
            }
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
}
