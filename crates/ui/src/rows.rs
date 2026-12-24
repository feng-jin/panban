//! One quote, shared between the watchlist and its drag preview.
use crate::metrics::{
    MainLayout, QUOTE_CHANGE, QUOTE_COLUMN, QUOTE_GAP, QUOTE_META, QUOTE_NAME, QUOTE_PRICE,
};
use crate::theme;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;
use panban_state::DisplayStyle;

#[derive(Clone)]
pub(crate) struct QuoteRow {
    pub name: String,
    pub price: String,
    pub change: String,
    pub direction: Direction,
    pub delayed: bool,
}

impl QuoteRow {
    pub fn render(&self, code: &str, layout: MainLayout, style: DisplayStyle, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let (price, change) = if self.delayed {
            (muted, cx.theme().warning_foreground)
        } else {
            (
                theme::price_color(cx, style, self.direction),
                theme::change_color(cx, style, self.direction),
            )
        };
        let name = div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(
                theme::text(self.name.clone())
                    .text_size(px(QUOTE_NAME))
                    .line_height(px(14.))
                    .truncate(),
            )
            .when(layout.compact, |col| {
                col.child(
                    theme::digits(code.to_owned(), muted)
                        .text_size(px(QUOTE_META))
                        .line_height(px(13.)),
                )
            });
        let price = theme::digits(self.price.clone(), price)
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(QUOTE_PRICE))
            .line_height(px(14.));
        let change = theme::digits(self.change.clone(), change)
            .text_size(px(QUOTE_CHANGE))
            .line_height(px(13.));
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(QUOTE_GAP))
            .child(name)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .when(layout.compact, |values| {
                        values.flex_col().items_end().gap(px(1.))
                    })
                    .when(!layout.compact, |values| {
                        values.items_center().gap(px(QUOTE_GAP))
                    })
                    // Reserve a stable column so a new digit cannot move the
                    // name's truncation point as the quote crosses a threshold.
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .when(!layout.compact, |col| col.min_w(px(QUOTE_COLUMN)))
                            .child(price),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .when(!layout.compact, |c| c.w(px(QUOTE_COLUMN)))
                            .child(change),
                    ),
            )
    }
}
