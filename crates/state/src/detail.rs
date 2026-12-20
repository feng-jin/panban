//! The stock detail pane: selected symbol, tab, loaded series and degradation.
//!
//! A response must match both the current generation and the source captured
//! when the request started. Cached or partially failed refreshes keep their
//! data and publish a visible warning.

use gpui_kit::prelude::*;
use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::clock::now_ms;
use panban_watchlist::Symbol;
use tracing::warn;

use crate::PanBanApp;

const KLINE_REFRESH_MS: i64 = 30_000;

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
    pub intraday_warning: Option<String>,
    pub kline_warning: Option<String>,
    pub kline_loaded_at: Option<i64>,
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
            intraday_warning: None,
            kline_warning: None,
            kline_loaded_at: None,
            generation: 0,
        }
    }
}

impl PanBanApp {
    pub fn open_detail(&mut self, symbol: Symbol, cx: &mut Context<Self>) {
        let changed = self.detail.symbol.as_ref() != Some(&symbol);
        self.detail.symbol = Some(symbol);
        if changed {
            self.detail.intraday = LoadState::Idle;
            self.detail.kline = LoadState::Idle;
            self.detail.intraday_warning = None;
            self.detail.kline_warning = None;
            self.detail.kline_loaded_at = None;
        }
        self.load_detail(cx);
        cx.notify();
    }

    pub fn select_detail_tab(&mut self, tab: DetailTab, cx: &mut Context<Self>) {
        if self.detail.tab == tab {
            return;
        }
        self.detail.tab = tab;
        if tab == DetailTab::Kline {
            if matches!(self.detail.kline, LoadState::Idle) {
                self.detail.kline = LoadState::Loading;
            }
            self.load_kline(cx);
        }
        cx.notify();
    }

    fn requested_adjustment(&self) -> Adjustment {
        let requested = self.detail.adjustment;
        if self.source_capabilities.adjustments.contains(&requested) {
            requested
        } else {
            self.source_capabilities
                .adjustments
                .first()
                .copied()
                .unwrap_or(Adjustment::None)
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        self.detail.generation = self.detail.generation.wrapping_add(1);
        let generation = self.detail.generation;
        let source = self.data_source;
        self.detail.intraday = LoadState::Loading;
        self.detail.intraday_warning = None;
        let load_kline = self.detail.tab == DetailTab::Kline;
        if load_kline {
            if matches!(self.detail.kline, LoadState::Idle) {
                self.detail.kline = LoadState::Loading;
            }
            self.detail.kline_warning = None;
        }
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        cx.spawn(async move |this, cx| {
            let intraday = client.intraday(symbol.clone(), Some(source)).await;
            let kline = if load_kline {
                Some(client.kline(symbol, 240, adjustment, Some(source)).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                this.detail.intraday = match intraday {
                    Ok(batch) if batch.source == source => {
                        this.detail.intraday_warning = batch.warning;
                        LoadState::Ready(batch.data)
                    }
                    Ok(_) => {
                        this.detail.intraday_warning = None;
                        LoadState::Failed("daemon 返回了其他数据源的分时数据".into())
                    }
                    Err(error) => {
                        warn!(%error, "failed to load intraday data");
                        this.detail.intraday_warning = None;
                        LoadState::Failed(error.to_string())
                    }
                };
                if let Some(kline) = kline {
                    this.detail.kline = match kline {
                        Ok(batch) if batch.source == source => {
                            this.detail.kline_warning = batch.warning;
                            this.detail.kline_loaded_at = Some(now_ms());
                            LoadState::Ready(batch.data)
                        }
                        Ok(_) => {
                            this.detail.kline_warning = None;
                            LoadState::Failed("daemon 返回了其他数据源的日K数据".into())
                        }
                        Err(error) => {
                            warn!(%error, "failed to load daily bars");
                            this.detail.kline_warning = None;
                            LoadState::Failed(error.to_string())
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
        let source = self.data_source;
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        if !matches!(self.detail.kline, LoadState::Ready(_)) {
            self.detail.kline = LoadState::Loading;
        }
        self.detail.kline_warning = None;
        cx.spawn(async move |this, cx| {
            let result = client.kline(symbol, 240, adjustment, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation || this.data_source != source {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.kline_warning = batch.warning;
                        this.detail.kline = LoadState::Ready(batch.data);
                        this.detail.kline_loaded_at = Some(now_ms());
                    }
                    Ok(_) => {
                        this.detail.kline_warning = Some("daemon 返回了其他数据源的日K数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "failed to refresh daily bars");
                        if let Some(data) = this.detail.kline.ready().cloned() {
                            this.detail.kline_warning = Some(format!("日K刷新失败：{error}"));
                            this.detail.kline = LoadState::Ready(data);
                        } else {
                            this.detail.kline = LoadState::Failed(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn refresh_kline_if_open(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.shell.detail().is_none()
            || self.detail.tab != DetailTab::Kline
            || self.detail.symbol.is_none()
        {
            return;
        }
        if matches!(self.detail.kline, LoadState::Loading | LoadState::Idle) {
            return;
        }
        if !force
            && let Some(loaded_at) = self.detail.kline_loaded_at
            && now_ms().saturating_sub(loaded_at) < KLINE_REFRESH_MS
        {
            return;
        }
        let Some(symbol) = self.detail.symbol.clone() else {
            return;
        };
        let generation = self.detail.generation;
        let source = self.data_source;
        let client = self.client.clone();
        let adjustment = self.requested_adjustment();
        cx.spawn(async move |this, cx| {
            let result = client.kline(symbol, 240, adjustment, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation
                    || this.detail.tab != DetailTab::Kline
                    || this.data_source != source
                {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.kline_warning = batch.warning;
                        this.detail.kline = LoadState::Ready(batch.data);
                        this.detail.kline_loaded_at = Some(now_ms());
                    }
                    Ok(_) => {
                        this.detail.kline_warning = Some("daemon 返回了其他数据源的日K数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "failed to refresh the daily chart");
                        this.detail.kline_warning = Some(format!("日K刷新失败：{error}"));
                    }
                }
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
        let source = self.data_source;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = client.intraday(symbol, Some(source)).await;
            let _ = this.update(cx, |this, cx| {
                if this.detail.generation != generation
                    || this.detail.tab != DetailTab::Intraday
                    || this.data_source != source
                {
                    return;
                }
                match result {
                    Ok(batch) if batch.source == source => {
                        this.detail.intraday_warning = batch.warning;
                        this.detail.intraday = LoadState::Ready(batch.data);
                    }
                    Ok(_) => {
                        this.detail.intraday_warning =
                            Some("daemon 返回了其他数据源的分时数据".into());
                    }
                    Err(error) => {
                        warn!(%error, "background intraday refresh failed");
                        this.detail.intraday_warning = Some(format!("分时刷新失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
