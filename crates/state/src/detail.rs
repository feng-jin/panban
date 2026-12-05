//! The stock detail pane: which symbol, which tab, and the two loaded series.
//!
//! A load carries a generation counter; a response that arrives after the user
//! has already switched symbol or tab is dropped instead of overwriting the
//! newer state.

use gpui_kit::prelude::*;
use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_watchlist::Symbol;
use tracing::{debug, warn};

use crate::{PanBanApp, now_ms};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Intraday,
    Kline,
}

#[derive(Debug)]
pub enum LoadState<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> LoadState<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            LoadState::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, LoadState::Loading)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            LoadState::Failed(message) => Some(message),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct DetailState {
    pub symbol: Option<Symbol>,
    pub tab: DetailTab,
    pub adjustment: Adjustment,
    pub intraday: LoadState<IntradayData>,
    pub kline: LoadState<KlineData>,
    pub generation: u64,
}

impl Default for DetailState {
    fn default() -> Self {
        Self {
            symbol: None,
            tab: DetailTab::Intraday,
            adjustment: Adjustment::Forward,
            intraday: LoadState::Idle,
            kline: LoadState::Idle,
            generation: 0,
        }
    }
}

impl PanBanApp {
    /// Opens the standalone detail window (context menu only; a normal click
    /// stays inline).
    pub fn open_detached(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        self.open_detail(symbol, cx);
    }

    pub fn open_detail(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        let changed = self.detail.symbol.as_ref() != Some(&symbol);
        self.detail.symbol = Some(symbol);
        if changed {
            self.detail.tab = DetailTab::Intraday;
            self.detail.intraday = LoadState::Idle;
            self.detail.kline = LoadState::Idle;
        }
        self.load_detail(cx);
        cx.notify();
    }

    pub fn select_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        if self.detail.tab == tab {
            return;
        }
        self.detail.tab = tab;
        if tab == DetailTab::Kline && matches!(self.detail.kline, LoadState::Idle) {
            if let Some(symbol) = self.detail.symbol.clone()
                && let Some(data) = self.cached_kline(&symbol)
            {
                self.detail.kline = LoadState::Ready(data);
            }
            if matches!(self.detail.kline, LoadState::Idle) {
                self.load_kline(cx);
            }
        }
        cx.notify();
    }

    /// Loads an intraday snapshot from SQLite when it is fresh enough to paint
    /// immediately; the network refresh still runs afterwards.
    fn cached_intraday(&self, symbol: &Symbol) -> Option<IntradayData> {
        let store = self.store.as_ref()?;
        match store.load_intraday(symbol, 60_000, now_ms()) {
            Ok(data) => data,
            Err(error) => {
                warn!(%error, %symbol, "failed to load cached intraday data");
                None
            }
        }
    }

    fn cached_kline(&self, symbol: &Symbol) -> Option<KlineData> {
        let store = self.store.as_ref()?;
        match store.load_kline(symbol, self.detail.adjustment, 6 * 3600 * 1000, now_ms()) {
            Ok(data) => data,
            Err(error) => {
                warn!(%error, %symbol, "failed to load cached kline data");
                None
            }
        }
    }

    fn cache_intraday(&mut self, data: &IntradayData) {
        let now = now_ms();
        if self
            .last_intraday_cache
            .as_ref()
            .is_some_and(|(symbol, at)| symbol == &data.symbol && now.saturating_sub(*at) < 30_000)
        {
            return;
        }
        let Some(store) = &mut self.store else {
            return;
        };
        match store.save_intraday(data, now) {
            Ok(()) => self.last_intraday_cache = Some((data.symbol.clone(), now)),
            Err(error) => warn!(%error, "failed to cache intraday data"),
        }
    }

    fn cache_kline(&mut self, data: &KlineData) {
        let Some(store) = &mut self.store else {
            return;
        };
        if let Err(error) = store.save_kline(data, now_ms()) {
            warn!(%error, "failed to cache kline data");
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        self.detail.generation = self.detail.generation.wrapping_add(1);
        let generation = self.detail.generation;
        self.detail.intraday = match self.cached_intraday(&symbol) {
            Some(data) => LoadState::Ready(data),
            None => LoadState::Loading,
        };
        if self.detail.tab == DetailTab::Kline && matches!(self.detail.kline, LoadState::Idle) {
            self.detail.kline = LoadState::Loading;
        }
        let provider = self.provider.clone();
        let adjustment = self.detail.adjustment;
        cx.spawn(async move |this, cx| {
            let intraday = provider.intraday(&symbol).await;
            let kline = if matches!(
                this.update(cx, |this, _| this.detail.tab),
                Ok(DetailTab::Kline)
            ) {
                Some(provider.kline(&symbol, 240, adjustment).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation {
                    return;
                }
                this.detail.intraday = match intraday {
                    Ok(data) => {
                        let data = data.sanitize();
                        this.cache_intraday(&data);
                        LoadState::Ready(data)
                    }
                    Err(error) => {
                        if let Some(data) = this.detail.intraday.ready().cloned() {
                            debug!(%error, "intraday refresh failed; keeping existing data");
                            LoadState::Ready(data)
                        } else {
                            LoadState::Failed(error.to_string())
                        }
                    }
                };
                if let Some(kline) = kline {
                    this.detail.kline = match kline {
                        Ok(data) => {
                            let data = data.sanitize();
                            this.cache_kline(&data);
                            LoadState::Ready(data)
                        }
                        Err(error) => {
                            if let Some(data) = this.detail.kline.ready().cloned() {
                                debug!(%error, "kline refresh failed; keeping existing data");
                                LoadState::Ready(data)
                            } else {
                                LoadState::Failed(error.to_string())
                            }
                        }
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_kline(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let provider = self.provider.clone();
        let adjustment = self.detail.adjustment;
        self.detail.kline = LoadState::Loading;
        cx.spawn(async move |this, cx| {
            let result = provider.kline(&symbol, 240, adjustment).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation {
                    return;
                }
                this.detail.kline = match result {
                    Ok(data) => {
                        let data = data.sanitize();
                        this.cache_kline(&data);
                        LoadState::Ready(data)
                    }
                    Err(error) => LoadState::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_intraday_if_open(&mut self, cx: &mut Context<Self>) {
        if self.shell.detail().is_none()
            || self.detail.tab != DetailTab::Intraday
            || self.detail.symbol.is_none()
        {
            return;
        }
        if self.detail.intraday.is_loading() {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let provider = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let result = provider.intraday(&symbol).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation || this.detail.tab != DetailTab::Intraday {
                    return;
                }
                match result {
                    Ok(data) => {
                        let data = data.sanitize();
                        this.cache_intraday(&data);
                        this.detail.intraday = LoadState::Ready(data);
                        cx.notify();
                    }
                    Err(error) => {
                        debug!(%error, "background intraday refresh failed");
                    }
                }
            });
        })
        .detach();
    }
}
