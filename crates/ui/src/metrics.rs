//! Layout profiles for the floating watchlist.
//!
//! The detail, settings and chart surfaces intentionally keep their standard
//! metrics: they are occasional surfaces where chart readability and hit
//! targets matter. The floating watchlist is the always-on desktop surface, so
//! it has a compact profile that scales the window, chrome, rows and type
//! together. Keeping the profile in one place means the drag insertion maths,
//! the FLIP animation and the default window height cannot drift apart.

/// Rows visible in the compact window.
pub const VISIBLE_ROWS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MainLayout {
    pub compact: bool,
    pub width: f32,
    pub min_width: f32,
    pub min_height: f32,
    pub header: f32,
    pub footer: f32,
    pub row: f32,
    pub gap: f32,
    pub body_side: f32,
    pub body_bottom: f32,
    pub radius: f32,
    pub row_radius: f32,
    pub list_font: f32,
    pub secondary_font: f32,
    pub board_font: f32,
    pub badge_font: f32,
    pub footer_font: f32,
    pub control: f32,
    pub glyph_font: f32,
    pub header_pad: f32,
    pub header_pad_tight: f32,
    pub row_pad: f32,
    pub footer_pad: f32,
    pub menu_width: f32,
    pub menu_height: f32,
    pub menu_font: f32,
    pub menu_title_font: f32,
    pub menu_pad: f32,
    pub menu_item_pad: f32,
    pub preview_width: f32,
    pub warning_font: f32,
    pub empty_font: f32,
}

impl MainLayout {
    pub const STANDARD: Self = Self {
        compact: false,
        width: 248.0,
        min_width: 176.0,
        min_height: 96.0,
        header: 30.0,
        footer: 26.0,
        row: 46.0,
        gap: 1.0,
        body_side: 6.0,
        body_bottom: 6.0,
        radius: 14.0,
        row_radius: 7.0,
        list_font: 12.0,
        secondary_font: 8.8,
        board_font: 7.8,
        badge_font: 8.5,
        footer_font: 10.0,
        control: 22.0,
        glyph_font: 14.0,
        header_pad: 10.0,
        header_pad_tight: 4.0,
        row_pad: 8.0,
        footer_pad: 10.0,
        menu_width: 150.0,
        menu_height: 132.0,
        menu_font: 11.0,
        menu_title_font: 9.5,
        menu_pad: 4.0,
        menu_item_pad: 5.0,
        preview_width: 196.0,
        warning_font: 10.5,
        empty_font: 12.0,
    };

    pub const COMPACT: Self = Self {
        compact: true,
        width: 150.0,
        min_width: 140.0,
        min_height: 84.0,
        header: 24.0,
        footer: 20.0,
        row: 36.0,
        gap: 1.0,
        body_side: 4.0,
        body_bottom: 4.0,
        radius: 11.0,
        row_radius: 6.0,
        list_font: 11.0,
        secondary_font: 8.0,
        board_font: 7.0,
        badge_font: 7.0,
        footer_font: 9.0,
        control: 19.0,
        glyph_font: 12.5,
        header_pad: 7.0,
        header_pad_tight: 3.0,
        row_pad: 6.0,
        footer_pad: 7.0,
        menu_width: 128.0,
        menu_height: 108.0,
        menu_font: 10.0,
        menu_title_font: 8.5,
        menu_pad: 3.0,
        menu_item_pad: 4.0,
        preview_width: 138.0,
        warning_font: 9.5,
        empty_font: 11.0,
    };

    pub fn for_compact(compact: bool) -> Self {
        if compact {
            Self::COMPACT
        } else {
            Self::STANDARD
        }
    }

    /// Default window height: header + two rows + one inter-row gap + body
    /// bottom padding + footer. The extra point is the same rounding margin
    /// the standard window has always used.
    ///
    /// This is the size a profile opens at, not a size to enforce: the window is
    /// resizable, so a height the user dragged is stored in the window frame and
    /// restored. Watchlist changes must scroll inside the window, never resize
    /// it back to this default.
    pub fn window_height(&self) -> u32 {
        (self.header
            + self.row * VISIBLE_ROWS as f32
            + self.gap * VISIBLE_ROWS.saturating_sub(1) as f32
            + self.body_bottom
            + self.footer
            + 1.0)
            .round() as u32
    }

    pub fn row_step(&self) -> f32 {
        self.row + self.gap
    }
}

#[cfg(test)]
mod tests {
    use super::{MainLayout, VISIBLE_ROWS};

    #[test]
    fn profiles_fit_exactly_two_rows() {
        // The literal heights are the chrome plus exactly VISIBLE_ROWS rows;
        // they move only when the chrome does, which is why this test exists.
        let standard = MainLayout::STANDARD;
        assert_eq!(standard.window_height(), 156);
        assert_eq!(standard.row_step(), 47.0);
        assert!(!standard.compact);

        let compact = MainLayout::COMPACT;
        assert_eq!(compact.window_height(), 122);
        assert_eq!(compact.row_step(), 37.0);
        assert!(compact.compact);
        assert!(compact.width < standard.width);
        assert!(compact.row < standard.row);
        assert!(compact.list_font < standard.list_font);
        assert_eq!(VISIBLE_ROWS, 2);
    }
}
