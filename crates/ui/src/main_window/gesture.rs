//! The drag gesture: where the insertion line sits and when the edge scrolls.
//!
//! The decisions live in [`crate::drag`]; this module performs them against the
//! window's scroll handle and spawns the auto-scroll task.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_watchlist::Symbol;

use super::MainWindow;
use super::preview::WatchDrag;
use crate::drag;
use crate::metrics::MainLayout;

impl MainWindow {
    /// Feeds the pointer to [`DragState::track`] and applies what it decides.
    ///
    /// The decision (insertion slot, edge auto-scroll) lives in `drag`; this
    /// only performs the effects GPUI owns.
    pub(super) fn update_drag_gap(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = self.viewport();
        let (len, compact) = {
            let app = self.app.read(cx);
            (app.watchlist.len(), app.settings.compact)
        };
        let layout = MainLayout::for_compact(compact);
        let Some(update) = self.drag.track(position, viewport, len, layout) else {
            return;
        };
        self.set_autoscroll(update.autoscroll, cx);
        if update.gap_changed {
            cx.notify();
        }
    }

    /// The scrolling list's visible rectangle and offset: the frame a drag is
    /// hit-tested against.
    pub(super) fn viewport(&self) -> drag::Viewport {
        drag::Viewport {
            bounds: self.scroll.bounds(),
            offset: self.scroll.offset(),
        }
    }

    pub(super) fn set_autoscroll(&mut self, direction: Option<f32>, cx: &mut Context<Self>) {
        if self.drag.autoscroll_direction == direction {
            return;
        }
        if let Some(direction) = direction {
            let at_limit = if direction < 0.0 {
                self.scroll.offset().y >= px(0.0)
            } else {
                self.scroll.offset().y <= -self.scroll.max_offset().y
            };
            if at_limit {
                // Cancel a task started for the opposite edge before returning.
                self.drag.stop_autoscroll();
                return;
            }
        }
        self.drag.autoscroll_direction = direction;
        self.drag.autoscroll_generation = self.drag.autoscroll_generation.wrapping_add(1);
        let generation = self.drag.autoscroll_generation;
        let Some(direction) = direction else {
            return;
        };

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.drag.autoscroll_generation != generation
                            || this.drag.source.is_none()
                        {
                            return false;
                        }
                        let current = f32::from(this.scroll.offset().y);
                        let max = f32::from(this.scroll.max_offset().y);
                        // The scroll offset is negative below the first row, so
                        // dragging towards the bottom edge decreases it.
                        let next = (current - direction * 10.0).clamp(-max, 0.0);
                        if (next - current).abs() < 0.5 {
                            this.drag.autoscroll_direction = None;
                            return false;
                        }
                        this.scroll.set_offset(point(px(0.0), px(next)));
                        let len = this.app.read(cx).watchlist.len();
                        let layout = MainLayout::for_compact(this.app.read(cx).settings.compact);
                        let gap = drag::gap_at(this.drag.position, this.viewport(), len, layout);
                        if this.drag.gap != gap {
                            this.drag.gap = gap;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn finish_drag(
        &mut self,
        dragged: &WatchDrag,
        row_index: usize,
        cx: &mut Context<Self>,
    ) {
        self.drag.stop_autoscroll();
        let was_active = self.drag.source.take().is_some();
        let gap = self.drag.gap.take();
        if !was_active {
            self.drag.order.clear();
            cx.notify();
            return;
        }
        let gap = gap.unwrap_or(row_index);
        let old_order = std::mem::take(&mut self.drag.order);
        let changed = self.app.update(cx, |app, cx| {
            app.drag_active = false;
            app.move_symbol_to_gap(&dragged.symbol, gap, cx)
        });
        if changed {
            self.animate_reorder(&old_order, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.drag.stop_autoscroll();
        if self.app.read(cx).drag_active {
            self.app.update(cx, |app, _| app.drag_active = false);
        }
        let had_source = self.drag.source.take().is_some();
        if self.drag.gap.take().is_some() || !self.drag.order.is_empty() || had_source {
            self.drag.order.clear();
            cx.notify();
        }
    }

    /// FLIP: after the model has already reordered, start every row at its old
    /// vertical offset and animate it back to zero. Rows that did not move get
    /// no animation element at all.
    pub(super) fn animate_reorder(&mut self, old_order: &[Symbol], cx: &mut Context<Self>) {
        let new_order: Vec<Symbol> = self
            .app
            .read(cx)
            .watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect();
        let step = MainLayout::for_compact(self.app.read(cx).settings.compact).row_step();
        self.drag.slide = drag::slide_offsets(old_order, &new_order, step);
        self.drag.slide_generation = self.drag.slide_generation.wrapping_add(1);

        // Drop the offsets once the rows have settled, so ordinary renders do
        // not keep wrapping every row in an animation element.
        let generation = self.drag.slide_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(220))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.drag.slide_generation == generation {
                    this.drag.slide.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
