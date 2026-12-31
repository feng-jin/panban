//! Layout profiles for the floating watchlist.
//!
//! The default horizontal layout and narrow two-line layout share the exact
//! same metrics for rendering, scrolling, drag hit-testing and sizing.

pub const VISIBLE_ROWS: usize = 2;

/// Logical points shared by both layouts, the drag image and the settings sample.
pub const QUOTE_NAME: f32 = 10.5;
pub const QUOTE_PRICE: f32 = 12.0;
pub const QUOTE_CHANGE: f32 = 10.5;
pub const QUOTE_META: f32 = 10.0;
pub const QUOTE_COLUMN: f32 = 52.;
pub const QUOTE_GAP: f32 = 6.;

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
    pub strip_pad: f32,
    pub row_pad: f32,
    pub preview_width: f32,
}

impl MainLayout {
    pub const STANDARD: Self = Self {
        compact: false,
        width: 192.0,
        min_width: 176.0,
        min_height: 52.0,
        strip: 20.0,
        row: 26.0,
        gap: 0.0,
        body_side: 4.0,
        body_bottom: 4.0,
        radius: 10.0,
        row_radius: 6.0,
        strip_pad: 4.0,
        row_pad: 5.0,
        preview_width: 184.0,
    };

    pub const COMPACT: Self = Self {
        compact: true,
        width: 150.0,
        min_width: 140.0,
        min_height: 66.0,
        row: 36.0,
        preview_width: 142.0,
        ..Self::STANDARD
    };

    pub fn for_compact(compact: bool) -> Self {
        if compact {
            Self::COMPACT
        } else {
            Self::STANDARD
        }
    }

    /// Default window height: strip + two rows + one inter-row gap + body
    /// bottom padding.
    ///
    /// This is the size a profile opens at, not a size to enforce: the window is
    /// resizable, so a height the user dragged is stored in the window frame and
    /// restored. Watchlist changes must scroll inside the window, never resize
    /// it back to this default.
    pub fn window_height(&self) -> u32 {
        (self.strip
            + self.row * VISIBLE_ROWS as f32
            + self.gap * VISIBLE_ROWS.saturating_sub(1) as f32
            + self.body_bottom)
            .round() as u32
    }

    pub fn row_step(&self) -> f32 {
        self.row + self.gap
    }
}

#[cfg(test)]
mod tests {
    use super::{MainLayout, QUOTE_COLUMN, QUOTE_GAP, QUOTE_NAME, VISIBLE_ROWS};

    #[test]
    fn four_character_name_fits_next_to_the_numbers_at_minimum_width() {
        let layout = MainLayout::STANDARD;
        let padding = 2. * (layout.body_side + layout.row_pad);
        let remaining = layout.min_width - padding - 2. * (QUOTE_COLUMN + QUOTE_GAP);
        assert!(remaining >= 4. * QUOTE_NAME);
    }

    #[test]
    fn profiles_fit_exactly_two_rows() {
        // The literal heights are the chrome plus exactly VISIBLE_ROWS rows;
        // they move only when the chrome does, which is why this test exists.
        let standard = MainLayout::STANDARD;
        assert_eq!(standard.window_height(), 76);
        assert_eq!(standard.width, 192.0);
        assert_eq!(standard.row_step(), 26.0);
        assert!(!standard.compact);

        let compact = MainLayout::COMPACT;
        assert_eq!(compact.window_height(), 96);
        assert_eq!(compact.row_step(), 36.0);
        assert!(compact.compact);
        assert!(compact.width < standard.width);
        assert!(compact.row > standard.row);
        assert_eq!(compact.width, 150.0);
        assert_eq!(compact.strip, standard.strip);
        assert_eq!(VISIBLE_ROWS, 2);
    }
}
