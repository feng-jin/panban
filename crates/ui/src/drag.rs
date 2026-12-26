//! Everything a watchlist row drag decides, and the state it mutates.
//!
//! The floating window owns the gesture and the GPUI effects (spawning the
//! auto-scroll task, notifying). This module owns the *decisions*: which
//! insertion slot the pointer selects, whether the pointer is near an edge,
//! and where each row must start for the post-drop slide. Keeping the policy
//! here means the preview, the insertion line, edge auto-scroll and the FLIP
//! slide cannot drift apart, and the maths is testable without a window.

use std::collections::HashMap;

use gpui_kit::base::{Transition, TransitionState};
use gpui_kit::*;
use panban_watchlist::Symbol;

use crate::metrics::MainLayout;

#[derive(Clone)]
pub struct RowSlide {
    motion: TransitionState<f32>,
    pub current: f32,
    started: bool,
}

impl RowSlide {
    pub fn new(offset: f32) -> Self {
        Self {
            motion: TransitionState::default(),
            current: offset,
            started: false,
        }
    }

    pub fn sample(&mut self, policy: Transition, window: &mut Window, cx: &mut App) -> f32 {
        if !self.started {
            self.motion.sample(self.current, policy.clone(), window, cx);
            self.started = true;
        }
        let sample = self.motion.sample(0.0, policy, window, cx);
        self.current = sample.value;
        self.current
    }
}

/// Everything a row drag mutates.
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
    /// Target-driven offsets for the post-drop slide, keyed by symbol.
    pub slide: HashMap<Symbol, RowSlide>,
}

impl Default for DragState {
    fn default() -> Self {
        Self {
            gap: None,
            source: None,
            position: point(px(0.0), px(0.0)),
            autoscroll_direction: None,
            autoscroll_generation: 0,
            slide: HashMap::new(),
        }
    }
}

/// The scrolling list a drag is hit-tested against, in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Visible rectangle of the list.
    pub bounds: Bounds<Pixels>,
    /// Current scroll offset, negative once the list is scrolled down.
    pub offset: Point<Pixels>,
}

impl Viewport {
    pub fn contains(&self, pointer: Point<Pixels>) -> bool {
        pointer.x >= self.bounds.left()
            && pointer.x <= self.bounds.right()
            && pointer.y >= self.bounds.top()
            && pointer.y <= self.bounds.bottom()
    }
}

/// What one pointer move means for an in-flight drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragUpdate {
    /// Insertion slot the pointer now selects, or `None` outside the list.
    pub gap: Option<usize>,
    /// `-1.0` near the top edge, `1.0` near the bottom edge, otherwise `None`.
    pub autoscroll: Option<f32>,
    /// Whether the insertion slot moved, so the caller knows to repaint.
    pub gap_changed: bool,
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

    /// Tracks the pointer for an in-flight drag.
    ///
    /// Returns `None` when no drag is active: there is no gesture to track and
    /// the caller should do nothing.
    pub fn track(
        &mut self,
        pointer: Point<Pixels>,
        viewport: Viewport,
        len: usize,
        layout: MainLayout,
    ) -> Option<DragUpdate> {
        // No drag in flight: there is no gesture to track.
        self.source.as_ref()?;
        self.position = pointer;

        let inside = viewport.contains(pointer);
        // Holding a dragged row near an edge scrolls the viewport, so the
        // gesture also works for rows that start outside the two-row viewport.
        let edge = (layout.row * 0.35).max(12.0);
        let autoscroll = if !inside {
            None
        } else if pointer.y < viewport.bounds.top() + px(edge) {
            Some(-1.0)
        } else if pointer.y > viewport.bounds.bottom() - px(edge) {
            Some(1.0)
        } else {
            None
        };

        let gap = if inside {
            gap_at(pointer, viewport, len, layout)
        } else {
            None
        };
        let gap_changed = self.gap != gap;
        self.gap = gap;

        Some(DragUpdate {
            gap,
            autoscroll,
            gap_changed,
        })
    }
}

/// Maps the pointer to an insertion slot.
///
/// The list is a normal scrolling viewport, so the slot is computed in content
/// coordinates; this is also what lets the insertion line sit exactly between
/// two rows.
pub fn gap_at(
    pointer: Point<Pixels>,
    viewport: Viewport,
    len: usize,
    layout: MainLayout,
) -> Option<usize> {
    if !viewport.contains(pointer) {
        return None;
    }
    let y = f32::from(pointer.y - viewport.bounds.top() - viewport.offset.y);
    if y <= 0.0 {
        return Some(0);
    }
    let step = layout.row_step();
    let index = (y / step).floor() as usize;
    if index >= len {
        return Some(len);
    }
    let within = y - index as f32 * step;
    let gap = if within > layout.row * 0.5 {
        index + 1
    } else {
        index
    };
    Some(gap.min(len))
}

/// Start offsets for the post-drop slide, keyed by symbol.
///
/// FLIP: after the model has already reordered, every row that moved starts at
/// its old vertical offset and animates back to zero. Rows that did not move get
/// no entry at all, so an ordinary render never wraps them in an animation.
pub fn slide_offsets(
    old_order: &[Symbol],
    new_order: &[Symbol],
    step: f32,
) -> HashMap<Symbol, f32> {
    let old_positions: HashMap<Symbol, usize> = old_order
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, symbol)| (symbol, index))
        .collect();

    new_order
        .iter()
        .enumerate()
        .filter_map(|(new_index, symbol)| {
            let old_index = *old_positions.get(symbol)?;
            let offset = (old_index as f32 - new_index as f32) * step;
            (offset.abs() > 0.5).then(|| (symbol.clone(), offset))
        })
        .collect()
}

/// Retargets an in-flight slide from its sampled position instead of restarting
/// from the model's previous settled slot.
pub fn retarget_slides(
    previous: HashMap<Symbol, RowSlide>,
    deltas: HashMap<Symbol, f32>,
) -> HashMap<Symbol, RowSlide> {
    let symbols = previous
        .keys()
        .chain(deltas.keys())
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    symbols
        .into_iter()
        .filter_map(|symbol| {
            let current = previous.get(&symbol).map_or(0.0, |slide| slide.current);
            let offset = current + deltas.get(&symbol).copied().unwrap_or(0.0);
            (offset.abs() > 0.5).then(|| (symbol.clone(), RowSlide::new(offset)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{DragState, Viewport, gap_at, slide_offsets};
    use crate::metrics::MainLayout;
    use gpui_kit::{Bounds, point, px, size};
    use panban_watchlist::{Market, Symbol};

    fn layout() -> MainLayout {
        MainLayout::COMPACT
    }

    /// A 200x120 list whose top edge sits at `top` and that is scrolled by
    /// `offset_y` (negative once scrolled down).
    fn viewport(top: f32, offset_y: f32) -> Viewport {
        Viewport {
            bounds: Bounds::new(point(px(0.0), px(top)), size(px(200.0), px(120.0))),
            offset: point(px(0.0), px(offset_y)),
        }
    }

    fn symbol(code: &str) -> Symbol {
        Symbol::new(code, Market::Shanghai)
    }

    fn dragging() -> DragState {
        DragState {
            source: Some(symbol("600519")),
            ..Default::default()
        }
    }

    #[test]
    fn a_default_state_is_idle() {
        let state = DragState::default();
        assert!(!state.is_active());
        assert!(state.gap.is_none());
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
    fn a_pointer_at_the_top_edge_inserts_before_the_first_row() {
        let gap = gap_at(
            point(px(10.0), px(101.0)),
            viewport(100.0, 0.0),
            3,
            layout(),
        );
        assert_eq!(gap, Some(0));
    }

    #[test]
    fn the_upper_half_of_a_row_selects_the_slot_above_it() {
        let layout = layout();
        let y = 100.0 + layout.row * 0.25;
        let gap = gap_at(point(px(10.0), px(y)), viewport(100.0, 0.0), 3, layout);
        assert_eq!(gap, Some(0));
    }

    #[test]
    fn the_lower_half_of_a_row_selects_the_slot_below_it() {
        let layout = layout();
        let y = 100.0 + layout.row * 0.75;
        let gap = gap_at(point(px(10.0), px(y)), viewport(100.0, 0.0), 3, layout);
        assert_eq!(gap, Some(1));
    }

    #[test]
    fn a_pointer_outside_the_list_selects_no_slot() {
        let gap = gap_at(
            point(px(500.0), px(110.0)),
            viewport(100.0, 0.0),
            3,
            layout(),
        );
        assert_eq!(gap, None);
    }

    #[test]
    fn the_scroll_offset_moves_the_slot() {
        let layout = layout();
        let scrolled = viewport(100.0, -layout.row_step());
        // One row of content has scrolled past, so a couple of points below the
        // top border is already the second row's first half.
        let gap = gap_at(point(px(10.0), px(101.0)), scrolled, 3, layout);
        assert_eq!(gap, Some(1));
    }

    #[test]
    fn a_pointer_below_the_last_row_selects_the_trailing_slot() {
        let layout = layout();
        // Just past the third row, still inside the list's visible rectangle.
        let y = 100.0 + layout.row_step() * 3.0 + 1.0;
        let gap = gap_at(point(px(10.0), px(y)), viewport(100.0, 0.0), 3, layout);
        assert_eq!(gap, Some(3));
    }

    #[test]
    fn tracking_without_a_drag_does_nothing() {
        let mut state = DragState::default();
        let pointer = point(px(10.0), px(110.0));
        assert!(
            state
                .track(pointer, viewport(100.0, 0.0), 3, layout())
                .is_none()
        );
        assert_eq!(state.position, point(px(0.0), px(0.0)));
    }

    #[test]
    fn tracking_near_an_edge_asks_for_autoscroll() {
        let layout = layout();
        let mut state = dragging();
        let near_top = state
            .track(point(px(10.0), px(101.0)), viewport(100.0, 0.0), 3, layout)
            .expect("tracked");
        assert_eq!(near_top.autoscroll, Some(-1.0));
        let near_bottom = state
            .track(point(px(10.0), px(215.0)), viewport(100.0, 0.0), 3, layout)
            .expect("tracked");
        assert_eq!(near_bottom.autoscroll, Some(1.0));
    }

    #[test]
    fn the_middle_of_the_list_does_not_autoscroll() {
        let mut state = dragging();
        let update = state
            .track(
                point(px(10.0), px(160.0)),
                viewport(100.0, 0.0),
                3,
                layout(),
            )
            .expect("tracked");
        assert_eq!(update.autoscroll, None);
    }

    #[test]
    fn a_pointer_leaving_the_list_takes_the_insertion_line_away() {
        let mut state = dragging();
        state
            .track(
                point(px(10.0), px(110.0)),
                viewport(100.0, 0.0),
                3,
                layout(),
            )
            .expect("tracked");
        assert!(state.gap.is_some());
        let left = state
            .track(
                point(px(500.0), px(110.0)),
                viewport(100.0, 0.0),
                3,
                layout(),
            )
            .expect("tracked");
        assert_eq!(left.gap, None);
        assert!(left.gap_changed);
        assert_eq!(left.autoscroll, None);
    }

    #[test]
    fn tracking_reports_a_moved_insertion_slot_once() {
        let mut state = dragging();
        let first = state
            .track(
                point(px(10.0), px(110.0)),
                viewport(100.0, 0.0),
                3,
                layout(),
            )
            .expect("tracked");
        assert!(first.gap_changed);
        let again = state
            .track(
                point(px(10.0), px(111.0)),
                viewport(100.0, 0.0),
                3,
                layout(),
            )
            .expect("tracked");
        assert!(!again.gap_changed);
        assert_eq!(again.gap, first.gap);
    }

    #[test]
    fn a_swap_moves_each_row_by_one_step() {
        let (a, b) = (symbol("600519"), symbol("000001"));
        let offsets = slide_offsets(&[a.clone(), b.clone()], &[b.clone(), a.clone()], 10.0);
        assert_eq!(offsets.get(&a), Some(&-10.0));
        assert_eq!(offsets.get(&b), Some(&10.0));
    }

    #[test]
    fn an_unchanged_order_slides_nothing() {
        let items = [symbol("600519"), symbol("000001")];
        assert!(slide_offsets(&items, &items, 10.0).is_empty());
    }

    #[test]
    fn a_row_dragged_to_the_front_shifts_the_others_down() {
        let (a, b, c) = (symbol("600519"), symbol("000001"), symbol("300750"));
        let offsets = slide_offsets(
            &[a.clone(), b.clone(), c.clone()],
            &[c.clone(), a.clone(), b.clone()],
            10.0,
        );
        assert_eq!(offsets.get(&c), Some(&20.0));
        assert_eq!(offsets.get(&a), Some(&-10.0));
        assert_eq!(offsets.get(&b), Some(&-10.0));
    }

    #[test]
    fn an_interrupted_slide_starts_at_its_sampled_position() {
        let moved = symbol("600519");
        let settling = symbol("000001");
        let previous = std::collections::HashMap::from([
            (moved.clone(), super::RowSlide::new(8.0)),
            (settling.clone(), super::RowSlide::new(-4.0)),
        ]);
        let deltas = std::collections::HashMap::from([(moved.clone(), -10.0)]);
        let next = super::retarget_slides(previous, deltas);
        assert_eq!(next[&moved].current, -2.0);
        assert_eq!(next[&settling].current, -4.0);
    }
}
