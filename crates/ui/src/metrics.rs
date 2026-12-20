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
    /// Height of the drag strip.
    pub strip: f32,
    pub row: f32,
    pub gap: f32,
    pub body_side: f32,
    pub body_bottom: f32,
    pub radius: f32,
    pub row_radius: f32,
    /// Type sizes as rem multipliers: the framework's scale is the vocabulary,
    /// and the profile only picks a step on it.
    pub list_rem: f32,
    pub secondary_rem: f32,
    pub board_rem: f32,
    pub badge_rem: f32,
    pub strip_pad: f32,
    pub row_pad: f32,
    pub menu_width: f32,
    pub preview_width: f32,
    pub warning_rem: f32,
    pub empty_rem: f32,
}

impl MainLayout {
    pub const STANDARD: Self = Self {
        compact: false,
        width: 248.0,
        min_width: 176.0,
        min_height: 96.0,
        // Just tall enough to grab and to hold the mock badge.
        strip: 22.0,
        row: 46.0,
        gap: 1.0,
        body_side: 6.0,
        body_bottom: 6.0,
        radius: 14.0,
        row_radius: 7.0,
        list_rem: 1.0,
        secondary_rem: 0.75,
        board_rem: 0.625,
        badge_rem: 0.75,
        strip_pad: 4.0,
        row_pad: 8.0,
        menu_width: 150.0,
        preview_width: 196.0,
        warning_rem: 0.875,
        empty_rem: 1.0,
    };

    pub const COMPACT: Self = Self {
        compact: true,
        width: 150.0,
        min_width: 140.0,
        min_height: 84.0,
        strip: 22.0,
        row: 36.0,
        gap: 1.0,
        body_side: 4.0,
        body_bottom: 4.0,
        radius: 11.0,
        row_radius: 6.0,
        list_rem: 0.875,
        secondary_rem: 0.75,
        board_rem: 0.5,
        badge_rem: 0.75,
        strip_pad: 3.0,
        row_pad: 6.0,
        menu_width: 128.0,
        preview_width: 138.0,
        warning_rem: 0.75,
        empty_rem: 0.875,
    };

    pub fn for_compact(compact: bool) -> Self {
        if compact {
            Self::COMPACT
        } else {
            Self::STANDARD
        }
    }

    /// Default window height: strip + two rows + one inter-row gap + body
    /// bottom padding. The extra point is a rounding margin.
    ///
    /// This is the size a profile opens at, not a size to enforce: the window is
    /// resizable, so a height the user dragged is stored in the window frame and
    /// restored. Watchlist changes must scroll inside the window, never resize
    /// it back to this default.
    pub fn window_height(&self) -> u32 {
        (self.strip
            + self.row * VISIBLE_ROWS as f32
            + self.gap * VISIBLE_ROWS.saturating_sub(1) as f32
            + self.body_bottom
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
    fn every_type_step_sits_on_the_framework_scale() {
        // The profiles pick a step on GPUI's rem scale, whose smallest step is
        // 0.125rem. A value in between would render at a size no other surface
        // can name, and changing the base font could not keep the rhythm.
        for layout in [MainLayout::STANDARD, MainLayout::COMPACT] {
            for rem in [
                layout.list_rem,
                layout.secondary_rem,
                layout.board_rem,
                layout.badge_rem,
                layout.warning_rem,
                layout.empty_rem,
            ] {
                assert!(rem > 0.0);
                assert_eq!((rem * 8.0).fract(), 0.0, "{rem} is off the rem scale");
            }
        }
    }

    #[test]
    fn profiles_fit_exactly_two_rows() {
        // The literal heights are the chrome plus exactly VISIBLE_ROWS rows;
        // they move only when the chrome does, which is why this test exists.
        let standard = MainLayout::STANDARD;
        assert_eq!(standard.window_height(), 122);
        assert_eq!(standard.row_step(), 47.0);
        assert!(!standard.compact);

        let compact = MainLayout::COMPACT;
        assert_eq!(compact.window_height(), 100);
        assert_eq!(compact.row_step(), 37.0);
        assert!(compact.compact);
        assert!(compact.width < standard.width);
        assert!(compact.row < standard.row);
        assert!(compact.list_rem < standard.list_rem);
        assert_eq!(compact.secondary_rem, standard.secondary_rem);
        assert_eq!(VISIBLE_ROWS, 2);
    }
}
