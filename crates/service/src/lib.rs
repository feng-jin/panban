#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{
    DataSource, FeedHealth, FeedStatus, MarketData, MarketError, Quote, QuoteBook, SearchHit,
    clock::{self, SessionState},
};
use panban_ipc::Profile;
use panban_protocol::{
    DaemonState, DaemonStatus, ErrorCode, Event, EventKind, ProtocolError, QuoteBatch,
    SharedSettings, WatchlistSnapshot,
};
use panban_storage::{Store, WatchlistState};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tokio::sync::{Mutex, Notify, broadcast, watch};

pub const DEFAULT_REFRESH_SECS: u64 = 3;
const MAX_BACKOFF_SECS: u64 = 300;
const SETTLE_MS: u64 = 3_000;
const IDLE_WAKE_MS: u64 = 600_000;

pub struct Provider {
    pub market: Arc<dyn MarketData>,
    pub mock: bool,
}

pub type ProviderFactory =
    Arc<dyn Fn(DataSource) -> Result<Provider, MarketError> + Send + Sync + 'static>;

#[derive(Debug)]
pub struct ServiceError {
    pub code: ErrorCode,
    pub message: String,
}

impl ServiceError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn provider(error: MarketError) -> Self {
        let code = match error {
            MarketError::RateLimited => ErrorCode::Busy,
            MarketError::Unavailable(_) => ErrorCode::Unavailable,
            _ => ErrorCode::Provider,
        };
        Self::new(code, error.to_string())
    }
}

impl From<panban_storage::StorageError> for ServiceError {
    fn from(error: panban_storage::StorageError) -> Self {
        let code = match error {
            panban_storage::StorageError::Conflict => ErrorCode::Conflict,
            panban_storage::StorageError::UnsupportedVersion(_) => ErrorCode::Unsupported,
            _ => ErrorCode::Storage,
        };
        Self::new(code, error.to_string())
    }
}

impl From<ServiceError> for ProtocolError {
    fn from(error: ServiceError) -> Self {
        Self::new(error.code, error.message)
    }
}

pub struct QuoteSubscription {
    pub id: String,
    pub initial: QuoteBatch,
    pub events: broadcast::Receiver<Event>,
}

#[derive(Clone)]
struct Subscription {
    symbols: HashSet<Symbol>,
    interval: Duration,
}

struct Session {
    subscriptions: HashMap<String, Subscription>,
    last_market_session: Option<SessionState>,
    last_symbols: Vec<Symbol>,
}

pub struct Service {
    store: Store,
    provider_factory: ProviderFactory,
    provider: Arc<dyn MarketData>,
    source: DataSource,
    mock_mode: bool,
    refresh_secs: u64,
    settings_revision: u64,
    watchlist: Watchlist,
    watchlist_revision: u64,
    quotes: QuoteBook,
    quotes_fetched_at: Option<i64>,
    health: FeedHealth,
    session: Session,
    instance_id: String,
    sequence: u64,
    events: broadcast::Sender<Event>,
}

#[derive(Clone)]
pub struct ServiceHandle {
    inner: Arc<Mutex<Service>>,
    changed: Arc<Notify>,
    shutdown: watch::Sender<bool>,
}

impl ServiceHandle {
    pub fn open(
        profile: &Profile,
        provider_factory: ProviderFactory,
    ) -> Result<Self, ServiceError> {
        let store = Store::open(profile.database_path())?;
        let stored = store.load_settings()?;
        let source = DataSource::parse(&stored.data_source).unwrap_or_default();
        let provider = provider_factory(source).map_err(ServiceError::provider)?;
        let settings_revision = store.settings_revision()?;
        let WatchlistState { revision, items } = store.load_watchlist_state()?;
        let mut service = Service {
            provider: provider.market,
            provider_factory,
            store,
            source,
            mock_mode: provider.mock,
            refresh_secs: stored.refresh_secs.clamp(1, 60),
            settings_revision,
            watchlist: Watchlist::new(items),
            watchlist_revision: revision,
            quotes: QuoteBook::default(),
            quotes_fetched_at: None,
            health: FeedHealth {
                market_open: clock::is_market_open(clock::now_ms()),
                ..Default::default()
            },
            session: Session {
                subscriptions: HashMap::new(),
                last_market_session: None,
                last_symbols: Vec::new(),
            },
            instance_id: uuid::Uuid::new_v4().to_string(),
            sequence: 0,
            events: broadcast::channel(64).0,
        };
        if service.watchlist.is_empty() && !stored.profile_initialized {
            let now = clock::now_ms() / 1000;
            for (code, name) in [
                ("600519", "贵州茅台"),
                ("300308", "中际旭创"),
                ("300750", "宁德时代"),
                ("300059", "东方财富"),
            ] {
                let symbol = Symbol::parse(code)
                    .ok_or_else(|| ServiceError::new(ErrorCode::InvalidRequest, code))?;
                let state = service
                    .store
                    .add_watchlist(&WatchItem::new(symbol, name, now))?;
                service.watchlist = Watchlist::new(state.items);
                service.watchlist_revision = state.revision;
            }
            service.persist_settings()?;
        }
        let (shutdown, _) = watch::channel(false);
        Ok(Self {
            inner: Arc::new(Mutex::new(service)),
            changed: Arc::new(Notify::new()),
            shutdown,
        })
    }

    pub fn start_session(&self) {
        let this = self.clone();
        tokio::spawn(async move { this.session_loop().await });
    }

    pub fn stop(&self) {
        self.shutdown.send_replace(true);
    }

    pub async fn stop_if_idle(&self) -> Result<(), ServiceError> {
        let service = self.inner.lock().await;
        if !service.session.subscriptions.is_empty() {
            return Err(ServiceError::new(
                ErrorCode::Busy,
                "其他 CLI/TUI 客户端仍在订阅行情；请先退出它们，再重启并更新",
            ));
        }
        self.shutdown.send_replace(true);
        Ok(())
    }

    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    pub async fn status(&self) -> Result<DaemonStatus, ServiceError> {
        let service = self.inner.lock().await;
        Ok(DaemonStatus {
            instance_id: service.instance_id.clone(),
            daemon_version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: panban_protocol::PROTOCOL_VERSION,
            schema_version: panban_storage::CURRENT_SCHEMA_VERSION,
            state: if *self.shutdown.borrow() {
                DaemonState::Draining
            } else {
                DaemonState::Running
            },
            subscriptions: service.session.subscriptions.len(),
        })
    }

    pub async fn watchlist(&self) -> WatchlistSnapshot {
        self.inner.lock().await.watchlist_snapshot()
    }

    pub async fn add_watchlist(&self, item: WatchItem) -> Result<WatchlistSnapshot, ServiceError> {
        let snapshot = {
            let mut service = self.inner.lock().await;
            let state = service.store.add_watchlist(&item)?;
            service.replace_watchlist(state);
            service.watchlist_snapshot()
        };
        self.publish_watchlist(&snapshot).await;
        self.changed.notify_waiters();
        Ok(snapshot)
    }

    pub async fn remove_watchlist(
        &self,
        symbol: &Symbol,
    ) -> Result<WatchlistSnapshot, ServiceError> {
        let snapshot = {
            let mut service = self.inner.lock().await;
            let state = service.store.remove_watchlist(symbol)?;
            service.replace_watchlist(state);
            service.watchlist_snapshot()
        };
        self.publish_watchlist(&snapshot).await;
        self.changed.notify_waiters();
        Ok(snapshot)
    }

    pub async fn reorder_watchlist(
        &self,
        symbols: &[Symbol],
        base_revision: u64,
    ) -> Result<WatchlistSnapshot, ServiceError> {
        let snapshot = {
            let mut service = self.inner.lock().await;
            let state = service.store.reorder_watchlist(symbols, base_revision)?;
            service.replace_watchlist(state);
            service.watchlist_snapshot()
        };
        self.publish_watchlist(&snapshot).await;
        Ok(snapshot)
    }

    pub async fn quotes(
        &self,
        symbols: &[Symbol],
        requested_source: Option<DataSource>,
        max_age_ms: Option<i64>,
        fresh: bool,
    ) -> Result<QuoteBatch, ServiceError> {
        let now = clock::now_ms();
        let (source, provider, mock) = self.provider_for(requested_source).await?;
        if !fresh && let Some(max_age) = max_age_ms {
            let cached = {
                let service = self.inner.lock().await;
                if source == service.source {
                    service.cached_quotes(symbols, now, max_age)
                } else {
                    None
                }
            };
            if let Some(batch) = cached {
                return Ok(batch);
            }
        }
        let quotes = provider
            .quotes(symbols)
            .await
            .map_err(ServiceError::provider)?;
        let fetched_at = clock::now_ms();
        let mut service = self.inner.lock().await;
        if source == service.source {
            service.apply_quotes(quotes.clone(), fetched_at);
        }
        Ok(Service::quote_batch(
            source, quotes, fetched_at, false, mock,
        ))
    }

    pub async fn subscribe_quotes(
        &self,
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        interval_ms: u64,
    ) -> Result<QuoteSubscription, ServiceError> {
        let mut service = self.inner.lock().await;
        if *self.shutdown.borrow() {
            return Err(ServiceError::new(ErrorCode::Closed, "daemon 正在停止"));
        }
        if source.is_some_and(|source| source != service.source) {
            return Err(ServiceError::new(
                ErrorCode::Unsupported,
                "持续订阅使用当前共享数据源；临时数据源只支持单次查询",
            ));
        }
        let id = uuid::Uuid::new_v4().to_string();
        service.session.subscriptions.insert(
            id.clone(),
            Subscription {
                symbols: symbols.into_iter().collect(),
                interval: Duration::from_millis(interval_ms.max(1_000)),
            },
        );
        tracing::debug!(subscription_id = %id, total = service.session.subscriptions.len(), "subscription added");
        let initial = service.quote_snapshot();
        let events = service.events.subscribe();
        drop(service);
        self.changed.notify_waiters();
        Ok(QuoteSubscription {
            id,
            initial,
            events,
        })
    }

    pub async fn unsubscribe(&self, id: &str) {
        let mut service = self.inner.lock().await;
        service.session.subscriptions.remove(id);
        tracing::debug!(subscription_id = %id, remaining = service.session.subscriptions.len(), "subscription removed");
        drop(service);
        self.changed.notify_waiters();
    }

    pub async fn search(
        &self,
        query: &str,
        source: Option<DataSource>,
    ) -> Result<Vec<SearchHit>, ServiceError> {
        let (_, provider, _) = self.provider_for(source).await?;
        provider.search(query).await.map_err(ServiceError::provider)
    }

    pub async fn intraday(
        &self,
        symbol: &Symbol,
        source: Option<DataSource>,
    ) -> Result<IntradayData, ServiceError> {
        let (source, provider, mock) = self.provider_for(source).await?;
        let cached = {
            let service = self.inner.lock().await;
            service
                .store
                .load_intraday(source, symbol, 60_000, clock::now_ms())?
        };
        match provider.intraday(symbol).await {
            Ok(data) => {
                let data = data.sanitize();
                if !mock {
                    let mut service = self.inner.lock().await;
                    service
                        .store
                        .save_intraday(source, &data, clock::now_ms())?;
                }
                Ok(data)
            }
            Err(error) => match cached {
                Some(data) => Ok(data),
                None => Err(ServiceError::provider(error)),
            },
        }
    }

    pub async fn kline(
        &self,
        symbol: &Symbol,
        limit: usize,
        adjustment: Adjustment,
        source: Option<DataSource>,
    ) -> Result<KlineData, ServiceError> {
        let (source, provider, mock) = self.provider_for(source).await?;
        if !provider.capabilities().adjustments.contains(&adjustment) {
            return Err(ServiceError::new(
                ErrorCode::Unsupported,
                format!("{} 不支持{}", source.label(), adjustment.label()),
            ));
        }
        let cached = {
            let service = self.inner.lock().await;
            service.store.load_kline(
                source,
                symbol,
                adjustment,
                6 * 3600 * 1000,
                clock::now_ms(),
            )?
        };
        match provider.kline(symbol, limit, adjustment).await {
            Ok(data) => {
                let data = data.sanitize();
                if data.adjustment != adjustment {
                    return Err(ServiceError::new(
                        ErrorCode::Provider,
                        format!(
                            "{} 请求{}但返回{}",
                            source.label(),
                            adjustment.label(),
                            data.adjustment.label()
                        ),
                    ));
                }
                if !mock {
                    let mut service = self.inner.lock().await;
                    service
                        .store
                        .save_kline(source, &data, adjustment, clock::now_ms())?;
                }
                Ok(data.keep_latest(limit))
            }
            Err(error) => match cached {
                Some(data) => Ok(data.keep_latest(limit)),
                None => Err(ServiceError::provider(error)),
            },
        }
    }

    pub async fn settings(&self) -> SharedSettings {
        let service = self.inner.lock().await;
        service.settings()
    }

    pub async fn set_source(&self, source: DataSource) -> Result<SharedSettings, ServiceError> {
        let settings = {
            let mut service = self.inner.lock().await;
            let provider =
                service.provider_factory.clone()(source).map_err(ServiceError::provider)?;
            service.provider = provider.market;
            service.mock_mode = provider.mock;
            service.source = source;
            service.quotes = QuoteBook::default();
            service.quotes_fetched_at = None;
            service.session.last_market_session = None;
            service.session.last_symbols.clear();
            service.health = FeedHealth {
                market_open: clock::is_market_open(clock::now_ms()),
                ..Default::default()
            };
            service.persist_settings()?;
            service.settings()
        };
        self.publish_settings(settings).await;
        self.changed.notify_waiters();
        Ok(settings)
    }

    pub async fn set_refresh_secs(&self, seconds: u64) -> Result<SharedSettings, ServiceError> {
        let settings = {
            let mut service = self.inner.lock().await;
            service.refresh_secs = seconds.clamp(1, 60);
            let interval = Duration::from_secs(service.refresh_secs);
            for subscription in service.session.subscriptions.values_mut() {
                subscription.interval = interval;
            }
            service.persist_settings()?;
            service.settings()
        };
        self.publish_settings(settings).await;
        self.changed.notify_waiters();
        Ok(settings)
    }

    pub async fn health(&self) -> FeedHealth {
        self.inner.lock().await.health
    }

    async fn provider_for(
        &self,
        requested: Option<DataSource>,
    ) -> Result<(DataSource, Arc<dyn MarketData>, bool), ServiceError> {
        let service = self.inner.lock().await;
        let source = requested.unwrap_or(service.source);
        if source == service.source {
            return Ok((source, service.provider.clone(), service.mock_mode));
        }
        let provider = (service.provider_factory)(source).map_err(ServiceError::provider)?;
        Ok((source, provider.market, provider.mock))
    }

    async fn publish_watchlist(&self, snapshot: &WatchlistSnapshot) {
        let mut service = self.inner.lock().await;
        service.publish(EventKind::Watchlist(snapshot.clone()), None);
    }

    async fn publish_settings(&self, settings: SharedSettings) {
        let mut service = self.inner.lock().await;
        service.publish(EventKind::Settings(settings), None);
    }

    async fn session_loop(&self) {
        let mut shutdown = self.shutdown.subscribe();
        loop {
            if *shutdown.borrow() {
                break;
            }
            let plan = {
                let mut service = self.inner.lock().await;
                service.session_plan()
            };
            let Some(plan) = plan else {
                tokio::select! {
                    _ = self.changed.notified() => {}
                    _ = shutdown.changed() => {}
                }
                continue;
            };
            if plan.should_fetch {
                let result = plan.provider.quotes(&plan.symbols).await;
                let mut service = self.inner.lock().await;
                if result.is_ok() && plan.source == service.source {
                    service.session.last_market_session = Some(plan.market_session);
                    service.session.last_symbols = plan.symbols.clone();
                }
                match result {
                    Ok(quotes) if plan.source == service.source => {
                        let fetched_at = clock::now_ms();
                        service.apply_quotes(quotes, fetched_at);
                        let batch = service.quote_snapshot();
                        service.publish(EventKind::Quotes(batch), None);
                        let health = service.health;
                        service.publish(EventKind::Health(health), None);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        service.health.record_failure();
                        let health = service.health;
                        tracing::warn!(error = %error, "shared quote refresh failed");
                        service.publish(EventKind::Health(health), None);
                    }
                }
            }
            tokio::select! {
                _ = self.changed.notified() => {}
                _ = shutdown.changed() => {}
                _ = tokio::time::sleep(plan.wait) => {}
            }
        }
    }
}

struct SessionPlan {
    provider: Arc<dyn MarketData>,
    source: DataSource,
    symbols: Vec<Symbol>,
    market_session: SessionState,
    should_fetch: bool,
    wait: Duration,
}

impl Service {
    fn settings(&self) -> SharedSettings {
        SharedSettings {
            source: self.source,
            refresh_secs: self.refresh_secs,
            revision: self.settings_revision,
        }
    }

    fn persist_settings(&mut self) -> Result<(), ServiceError> {
        self.settings_revision =
            self.store
                .save_shared_settings(self.source, self.refresh_secs, true)?;
        Ok(())
    }

    fn watchlist_snapshot(&self) -> WatchlistSnapshot {
        WatchlistSnapshot {
            revision: self.watchlist_revision,
            items: self.watchlist.items().to_vec(),
        }
    }

    fn replace_watchlist(&mut self, state: WatchlistState) {
        self.watchlist = Watchlist::new(state.items);
        self.watchlist_revision = state.revision;
    }

    fn quote_batch(
        source: DataSource,
        quotes: Vec<Quote>,
        fetched_at: i64,
        cached: bool,
        mock: bool,
    ) -> QuoteBatch {
        let as_of = quotes.iter().map(|quote| quote.updated_at).max();
        let stale = as_of.is_some_and(|as_of| {
            clock::is_market_open(fetched_at) && fetched_at.saturating_sub(as_of) > 30_000
        });
        QuoteBatch {
            source,
            quotes,
            as_of,
            fetched_at,
            cached,
            stale,
            mock,
        }
    }

    fn quote_snapshot(&self) -> QuoteBatch {
        Self::quote_batch(
            self.source,
            self.quotes.iter().cloned().collect(),
            self.quotes_fetched_at.unwrap_or(0),
            true,
            self.mock_mode,
        )
    }

    fn cached_quotes(&self, symbols: &[Symbol], now: i64, max_age_ms: i64) -> Option<QuoteBatch> {
        let fetched_at = self.quotes_fetched_at?;
        if now.saturating_sub(fetched_at) > max_age_ms.max(0) {
            return None;
        }
        let quotes = symbols
            .iter()
            .map(|symbol| self.quotes.get(symbol).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some(Self::quote_batch(
            self.source,
            quotes,
            fetched_at,
            true,
            self.mock_mode,
        ))
    }

    fn apply_quotes(&mut self, quotes: Vec<Quote>, fetched_at: i64) {
        for quote in &quotes {
            self.watchlist.update_name(&quote.symbol, &quote.name);
        }
        self.quotes.apply(quotes);
        self.quotes_fetched_at = Some(fetched_at);
        self.health.market_open = clock::is_market_open(fetched_at);
        self.health.record_success(fetched_at);
    }

    fn session_plan(&mut self) -> Option<SessionPlan> {
        self.session_plan_at(clock::now_ms())
    }

    fn session_plan_at(&mut self, now: i64) -> Option<SessionPlan> {
        if self.session.subscriptions.is_empty() {
            return None;
        }
        let symbols: HashSet<Symbol> = self
            .session
            .subscriptions
            .values()
            .flat_map(|subscription| subscription.symbols.iter().cloned())
            .collect();
        let mut symbols: Vec<Symbol> = symbols.into_iter().collect();
        symbols.sort_by_key(|symbol| symbol.secid());
        let chosen = self
            .session
            .subscriptions
            .values()
            .map(|subscription| subscription.interval)
            .min()
            .unwrap_or(Duration::from_secs(self.refresh_secs));
        let market_session = clock::session_state(now);
        let session_changed = self.session.last_market_session != Some(market_session);
        let trading = clock::in_trading_window(now);
        let failures = self.health.consecutive_failures;
        let factor = match failures {
            0..=1 => 1,
            2..=3 => 3,
            _ => 10,
        };
        let wait = if trading {
            (chosen * factor).min(Duration::from_secs(MAX_BACKOFF_SECS))
        } else {
            Duration::from_millis(
                ((clock::next_window_edge(now) - now + SETTLE_MS as i64).max(0) as u64)
                    .min(IDLE_WAKE_MS),
            )
        };
        let symbols_added = symbols
            .iter()
            .any(|symbol| !self.session.last_symbols.contains(symbol));
        let should_fetch = !symbols.is_empty() && (trading || session_changed || symbols_added);
        Some(SessionPlan {
            provider: self.provider.clone(),
            source: self.source,
            symbols,
            market_session,
            should_fetch,
            wait,
        })
    }

    fn publish(&mut self, kind: EventKind, subscription_id: Option<&str>) {
        self.sequence = self.sequence.saturating_add(1);
        let event = Event {
            instance_id: self.instance_id.clone(),
            sequence: self.sequence,
            subscription_id: subscription_id.unwrap_or("").into(),
            kind,
        };
        let _ = self.events.send(event);
    }
}

pub fn feed_status(health: &FeedHealth, now: i64, interval: Duration) -> FeedStatus {
    health.status(now, interval.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_core::mock::MockMarketData;
    use panban_watchlist::Market;

    fn mock_factory() -> ProviderFactory {
        Arc::new(|_| {
            Ok(Provider {
                market: Arc::new(MockMarketData::new()),
                mock: true,
            })
        })
    }

    fn service() -> (tempfile::TempDir, ServiceHandle) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let service = ServiceHandle::open(&profile, mock_factory()).unwrap();
        (directory, service)
    }

    #[tokio::test]
    async fn watchlist_writes_are_idempotent_and_revisioned() {
        let (_directory, service) = service();
        let initial = service.watchlist().await;
        let item = WatchItem::new(Symbol::new("000001", Market::Shenzhen), "平安银行", 1);
        let added = service.add_watchlist(item.clone()).await.unwrap();
        assert!(added.revision > initial.revision);
        let repeated = service.add_watchlist(item).await.unwrap();
        assert_eq!(repeated.revision, added.revision);
        let removed = service
            .remove_watchlist(&Symbol::new("000001", Market::Shenzhen))
            .await
            .unwrap();
        assert!(removed.revision > added.revision);
    }

    #[tokio::test]
    async fn one_shot_quotes_never_turn_mock_off() {
        let (_directory, service) = service();
        let batch = service
            .quotes(
                &[Symbol::new("600519", Market::Shanghai)],
                None,
                None,
                false,
            )
            .await
            .unwrap();
        assert!(batch.mock);
        assert_eq!(batch.quotes.len(), 1);
        assert_eq!(batch.source, DataSource::Sina);
    }

    #[tokio::test]
    async fn one_session_publishes_the_same_snapshot_to_all_subscribers() {
        let (_directory, service) = service();
        service.start_session();
        let first = service
            .subscribe_quotes(vec![Symbol::new("600519", Market::Shanghai)], None, 1_000)
            .await
            .unwrap();
        let second = service
            .subscribe_quotes(vec![Symbol::new("600519", Market::Shanghai)], None, 3_000)
            .await
            .unwrap();
        let mut first_events = first.events;
        let mut second_events = second.events;
        let first_event = tokio::time::timeout(Duration::from_secs(2), first_events.recv()).await;
        let second_event = tokio::time::timeout(Duration::from_secs(2), second_events.recv()).await;
        assert!(first_event.is_ok());
        assert!(second_event.is_ok());
        assert!(!service.inner.lock().await.session.last_symbols.is_empty());
        service.stop();
    }

    #[tokio::test]
    async fn subscriptions_share_the_latest_quote_snapshot() {
        let (_directory, service) = service();
        let first = service
            .subscribe_quotes(vec![Symbol::new("600519", Market::Shanghai)], None, 3_000)
            .await
            .unwrap();
        let second = service
            .subscribe_quotes(vec![Symbol::new("600519", Market::Shanghai)], None, 10_000)
            .await
            .unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(service.status().await.unwrap().subscriptions, 2);
        service.unsubscribe(&first.id).await;
        service.unsubscribe(&second.id).await;
        assert_eq!(service.status().await.unwrap().subscriptions, 0);
    }

    #[tokio::test]
    async fn closed_session_fetches_new_symbols_and_source_changes_once() {
        let (_directory, service) = service();
        let now = 0;
        let first = Symbol::new("600519", Market::Shanghai);
        let added = Symbol::new("000001", Market::Shenzhen);
        let first_subscription = service
            .subscribe_quotes(vec![first.clone()], None, 3_000)
            .await
            .unwrap();

        let mut inner = service.inner.lock().await;
        let plan = inner.session_plan_at(now).unwrap();
        assert!(plan.should_fetch);
        inner.session.last_market_session = Some(plan.market_session);
        inner.session.last_symbols = plan.symbols.clone();
        assert!(!inner.session_plan_at(now).unwrap().should_fetch);
        drop(inner);

        let added_subscription = service
            .subscribe_quotes(vec![added.clone()], None, 3_000)
            .await
            .unwrap();
        let mut inner = service.inner.lock().await;
        let plan = inner.session_plan_at(now).unwrap();
        assert!(plan.should_fetch);
        inner.session.last_market_session = Some(plan.market_session);
        inner.session.last_symbols = plan.symbols.clone();
        assert!(!inner.session_plan_at(now).unwrap().should_fetch);
        drop(inner);

        service.unsubscribe(&added_subscription.id).await;
        let mut inner = service.inner.lock().await;
        assert!(!inner.session_plan_at(now).unwrap().should_fetch);
        drop(inner);

        service.set_source(DataSource::Eastmoney).await.unwrap();
        let mut inner = service.inner.lock().await;
        assert!(inner.session_plan_at(now).unwrap().should_fetch);
        let plan = inner.session_plan_at(now).unwrap();
        inner.session.last_market_session = Some(plan.market_session);
        inner.session.last_symbols = plan.symbols.clone();
        assert!(!inner.session_plan_at(now).unwrap().should_fetch);
        drop(inner);
        service.unsubscribe(&first_subscription.id).await;
    }
}
