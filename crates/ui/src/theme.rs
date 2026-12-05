//! Design tokens for PanBan.
//!
//! One place decides colour, space and type so the floating window, the detail
//! window and the settings window stay visually consistent. The palette is a
//! dark glass surface: almost no borders, tight vertical rhythm, and the
//! A-share convention of red for up and green for down.
//!
//! Colours are `0xRRGGBBAA` because that is the format GPUI's `rgba()` takes.

use std::sync::OnceLock;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Colorize, IconName, Sizable as _, Theme, ThemeMode};
use gpui_kit::*;
use panban_core::Direction;
use panban_state::DisplayStyle;

/// Panel surface. Alpha is deliberate: the window itself is transparent so the
/// desktop shows through the glass.
pub const PANEL: u32 = 0x15171CF7;
/// Fully opaque variant for overlays that must hide the list behind them.
pub const PANEL_SOLID: u32 = 0x15171CFA;
/// Floating menus sit above the glass surface.
pub const MENU: u32 = 0x1E2129FA;
/// Amber wash for warnings (click-through, hotkey failure).
pub const WARN_TINT: u32 = 0xE8B15C1F;
pub const SURFACE: u32 = 0xFFFFFF0A;
pub const SURFACE_HOVER: u32 = 0xFFFFFF14;
pub const HAIRLINE: u32 = 0xFFFFFF14;
pub const TEXT: u32 = 0xEDEFF3FF;
pub const TEXT_MUTED: u32 = 0x8C93A0FF;
pub const TEXT_FAINT: u32 = 0x656C78FF;
pub const ACCENT: u32 = 0x6F87F5FF;
/// Accent at 18%: the background of a selected row, quiet enough to sit under
/// text and strong enough to differ from a plain hover.
pub const ACCENT_TINT: u32 = 0x6F87F52E;
/// A-share convention: rising is red.
pub const UP: u32 = 0xF0564AFF;
/// A-share convention: falling is green.
pub const DOWN: u32 = 0x30C27CFF;
pub const WARN: u32 = 0xE8B15CFF;
/// Chart grid and crosshair.
pub const GRID: u32 = 0xFFFFFF10;
pub const CROSSHAIR: u32 = 0xFFFFFF40;
/// Intraday average-price line.
pub const AVG_LINE: u32 = 0xE8C558FF;
/// Daily-K MA5, MA10, MA20 and MA60, matching the common desktop chart palette.
pub const MA_COLORS: [u32; 4] = [0x6E9EFFFF, AVG_LINE, 0xD685E8FF, 0x7DA95CFF];

pub const RADIUS_PANEL: f32 = 14.0;
pub const RADIUS_CONTROL: f32 = 8.0;

/// GPUI Kit picks the right monospace family per platform (Menlo on macOS,
/// Consolas on Windows). Cache it so the price columns do not hard-code Menlo
/// and silently fall back on Windows.
static MONO_FAMILY: OnceLock<SharedString> = OnceLock::new();

pub fn install(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(RADIUS_CONTROL);
        theme.radius_lg = px(RADIUS_PANEL);
        theme.font_size = px(13.0);

        let accent = Hsla::from(rgba(ACCENT));
        theme.colors.primary = accent;
        theme.colors.primary_hover = accent.lighten(0.06);
        theme.colors.primary_active = accent.darken(0.06);
        theme.colors.primary_foreground = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.button_primary = accent;
        theme.colors.button_primary_hover = accent.lighten(0.06);
        theme.colors.button_primary_active = accent.darken(0.06);
        theme.colors.button_primary_foreground = Hsla::from(rgba(0xFFFFFFFF));
        theme.colors.accent = Hsla::from(rgba(ACCENT_TINT));
        theme.colors.accent_foreground = Hsla::from(rgba(TEXT));
        theme.colors.background = Hsla::from(rgba(PANEL_SOLID));
        theme.colors.foreground = Hsla::from(rgba(TEXT));
        theme.colors.popover = Hsla::from(rgba(MENU));
        theme.colors.popover_foreground = Hsla::from(rgba(TEXT));
        theme.colors.muted = Hsla::from(rgba(SURFACE));
        theme.colors.muted_foreground = Hsla::from(rgba(TEXT_MUTED));
        theme.colors.secondary = Hsla::from(rgba(SURFACE));
        theme.colors.secondary_foreground = Hsla::from(rgba(TEXT));
        theme.colors.secondary_hover = Hsla::from(rgba(SURFACE_HOVER));
        theme.colors.border = Hsla::from(rgba(HAIRLINE));
        theme.colors.input = Hsla::from(rgba(HAIRLINE));
        theme.colors.danger = Hsla::from(rgba(UP));
        theme.colors.danger_foreground = Hsla::from(rgba(TEXT));
        theme.colors.chart_bullish = Hsla::from(rgba(UP));
        theme.colors.chart_bearish = Hsla::from(rgba(DOWN));
        theme.colors.chart_grid = Hsla::from(rgba(GRID));
        theme.colors.ring = accent;
        theme.colors.selection = accent.alpha(0.28);
    });
    let _ = MONO_FAMILY.set(Theme::global(cx).mono_font_family.clone());
}

/// The muted pair the discreet style uses: the same convention, drained of
/// saturation so the colour reads as a tint rather than a warning.
pub const UP_MUTED: u32 = 0xC9736BFF;
pub const DOWN_MUTED: u32 = 0x6FA98BFF;

/// Colour for a price change under the chosen style.
pub fn change_color(style: DisplayStyle, direction: Direction) -> u32 {
    match (style, direction) {
        (DisplayStyle::Standard, Direction::Up) => UP,
        (DisplayStyle::Standard, Direction::Down) => DOWN,
        (DisplayStyle::Discreet, Direction::Up) => UP_MUTED,
        (DisplayStyle::Discreet, Direction::Down) => DOWN_MUTED,
        // Minimal has no hue at all: the sign in the text says which way.
        (_, Direction::Flat) => TEXT_MUTED,
        (DisplayStyle::Minimal, _) => TEXT_MUTED,
    }
}

/// Colour for the price itself. Only the standard style colours it; the other
/// two keep the number neutral, which halves the coloured area on screen.
pub fn price_color(style: DisplayStyle, direction: Direction) -> u32 {
    match style {
        DisplayStyle::Standard => change_color(style, direction),
        _ => TEXT,
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would pull in gpui's own #[test] macro.
    use super::{DOWN, DOWN_MUTED, TEXT, TEXT_MUTED, UP, UP_MUTED, change_color, price_color};
    use panban_core::Direction;
    use panban_state::DisplayStyle;

    #[test]
    fn each_style_paints_the_same_move_differently() {
        // The standard style is the A-share convention at full strength.
        assert_eq!(change_color(DisplayStyle::Standard, Direction::Up), UP);
        assert_eq!(change_color(DisplayStyle::Standard, Direction::Down), DOWN);
        assert_eq!(price_color(DisplayStyle::Standard, Direction::Up), UP);

        // The discreet style keeps the hue and drops the shout, and the price
        // stops carrying a colour at all.
        assert_eq!(
            change_color(DisplayStyle::Discreet, Direction::Up),
            UP_MUTED
        );
        assert_eq!(
            change_color(DisplayStyle::Discreet, Direction::Down),
            DOWN_MUTED
        );
        assert_eq!(price_color(DisplayStyle::Discreet, Direction::Up), TEXT);

        // The minimal style has no hue: the sign is the only signal.
        assert_eq!(
            change_color(DisplayStyle::Minimal, Direction::Up),
            TEXT_MUTED
        );
        assert_eq!(
            change_color(DisplayStyle::Minimal, Direction::Down),
            TEXT_MUTED
        );
        assert_eq!(price_color(DisplayStyle::Minimal, Direction::Down), TEXT);
    }

    #[test]
    fn a_flat_move_never_borrows_a_direction_colour() {
        for style in DisplayStyle::ALL {
            assert_eq!(change_color(style, Direction::Flat), TEXT_MUTED);
        }
    }
}

/// Spacing rhythm. Four-point steps with a half step at the tight end; the
/// dense desktop surface needs 6/10 more often than a 8-only scale allows.
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const S: f32 = 6.0;
    pub const M: f32 = 8.0;
    pub const L: f32 = 10.0;
    pub const XL: f32 = 12.0;
    pub const XXL: f32 = 16.0;
    pub const XXXL: f32 = 20.0;
}

/// Type roles rather than raw sizes, so a window cannot invent a 9.25pt label.
pub mod type_size {
    pub const FAINT: f32 = 8.5;
    pub const CAPTION: f32 = 9.5;
    pub const SMALL: f32 = 10.5;
    pub const LABEL: f32 = 11.0;
    pub const BODY: f32 = 12.0;
    pub const TITLE: f32 = 13.0;
    pub const HEADER: f32 = 14.0;
    pub const HERO: f32 = 18.0;
}

/// Text in PanBan's primary tone.
pub fn text(size: f32) -> Div {
    div().text_size(px(size)).text_color(rgba(TEXT))
}

/// Secondary labels: captions, units, hints.
pub fn caption(size: f32) -> Div {
    div().text_size(px(size)).text_color(rgba(TEXT_MUTED))
}

/// Monospaced digits so prices line up between rows and do not jitter while
/// quotes refresh.
pub fn mono(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    let family = MONO_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| SharedString::from("monospace"));
    div()
        .font_family(family)
        .text_size(px(size))
        .text_color(rgba(color))
        .child(content.into())
}

/// A compact icon button for windows that draw their own close control.
pub fn close_button(id: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .icon(IconName::Close)
        .size(px(22.0))
        .tooltip("关闭")
        .accessibility_label("关闭")
}

/// A labelled row with a control on the right. The label column flexes and
/// truncates so long copy can never push the control out of the panel.
pub fn setting_row(
    title: &'static str,
    subtitle: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .py(px(7.0))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(text(12.5).child(title))
                .child(caption(10.5).truncate().child(subtitle)),
        )
        .child(div().flex_shrink_0().child(control))
}
