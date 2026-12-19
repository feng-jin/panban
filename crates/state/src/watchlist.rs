//! The watchlist document: rows, ordering, selection, and the search that finds
//! new symbols to add.
//!
//! A symbol is the identity; the display name is only a label, because A-share
//! names change and are not unique across boards.

use std::time::Duration;

use gpui_kit::prelude::*;
use panban_core::SearchHit;
use panban_core::clock::now_ms;
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tracing::{debug, warn};

use crate::{DetailState, PanBanApp, UiRequest};
use panban_protocol::WatchlistSnapshot;

impl PanBanApp {
    pub(crate) fn apply_watchlist_snapshot(
        &mut self,
        snapshot: WatchlistSnapshot,
        cx: &mut Context<Self>,
    ) {
        debug!(
            revision = snapshot.revision,
            items = snapshot.items.len(),
            "received watchlist snapshot"
        );
        self.watchlist = Watchlist::new(snapshot.items);
        self.watchlist_revision = snapshot.revision;
        self.ensure_selection(cx);
        self.sync_menu();
        cx.notify();
    }

    pub(crate) fn reload_watchlist(&self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = client.watchlist().await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(snapshot) => app.apply_watchlist_snapshot(snapshot, cx),
                Err(error) => {
                    app.search.error = Some(error.message);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn persist_watchlist(&mut self) -> bool {
        if self.storage_write_blocked {
            self.storage_error.get_or_insert_with(|| {
                "本地数据读取失败，本次运行已停止写入以避免覆盖旧数据".to_string()
            });
            return false;
        }
        let Some(store) = &mut self.store else {
            self.storage_error.get_or_insert_with(|| {
                "本地数据库不可用，本次运行不会保存自选股与设置".to_string()
            });
            return false;
        };
        match store.save_watchlist(self.watchlist.items()) {
            Ok(()) => true,
            Err(error) => {
                warn!(%error, "failed to persist the watchlist");
                self.storage_error = Some(format!("保存本地自选股失败：{error}"));
                false
            }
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
        match self.watchlist.add(item.clone()) {
            Ok(()) => {
                // The query and its results stay: the palette marks the row as
                // added instead, so the user can see what just happened and
                // keep picking from the same search.
                // You add a stock because you want to look at it, so it becomes
                // the selected row (and the list scrolls it into view).
                self.detail.symbol = Some(hit.symbol.clone());
                debug!(symbol = %hit.symbol, "added to watchlist");
                if let Some(client) = self.client.clone() {
                    cx.spawn(
                        async move |this, cx| match client.add_watchlist(item).await {
                            Ok(snapshot) => {
                                let _ = this.update(cx, |app, cx| {
                                    app.apply_watchlist_snapshot(snapshot, cx);
                                    app.restart_quote_subscription(cx);
                                });
                            }
                            Err(error) => {
                                let _ = this.update(cx, |app, cx| {
                                    app.search.error = Some(error.message);
                                    app.reload_watchlist(cx);
                                });
                            }
                        },
                    )
                    .detach();
                } else {
                    self.persist_watchlist();
                }
                self.ensure_selection(cx);
                self.request_quotes_now(cx);
            }
            Err(error) => {
                self.search.error = Some(error.to_string());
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
        // Removing the source shifts everything below it up by one slot.
        let to = if from < gap { gap - 1 } else { gap };
        let to = to.min(len.saturating_sub(1));
        if self.watchlist.reorder(from, to) {
            debug!(symbol = %symbol, from, to, "reordered watchlist");
            if let Some(client) = self.client.clone() {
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
                            let _ = this
                                .update(cx, |app, cx| app.apply_watchlist_snapshot(snapshot, cx));
                        }
                        Err(error) => {
                            let _ = this.update(cx, |app, cx| {
                                app.search.error = Some(error.message);
                                app.reload_watchlist(cx);
                            });
                        }
                    }
                })
                .detach();
            } else {
                self.persist_watchlist();
            }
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
        if let Some(client) = self.client.clone() {
            let symbol = symbol.clone();
            cx.spawn(
                async move |this, cx| match client.remove_watchlist(symbol).await {
                    Ok(snapshot) => {
                        let _ = this.update(cx, |app, cx| {
                            app.apply_watchlist_snapshot(snapshot, cx);
                            app.restart_quote_subscription(cx);
                        });
                    }
                    Err(error) => {
                        let _ = this.update(cx, |app, cx| {
                            app.search.error = Some(error.message);
                            app.reload_watchlist(cx);
                        });
                    }
                },
            )
            .detach();
        } else {
            self.persist_watchlist();
        }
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

    /// Adds or removes a hit confirmed by the palette or its +/- control.
    pub fn toggle_search_hit(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.search.hits.get(index).cloned() else {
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
                        this.search.error = None;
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
