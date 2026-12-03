//! State carried while a watchlist row is being dragged.
//!
//! The floating window owns the gestures; this keeps the data they mutate in one
//! place so the preview, the insertion line, edge auto-scroll and the FLIP slide
//! cannot drift apart. Nothing here touches GPUI: the window drives it.

use std::collections::HashMap;

use gpui_kit::*;
use panban_watchlist::Symbol;

/// Everything a row drag mutates.
#[derive(Debug)]
pub struct DragState {
    /// Insertion slot: `0` is before the first row, `watchlist.len()` is after
    /// the last one.
    pub gap: Option<usize>,
    /// The row currently lifted into the drag preview.
    pub source: Option<Symbol>,
    /// Last pointer position during the drag, used by edge auto-scroll.
    pub position: Point<Pixels>,
    /// -1 near the top edge, +1 near the bottom edge, or `None`.
    pub autoscroll_direction: Option<f32>,
    pub autoscroll_generation: u64,
    /// Watchlist order captured when the drag started, used by the FLIP slide.
    pub order: Vec<Symbol>,
    /// Start offsets for the post-drop slide, keyed by symbol.
    pub slide: HashMap<Symbol, f32>,
    pub slide_generation: u64,
}

impl Default for DragState {
    fn default() -> Self {
        Self {
            gap: None,
            source: None,
            position: point(px(0.0), px(0.0)),
            autoscroll_direction: None,
            autoscroll_generation: 0,
            order: Vec::new(),
            slide: HashMap::new(),
            slide_generation: 0,
        }
    }
}

impl DragState {
    pub fn is_active(&self) -> bool {
        self.source.is_some()
    }

    /// Ends the auto-scroll task without applying the drag.
    pub fn stop_autoscroll(&mut self) {
        self.autoscroll_direction = None;
        self.autoscroll_generation = self.autoscroll_generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::DragState;
    use gpui_kit::{point, px};
    use panban_watchlist::{Market, Symbol};

    #[test]
    fn a_default_state_is_idle() {
        let state = DragState::default();
        assert!(!state.is_active());
        assert!(state.gap.is_none());
        assert!(state.order.is_empty());
    }

    #[test]
    fn stopping_autoscroll_invalidates_the_running_task() {
        let mut state = DragState {
            autoscroll_direction: Some(1.0),
            ..Default::default()
        };
        let generation = state.autoscroll_generation;
        state.stop_autoscroll();
        assert!(state.autoscroll_direction.is_none());
        assert_eq!(state.autoscroll_generation, generation + 1);
    }

    #[test]
    fn a_bound_symbol_makes_the_drag_active() {
        let state = DragState {
            source: Some(Symbol::new("600519", Market::Shanghai)),
            ..Default::default()
        };
        assert!(state.is_active());
        let _ = point(px(0.0), px(0.0));
    }
}
