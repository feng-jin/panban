//! Row primitives shared by the watchlist, the drag preview and search results.
//!
//! The three surfaces show the same two blocks — a name over its code/board and
//! a price over its change — with different type sizes. Keeping the blocks here
//! means a tweak to one shows up in all of them instead of drifting.

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::Direction;

use crate::metrics::MainLayout;
use crate::theme;

/// Type sizes and micro-spacing for one row rendering.
#[derive(Clone, Copy)]
pub struct RowText {
    pub name: f32,
    pub secondary: f32,
    pub board: f32,
    pub name_weight: FontWeight,
    pub gap: f32,
    pub inner_gap: f32,
}

impl RowText {
    /// The floating watchlist's rows.
    pub fn from_layout(layout: &MainLayout) -> Self {
        Self {
            name: layout.list_font,
            secondary: layout.secondary_font,
            board: layout.board_font,
            name_weight: FontWeight::MEDIUM,
            gap: theme::space::XXS,
            inner_gap: theme::space::XS,
        }
    }

    /// The card that follows the cursor while a row is dragged.
    pub fn preview(font: f32) -> Self {
        let secondary = (font * 0.73).clamp(7.5, 11.0);
        Self {
            name: font,
            secondary,
            board: secondary,
            name_weight: FontWeight::NORMAL,
            gap: 1.0,
            inner_gap: theme::space::XS,
        }
    }

    /// Search results: tighter than the watchlist, no price column.
    pub fn search(layout: &MainLayout) -> Self {
        Self {
            name: layout.list_font,
            secondary: layout.secondary_font,
            board: layout.board_font,
            name_weight: FontWeight::NORMAL,
            gap: 0.0,
            inner_gap: (layout.row_pad * 0.5).max(3.0),
        }
    }
}

/// Name above code + board.
pub fn identity(
    name: impl Into<SharedString>,
    code: impl Into<SharedString>,
    board: Option<impl Into<SharedString>>,
    text: RowText,
) -> Div {
    let name: SharedString = name.into();
    let code: SharedString = code.into();
    let board: Option<SharedString> = board.map(Into::into);
    let mut meta = div()
        .flex()
        .items_center()
        .gap(px(text.inner_gap))
        .child(theme::mono(code, text.secondary, theme::TEXT_FAINT));
    if let Some(board) = board {
        meta = meta.child(
            div()
                .text_size(px(text.board))
                .text_color(rgba(theme::TEXT_FAINT))
                .child(board),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(text.gap))
        .child(
            theme::text(text.name)
                .font_weight(text.name_weight)
                .child(name),
        )
        .child(meta)
}

/// Price above change, right aligned.
pub fn values(
    price: impl Into<SharedString>,
    change: impl Into<SharedString>,
    direction: Direction,
    style: panban_state::DisplayStyle,
    text: RowText,
) -> Div {
    let price: SharedString = price.into();
    let change: SharedString = change.into();
    let color = theme::change_color(style, direction);
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(text.gap))
        .child(theme::mono(
            price,
            text.name,
            theme::price_color(style, direction),
        ))
        .child(theme::mono(change, text.secondary, color))
}
