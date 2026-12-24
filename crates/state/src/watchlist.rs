//! The watchlist document: rows, ordering, selection, and the search that finds
//! new symbols to add.
//!
//! A symbol is the identity; the display name is only a label, because A-share
//! names change and are not unique across boards.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::clock::now_ms;
use panban_core::{Quote, SearchHit};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tracing::{debug, warn};

use crate::{DetailState, PanBanApp, UiRequest};
use panban_protocol::WatchlistSnapshot;

pub(crate) struct RemovedWatchItem {
    item: WatchItem,
    position: usize,
    quote: Option<Quote>,
}

/// One watchlist write as the floating window's error state sees it.
///
/// Starting another write or a success clears the previous failure; a failure
/// replaces it. Snapshot reloads deliberately do not go through here, so a
/// fresh list after a conflict cannot wipe the message that explains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WatchlistWriteOutcome {
    Started,
    Succeeded,
    Failed(String),
}

impl PanBanApp {
    /// Applies one add/remove/reorder/undo outcome to the error the floating
    /// window shows. Search failures keep their own `search.error` path.
    pub(crate) fn apply_watchlist_write_outcome(&mut self, outcome: WatchlistWriteOutcome) {
        self.watchlist_error = match outcome {
            WatchlistWriteOutcome::Started | WatchlistWriteOutcome::Succeeded => None,
            WatchlistWriteOutcome::Failed(message) => Some(message),
        };
    }

    /// Dismisses the floating window's watchlist error banner.
    pub fn dismiss_watchlist_error(&mut self, cx: &mut Context<Self>) {
        if self.watchlist_error.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn apply_watchlist_snapshot(
        &mut self,
        snapshot: WatchlistSnapshot,
        cx: &mut Context<Self>,
    ) {
        if snapshot.revision < self.watchlist_revision {
            debug!(
                revision = snapshot.revision,
                current = self.watchlist_revision,
                "ignored an older watchlist snapshot"
            );
            return;
        }
        debug!(
            revision = snapshot.revision,
            items = snapshot.items.len(),
            "received watchlist snapshot"
        );
        let watchlist = match Watchlist::new(snapshot.items) {
            Ok(watchlist) => watchlist,
            Err(error) => {
                warn!(%error, "received an invalid watchlist snapshot");
                self.connection_error = Some(format!("自选股快照无效：{error}"));
                self.sync_menu();
                cx.notify();
                return;
            }
        };
        self.watchlist_loaded = true;
        for old in self.watchlist.items() {
            if !watchlist.contains(&old.symbol) {
                self.quotes.remove(&old.symbol);
                self.missing_quotes.remove(&old.symbol);
            }
        }
        self.watchlist = watchlist;
        self.watchlist_revision = snapshot.revision;
        self.ensure_selection(cx);
        self.sync_menu();
        cx.notify();
    }

    pub(crate) fn reload_watchlist(&self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = client.watchlist().await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(snapshot) => app.apply_watchlist_snapshot(snapshot, cx),
                Err(error) => {
                    app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(format!(
                        "自选列表刷新失败：{}",
                        error.message
                    )));
                    cx.notify();
                }
            });
        })
        .detach();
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
                if self.panel_kind() == Some(crate::PanelKind::Detail) {
                    self.dismiss_panel(cx);
                }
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
        self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Started);
        let item = WatchItem::new(hit.symbol.clone(), hit.name.clone(), now_ms() / 1000);
        match self.watchlist.add(item.clone()) {
            Ok(()) => {
                // The query and its results stay: the palette marks the row as
                // added instead, so the user can see what just happened and
                // keep picking from the same search.
                // You add a stock because you want to look at it, so it becomes
                // the selected row (and the list scrolls it into view).
                // Use the same path as clicking a row: it resets the series
                // and request gates for the new symbol and loads only if a
                // detail window is currently open.
                self.open_detail(hit.symbol.clone(), cx);
                debug!(symbol = %hit.symbol, "added to watchlist");
                let client = self.client.clone();
                cx.spawn(
                    async move |this, cx| match client.add_watchlist(item).await {
                        Ok(snapshot) => {
                            let _ = this.update(cx, |app, cx| {
                                app.apply_watchlist_snapshot(snapshot, cx);
                                app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Succeeded);
                                app.restart_quote_subscription(cx);
                            });
                        }
                        Err(error) => {
                            let _ = this.update(cx, |app, cx| {
                                app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(
                                    error.message,
                                ));
                                app.reload_watchlist(cx);
                                cx.notify();
                            });
                        }
                    },
                )
                .detach();
                self.ensure_selection(cx);
                self.request_quotes_now(cx);
            }
            Err(error) => {
                self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(format!(
                    "无法添加 {}：{error}",
                    hit.name
                )));
            }
        }
        cx.notify();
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
        let to = if from < gap { gap - 1 } else { gap };
        self.move_symbol_to_index(symbol, to, cx)
    }

    pub fn move_symbol_to_index(
        &mut self,
        symbol: &Symbol,
        to: usize,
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
        let to = to.min(self.watchlist.len().saturating_sub(1));
        if !self.watchlist.reorder(from, to) {
            return false;
        }
        self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Started);
        debug!(%symbol, from, to, "reordered watchlist");
        let client = self.client.clone();
        let symbols = self
            .watchlist
            .items()
            .iter()
            .map(|item| item.symbol.clone())
            .collect();
        let base_revision = self.watchlist_revision;
        cx.spawn(async move |this, cx| {
            match client.reorder_watchlist(symbols, base_revision).await {
                Ok(snapshot) => {
                    let _ = this.update(cx, |app, cx| {
                        app.apply_watchlist_snapshot(snapshot, cx);
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Succeeded);
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(
                            error.message,
                        ));
                        app.reload_watchlist(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        cx.notify();
        true
    }

    pub fn nudge_symbol(&mut self, symbol: &Symbol, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return false;
        };
        let target = index
            .saturating_add_signed(delta)
            .min(self.watchlist.len() - 1);
        self.move_symbol_to_index(symbol, target, cx)
    }

    pub fn remove_symbol(&mut self, symbol: &Symbol, cx: &mut Context<Self>) {
        let Some(position) = self
            .watchlist
            .items()
            .iter()
            .position(|item| &item.symbol == symbol)
        else {
            return;
        };
        self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Started);
        let item = match self.watchlist.remove(symbol) {
            Ok(item) => item,
            Err(error) => {
                warn!(%error, "failed to remove from watchlist");
                self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(format!(
                    "无法移除 {symbol}：{error}"
                )));
                cx.notify();
                return;
            }
        };
        self.missing_quotes.remove(symbol);
        let quote = self.quotes.remove(symbol);
        self.undo_generation = self.undo_generation.wrapping_add(1);
        let undo_generation = self.undo_generation;
        self.last_removed = Some(RemovedWatchItem {
            item: item.clone(),
            position,
            quote,
        });
        let client = self.client.clone();
        let remote_symbol = symbol.clone();
        cx.spawn(
            async move |this, cx| match client.remove_watchlist(remote_symbol).await {
                Ok(snapshot) => {
                    let _ = this.update(cx, |app, cx| {
                        app.apply_watchlist_snapshot(snapshot, cx);
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Succeeded);
                        app.restart_quote_subscription(cx);
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.undo_generation == undo_generation {
                            app.last_removed = None;
                        }
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(
                            error.message,
                        ));
                        app.reload_watchlist(cx);
                        cx.notify();
                    });
                }
            },
        )
        .detach();
        if self.detail.symbol.as_ref() == Some(symbol) {
            self.detail = DetailState::default();
        }
        self.ensure_selection(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |app, cx| {
                if app.undo_generation == undo_generation {
                    app.last_removed = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn undo_label(&self) -> Option<String> {
        self.last_removed
            .as_ref()
            .map(|removed| format!("已移除 {}", removed.item.name))
    }

    pub fn undo_remove(&mut self, cx: &mut Context<Self>) {
        let Some(removed) = self.last_removed.take() else {
            return;
        };
        self.undo_generation = self.undo_generation.wrapping_add(1);
        if self.watchlist.contains(&removed.item.symbol) {
            cx.notify();
            return;
        }
        let RemovedWatchItem {
            item,
            position,
            quote,
        } = removed;
        self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Started);
        if let Err(error) = self.watchlist.restore(item.clone(), position) {
            warn!(%error, "failed to restore watchlist item");
            self.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(format!(
                "无法撤销移除：{error}"
            )));
            cx.notify();
            return;
        }
        if let Some(quote) = quote {
            self.quotes.apply([quote]);
        }
        // Keep the same reset/load path as adding a stock; the restored row is
        // selected and, if the detail window is open, its series must reload.
        self.open_detail(item.symbol.clone(), cx);
        let client = self.client.clone();
        cx.spawn(
            async move |this, cx| match client.restore_watchlist(item, position).await {
                Ok(snapshot) => {
                    let _ = this.update(cx, |app, cx| {
                        app.apply_watchlist_snapshot(snapshot, cx);
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Succeeded);
                        app.restart_quote_subscription(cx);
                        app.request_quotes_now(cx);
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(
                            error.message,
                        ));
                        app.reload_watchlist(cx);
                        cx.notify();
                    });
                }
            },
        )
        .detach();
        cx.notify();
    }

    /// Cancels a row drag from the Escape interceptor without hiding the
    /// window. The main window clears its preview on the next observation.
    pub fn request_drag_cancel(&mut self, cx: &mut Context<Self>) {
        self.drag_active = false;
        self.drag_cancel = self.drag_cancel.wrapping_add(1);
        cx.notify();
    }

    /// Confirms a palette hit. Returns true when an existing stock was opened.
    pub fn confirm_search_hit(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let Some(hit) = self.search.hits.get(index).cloned() else {
            return false;
        };
        if self.watchlist.contains(&hit.symbol) {
            self.open_detail(hit.symbol, cx);
            true
        } else {
            self.add_symbol(&hit, cx);
            false
        }
    }

    pub fn can_open_search(&self) -> bool {
        self.watchlist_loaded || self.connection_error.is_none()
    }

    /// Opens the add-a-stock palette. The window belongs to a view, so this
    /// only clears the field and asks for it.
    pub fn open_search(&mut self, cx: &mut Context<Self>) {
        if !self.can_open_search() {
            self.retry_quotes(cx);
            return;
        }
        if self.panel_kind() != Some(crate::PanelKind::Search) {
            self.search = crate::SearchState {
                generation: self.search.generation.wrapping_add(1),
                ..Default::default()
            };
        }
        self.shell.request(UiRequest::OpenSearch);
        cx.notify();
    }

    pub fn open_search_from_command(&mut self, cx: &mut Context<Self>) {
        self.show_main_window(cx);
        self.open_search(cx);
    }

    pub fn search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search.query = query.clone();
        self.search.generation = self.search.generation.wrapping_add(1);
        let generation = self.search.generation;
        if query.trim().is_empty() {
            self.search.hits.clear();
            self.search.loading = false;
            self.search.error = None;
            cx.notify();
            return;
        }
        // Results belong to the previous query: keeping them would let Enter or
        // a click add a stock the user is no longer looking at while the
        // debounce is still running.
        self.search.hits.clear();
        self.search.error = None;
        self.search.loading = true;
        let client = self.client.clone();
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
            let result = client.search(query.as_str(), None).await;
            let _ = this.update(cx, |this, cx| {
                if this.search.generation != generation {
                    return;
                }
                this.search.loading = false;
                match result {
                    Ok(hits) => {
                        this.search.hits = hits;
                        this.search.error = None;
                    }
                    Err(error) => {
                        this.search.hits.clear();
                        this.search.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
