//! The watchlist document: rows, ordering, selection, and the search that finds
//! new symbols to add.
//!
//! A symbol is the identity; the display name is only a label, because A-share
//! names change and are not unique across boards.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::SearchHit;
use panban_watchlist::{Symbol, WatchItem};
use tracing::{debug, warn};

use crate::{DetailState, PanBanApp, UiRequest, now_ms};

impl PanBanApp {
    pub(crate) fn persist_watchlist(&mut self) {
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_watchlist(self.watchlist.items()) {
            warn!(%error, "failed to persist the watchlist");
        }
    }

    pub(crate) fn seed_demo_watchlist(&mut self) {
        for (code, name) in [
            ("600519", "贵州茅台"),
            ("300308", "中际旭创"),
            ("300750", "宁德时代"),
            ("300059", "东方财富"),
        ] {
            if let Some(market) = panban_watchlist::Market::infer_from_code(code) {
                let _ = self.watchlist.add(WatchItem::new(
                    Symbol::new(code, market),
                    name,
                    now_ms() / 1000,
                ));
            }
        }
    }

    /// Keeps exactly one valid selection: the current one, otherwise the first
    /// row. Called after every watchlist change so expanding never shows blank.
    pub fn ensure_selection(&mut self, cx: &mut Context<Self>) {
        let valid = self
            .detail
            .symbol
            .as_ref()
            .is_some_and(|symbol| self.watchlist.contains(symbol));
        if valid {
            return;
        }
        let first = self
            .watchlist
            .items()
            .first()
            .map(|item| item.symbol.clone());
        match first {
            Some(symbol) => self.open_detail(symbol, cx),
            None => {
                self.detail = DetailState::default();
                cx.notify();
            }
        }
    }

    pub fn symbols(&self) -> Vec<Symbol> {
        self.watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect()
    }

    pub fn add_symbol(&mut self, hit: &SearchHit, cx: &mut Context<Self>) {
        let item = WatchItem::new(hit.symbol.clone(), hit.name.clone(), now_ms() / 1000);
        match self.watchlist.add(item) {
            Ok(()) => {
                // The query and its results stay: the palette marks the row as
                // added instead, so the user can see what just happened and
                // keep picking from the same search.
                // You add a stock because you want to look at it, so it becomes
                // the selected row (and the list scrolls it into view).
                self.detail.symbol = Some(hit.symbol.clone());
                debug!(symbol = %hit.symbol, "added to watchlist");
                self.persist_watchlist();
                self.ensure_selection(cx);
                self.request_quotes_now(cx);
            }
            Err(error) => {
                self.search.error = Some(error.to_string());
            }
        }
        cx.notify();
    }

    /// Moves a stock one slot up or down and persists the new order.
    pub fn move_symbol(&mut self, symbol: &Symbol, delta: isize, cx: &mut Context<Self>) {
        let Some(from) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return;
        };
        let to = from as isize + delta;
        if to < 0 || to >= self.watchlist.len() as isize {
            return;
        }
        if self.watchlist.reorder(from, to as usize) {
            self.persist_watchlist();
            cx.notify();
        }
    }

    /// Moves `symbol` into `gap`, where `gap` is the slot before `gap` rows
    /// (0..=len). Returns whether the order changed.
    pub fn move_symbol_to_gap(
        &mut self,
        symbol: &Symbol,
        gap: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(from) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return false;
        };
        let len = self.watchlist.len();
        let gap = gap.min(len);
        // Removing the source shifts everything below it up by one slot.
        let to = if from < gap { gap - 1 } else { gap };
        let to = to.min(len.saturating_sub(1));
        if self.watchlist.reorder(from, to) {
            debug!(symbol = %symbol, from, to, "reordered watchlist");
            self.persist_watchlist();
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn remove_symbol(&mut self, symbol: &Symbol, cx: &mut Context<Self>) {
        if let Err(error) = self.watchlist.remove(symbol) {
            warn!(%error, "failed to remove from watchlist");
        }
        self.quotes.remove(symbol);
        self.persist_watchlist();
        if self.detail.symbol.as_ref() == Some(symbol) {
            self.detail = DetailState::default();
        }
        self.ensure_selection(cx);
        cx.notify();
    }

    /// Cancels a row drag from the Escape interceptor without hiding the
    /// window. The main window clears its preview on the next observation.
    pub fn request_drag_cancel(&mut self, cx: &mut Context<Self>) {
        self.drag_active = false;
        self.drag_cancel = self.drag_cancel.wrapping_add(1);
        cx.notify();
    }

    pub fn open_row_menu(&mut self, symbol: Symbol, x: f32, y: f32, cx: &mut Context<Self>) {
        self.row_menu = Some(crate::RowMenu { symbol, x, y });
        cx.notify();
    }

    pub fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Moves the palette's highlight, wrapping at both ends.
    pub fn select_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.search.hits.len();
        if len == 0 {
            return;
        }
        let current = self.search.selected.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        if next != self.search.selected {
            self.search.selected = next;
            cx.notify();
        }
    }

    /// Puts the highlight on a row the pointer picked.
    pub fn select_search_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.search.hits.len() && index != self.search.selected {
            self.search.selected = index;
            cx.notify();
        }
    }

    /// Adds or removes the highlighted hit - what Enter and the +/- control do.
    pub fn toggle_selected_search(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.search.hits.get(self.search.selected).cloned() else {
            return;
        };
        if self.watchlist.contains(&hit.symbol) {
            self.remove_symbol(&hit.symbol, cx);
        } else {
            self.add_symbol(&hit, cx);
        }
    }

    /// Opens the add-a-stock palette. The window belongs to a view, so this
    /// only clears the field and asks for it.
    pub fn open_search(&mut self, cx: &mut Context<Self>) {
        self.search.query.clear();
        self.search.hits.clear();
        self.search.error = None;
        self.shell.request(UiRequest::OpenSearch);
        cx.notify();
    }

    pub fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search.query = query.clone();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        if query.trim().is_empty() {
            self.search.hits.clear();
            self.search.quotes.clear();
            self.search.selected = 0;
            self.search.loading = false;
            self.search.error = None;
            cx.notify();
            return;
        }
        // Results belong to the previous query: keeping them would let Enter or
        // a click add a stock the user is no longer looking at while the
        // debounce is still running.
        self.search.hits.clear();
        self.search.quotes.clear();
        self.search.selected = 0;
        self.search.error = None;
        self.search.loading = true;
        let provider = self.provider.clone();
        cx.spawn(async move |this, cx| {
            // Small debounce so typing a name does not fire a request per key.
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let stale = this
                .update(cx, |this, _| this.search.generation != generation)
                .unwrap_or(true);
            if stale {
                return;
            }
            let result = provider.search(query.as_str()).await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation != generation {
                    return;
                }
                this.search.loading = false;
                match result {
                    Ok(hits) => {
                        this.search.hits = hits;
                        this.search.selected = 0;
                        this.search.error = None;
                        // Prices make a hit recognisable at a glance, so ask for
                        // the first screenful while the list is already up.
                        let symbols: Vec<Symbol> = this
                            .search
                            .hits
                            .iter()
                            .take(8)
                            .map(|hit| hit.symbol.clone())
                            .collect();
                        if !symbols.is_empty() {
                            let provider = this.provider.clone();
                            let generation = this.search.generation;
                            cx.spawn(async move |this, cx| {
                                let Ok(quotes) = provider.quotes(&symbols).await else {
                                    return;
                                };
                                let _ = this.update(cx, |this, cx| {
                                    if this.search.generation != generation {
                                        return;
                                    }
                                    this.search.quotes = quotes
                                        .into_iter()
                                        .map(|quote| (quote.symbol.clone(), quote))
                                        .collect();
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                    }
                    Err(error) => {
                        this.search.hits.clear();
                        this.search.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
