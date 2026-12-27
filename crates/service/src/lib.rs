#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{
    DataSource, FeedHealth, MarketData, MarketError, Quote, QuoteBook, SearchHit, backoff_interval,
    clock::{self, SessionState},
};
use panban_protocol::{
    ChartBatch, DaemonSnapshot, DaemonState, DaemonStatus, ErrorCode, Event, EventKind,
    ProtocolError, QuoteBatch, SharedSettings, SourceCapabilities, WatchlistSnapshot,
};
use panban_storage::{Store, WatchlistState};
use panban_watchlist::{Symbol, WatchItem, Watchlist};
use tokio::sync::{Mutex, Notify, broadcast, watch};

const SETTLE_MS: u64 = 3_000;
const IDLE_WAKE_MS: u64 = 600_000;

#[derive(Clone)]
pub struct Provider {
    pub market: Arc<dyn MarketData>,
    pub mock: bool,
}

pub type ProviderFactory =
    Arc<dyn Fn(DataSource) -> Result<Provider, MarketError> + Send + Sync + 'static>;

pub type ServiceError = ProtocolError;

fn provider_error(error: MarketError) -> ProtocolError {
    let code = match error {
        MarketError::RateLimited => ErrorCode::Busy,
        MarketError::Unavailable(_) => ErrorCode::Unavailable,
        _ => ErrorCode::Provider,
    };
    ProtocolError::new(code, error.to_string())
}

fn storage_error(error: panban_storage::StorageError) -> ProtocolError {
    let code = match error {
        panban_storage::StorageError::Conflict => ErrorCode::Conflict,
        panban_storage::StorageError::UnsupportedVersion(_) => ErrorCode::Unsupported,
        _ => ErrorCode::Storage,
    };
    ProtocolError::new(code, error.to_string())
}

fn watchlist_error(error: panban_watchlist::WatchlistError) -> ProtocolError {
    ProtocolError::new(ErrorCode::Storage, error.to_string())
}

pub struct QuoteSubscription {
    pub id: String,
    pub initial: DaemonSnapshot,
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

#[derive(Clone)]
struct SharedStore {
    inner: Arc<std::sync::Mutex<Store>>,
}

impl SharedStore {
    fn new(store: Store) -> Self {
        Self {
            inner: Arc::new(std::sync::Mutex::new(store)),
        }
    }

    async fn run<T>(
        &self,
        operation: impl FnOnce(&mut Store) -> Result<T, panban_storage::StorageError> + Send + 'static,
    ) -> Result<T, ServiceError>
    where
        T: Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = inner
                .lock()
                .map_err(|_| ServiceError::new(ErrorCode::Storage, "本地数据库锁不可用"))?;
            operation(&mut store).map_err(storage_error)
        })
        .await
        .map_err(|error| {
            ServiceError::new(ErrorCode::Storage, format!("本地数据库任务失败：{error}"))
        })?
    }
}

pub struct Service {
    store: SharedStore,
    provider_factory: ProviderFactory,
    providers: HashMap<DataSource, Provider>,
    source: DataSource,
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
    /// Wakes the session loop whenever the set of subscriptions or shared
    /// settings may have changed. `notify_one` is deliberate: unlike
    /// `notify_waiters`, it stores a permit when the loop is between computing
    /// its plan and awaiting (or is awaiting a provider fetch), so a
    /// subscription added in that window cannot be lost to an idle sleep.
    changed: Arc<Notify>,
    shutdown: watch::Sender<bool>,
}

impl ServiceHandle {
    pub fn open(
        database_path: impl AsRef<std::path::Path>,
        provider_factory: ProviderFactory,
    ) -> Result<Self, ServiceError> {
        let mut store = Store::open(database_path).map_err(storage_error)?;
        let cutoff = clock::now_ms().saturating_sub(30 * 24 * 60 * 60 * 1000);
        if let Err(error) = store.prune_caches(cutoff) {
            tracing::warn!(%error, "failed to prune the quote caches");
        }
        let stored = store.load_settings().map_err(storage_error)?;
        let source = DataSource::parse(&stored.data_source).ok_or_else(|| {
            ServiceError::new(
                ErrorCode::Storage,
                format!("数据库包含未知数据源：{}", stored.data_source),
            )
        })?;
        let provider = provider_factory(source).map_err(provider_error)?;
        let refresh_secs = panban_core::clamp_refresh_secs(stored.refresh_secs);
        let settings_revision = store.settings_revision().map_err(storage_error)?;
        let WatchlistState { revision, items } =
            store.load_watchlist_state().map_err(storage_error)?;
        let watchlist = Watchlist::new(items).map_err(watchlist_error)?;
        let service = Service {
            providers: HashMap::from([(source, provider)]),
            provider_factory,
            store: SharedStore::new(store),
            source,
            refresh_secs,
            settings_revision,
            watchlist,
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
                "其他客户端仍在订阅行情；请先退出它们，再重启并更新",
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

    pub async fn snapshot(&self) -> DaemonSnapshot {
        self.inner.lock().await.daemon_snapshot()
    }

    pub async fn add_watchlist(&self, item: WatchItem) -> Result<WatchlistSnapshot, ServiceError> {
        let mut service = self.inner.lock().await;
        let store = service.store.clone();
        let state = store.run(move |store| store.add_watchlist(&item)).await?;
        service.replace_watchlist(state)?;
        let snapshot = service.watchlist_snapshot();
        service.publish(EventKind::Watchlist(snapshot.clone()));
        drop(service);
        self.changed.notify_one();
        Ok(snapshot)
    }

    pub async fn remove_watchlist(
        &self,
        symbol: &Symbol,
    ) -> Result<WatchlistSnapshot, ServiceError> {
        let mut service = self.inner.lock().await;
        let store = service.store.clone();
        let symbol = symbol.clone();
        let state = store
            .run(move |store| store.remove_watchlist(&symbol))
            .await?;
        service.replace_watchlist(state)?;
        let snapshot = service.watchlist_snapshot();
        service.publish(EventKind::Watchlist(snapshot.clone()));
        drop(service);
        self.changed.notify_one();
        Ok(snapshot)
    }

    pub async fn restore_watchlist(
        &self,
        item: WatchItem,
        position: usize,
    ) -> Result<WatchlistSnapshot, ServiceError> {
        let mut service = self.inner.lock().await;
        let store = service.store.clone();
        let state = store
            .run(move |store| store.restore_watchlist(&item, position))
            .await?;
        service.replace_watchlist(state)?;
        let snapshot = service.watchlist_snapshot();
        service.publish(EventKind::Watchlist(snapshot.clone()));
        drop(service);
        self.changed.notify_one();
        Ok(snapshot)
    }

    pub async fn reorder_watchlist(
        &self,
        symbols: &[Symbol],
        base_revision: u64,
    ) -> Result<WatchlistSnapshot, ServiceError> {
        let mut service = self.inner.lock().await;
        let store = service.store.clone();
        let symbols = symbols.to_vec();
        let state = store
            .run(move |store| store.reorder_watchlist(&symbols, base_revision))
            .await?;
        service.replace_watchlist(state)?;
        let snapshot = service.watchlist_snapshot();
        service.publish(EventKind::Watchlist(snapshot.clone()));
        drop(service);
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
        let quotes = provider.quotes(symbols).await.map_err(provider_error)?;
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
        let initial = service.daemon_snapshot();
        let events = service.events.subscribe();
        drop(service);
        self.changed.notify_one();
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
        self.changed.notify_one();
    }

    /// Uses Eastmoney's suggestion ordering by default, independently of the quote source.
    pub async fn search(
        &self,
        query: &str,
        source: Option<DataSource>,
    ) -> Result<Vec<SearchHit>, ServiceError> {
        let search_source = source.unwrap_or(DataSource::Eastmoney);
        let (_, provider, _) = self.provider_for(Some(search_source)).await?;
        provider.search(query).await.map_err(provider_error)
    }

    pub async fn intraday(
        &self,
        symbol: &Symbol,
        requested_source: Option<DataSource>,
    ) -> Result<ChartBatch<IntradayData>, ServiceError> {
        let (source, provider, mock) = self.provider_for(requested_source).await?;
        match provider.intraday(symbol).await {
            Ok(data) => {
                let data = data
                    .normalize()
                    .map_err(|error| ServiceError::new(ErrorCode::Provider, error.to_string()))?;
                let fetched_at = clock::now_ms();
                let mut warning = None;
                if !mock {
                    let cached = data.clone();
                    let result = self
                        .store()
                        .await
                        .run(move |store| store.save_intraday(source, &cached, fetched_at))
                        .await;
                    if let Err(error) = result {
                        tracing::warn!(%error, %symbol, "failed to cache intraday data");
                        warning = Some(format!("实时数据已更新，但缓存写入失败：{error}"));
                    }
                }
                Ok(ChartBatch {
                    data,
                    source,
                    fetched_at,
                    cached: false,
                    stale: false,
                    warning,
                })
            }
            Err(error) => {
                let cache_symbol = symbol.clone();
                let now = clock::now_ms();
                let cached = self
                    .store()
                    .await
                    .run(move |store| store.load_intraday(source, &cache_symbol, 60_000, now))
                    .await;
                match cached {
                    Ok(Some(cached)) => {
                        let warning = format!("实时分时获取失败，当前显示缓存：{error}");
                        tracing::warn!(%error, %symbol, "using cached intraday data");
                        Ok(ChartBatch {
                            data: cached.data,
                            source,
                            fetched_at: cached.fetched_at,
                            cached: true,
                            stale: true,
                            warning: Some(warning),
                        })
                    }
                    Ok(None) => Err(provider_error(error)),
                    Err(cache_error) => {
                        tracing::warn!(%cache_error, %symbol, "failed to read intraday cache");
                        Err(provider_error(error))
                    }
                }
            }
        }
    }

    pub async fn kline(
        &self,
        symbol: &Symbol,
        limit: usize,
        adjustment: Adjustment,
        requested_source: Option<DataSource>,
    ) -> Result<ChartBatch<KlineData>, ServiceError> {
        let (source, provider, mock) = self.provider_for(requested_source).await?;
        if !provider.capabilities().adjustments.contains(&adjustment) {
            return Err(ServiceError::new(
                ErrorCode::Unsupported,
                format!("{} 不支持{}", source.label(), adjustment.label()),
            ));
        }
        match provider.kline(symbol, limit, adjustment).await {
            Ok(data) => {
                let data = data
                    .normalize()
                    .map_err(|error| ServiceError::new(ErrorCode::Provider, error.to_string()))?;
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
                let fetched_at = clock::now_ms();
                let mut warning = None;
                if !mock {
                    let cached = data.clone();
                    let result = self
                        .store()
                        .await
                        .run(move |store| store.save_kline(source, &cached, adjustment, fetched_at))
                        .await;
                    if let Err(error) = result {
                        tracing::warn!(%error, %symbol, "failed to cache daily bars");
                        warning = Some(format!("实时数据已更新，但缓存写入失败：{error}"));
                    }
                }
                Ok(ChartBatch {
                    data: data.keep_latest(limit),
                    source,
                    fetched_at,
                    cached: false,
                    stale: false,
                    warning,
                })
            }
            Err(error) => {
                let cache_symbol = symbol.clone();
                let now = clock::now_ms();
                let cached = self
                    .store()
                    .await
                    .run(move |store| {
                        store.load_kline(source, &cache_symbol, adjustment, 6 * 3600 * 1000, now)
                    })
                    .await;
                match cached {
                    Ok(Some(cached)) => {
                        let warning = format!("实时日K获取失败，当前显示缓存：{error}");
                        tracing::warn!(%error, %symbol, "using cached daily bars");
                        Ok(ChartBatch {
                            data: cached.data.keep_latest(limit),
                            source,
                            fetched_at: cached.fetched_at,
                            cached: true,
                            stale: true,
                            warning: Some(warning),
                        })
                    }
                    Ok(None) => Err(provider_error(error)),
                    Err(cache_error) => {
                        tracing::warn!(%cache_error, %symbol, "failed to read daily cache");
                        Err(provider_error(error))
                    }
                }
            }
        }
    }

    pub async fn settings(&self) -> SharedSettings {
        let service = self.inner.lock().await;
        service.settings()
    }

    pub async fn set_source(&self, source: DataSource) -> Result<SharedSettings, ServiceError> {
        let mut service = self.inner.lock().await;
        service.get_provider(source)?;
        let refresh_secs = service.refresh_secs;
        let store = service.store.clone();
        service.settings_revision = store
            .run(move |store| store.save_shared_settings(source, refresh_secs))
            .await?;
        service.source = source;
        service.quotes = QuoteBook::default();
        service.quotes_fetched_at = None;
        service.session.last_market_session = None;
        service.session.last_symbols.clear();
        service.health = FeedHealth {
            market_open: clock::is_market_open(clock::now_ms()),
            ..Default::default()
        };
        let settings = service.settings();
        service.publish(EventKind::Settings(settings));
        drop(service);
        self.changed.notify_one();
        Ok(settings)
    }

    pub async fn set_refresh_secs(&self, seconds: u64) -> Result<SharedSettings, ServiceError> {
        let mut service = self.inner.lock().await;
        let seconds = panban_core::clamp_refresh_secs(seconds);
        let source = service.source;
        let store = service.store.clone();
        service.settings_revision = store
            .run(move |store| store.save_shared_settings(source, seconds))
            .await?;
        service.refresh_secs = seconds;
        let settings = service.settings();
        service.publish(EventKind::Settings(settings));
        drop(service);
        self.changed.notify_one();
        Ok(settings)
    }

    pub async fn health(&self) -> FeedHealth {
        self.inner.lock().await.health
    }

    async fn store(&self) -> SharedStore {
        self.inner.lock().await.store.clone()
    }

    async fn provider_for(
        &self,
        requested: Option<DataSource>,
    ) -> Result<(DataSource, Arc<dyn MarketData>, bool), ServiceError> {
        let mut service = self.inner.lock().await;
        let source = requested.unwrap_or(service.source);
        let provider = service.get_provider(source)?;
        Ok((source, provider.market, provider.mock))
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
                        // Live events contain this poll's results. The merged book is
                        // retained for snapshots, but would mask partial responses here.
                        service.apply_quotes(quotes.clone(), fetched_at);
                        let batch = Service::quote_batch(
                            service.source,
                            quotes,
                            fetched_at,
                            false,
                            service.mock_mode(),
                        );
                        service.publish(EventKind::Quotes(batch));
                        let health = service.health;
                        service.publish(EventKind::Health(health));
                    }
                    Ok(_) => {}
                    Err(error) if plan.source == service.source => {
                        service.health.record_failure();
                        let health = service.health;
                        tracing::warn!(error = %error, "shared quote refresh failed");
                        service.publish(EventKind::Health(health));
                    }
                    Err(_) => {}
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
    fn get_provider(&mut self, source: DataSource) -> Result<Provider, ServiceError> {
        if !self.providers.contains_key(&source) {
            let provider = (self.provider_factory)(source).map_err(provider_error)?;
            self.providers.insert(source, provider);
        }
        Ok(self
            .providers
            .get(&source)
            .expect("provider was just registered")
            .clone())
    }

    fn active_provider(&self) -> &Provider {
        self.providers
            .get(&self.source)
            .expect("the active source always has a provider")
    }

    fn mock_mode(&self) -> bool {
        self.active_provider().mock
    }

    fn settings(&self) -> SharedSettings {
        SharedSettings {
            source: self.source,
            refresh_secs: self.refresh_secs,
            revision: self.settings_revision,
        }
    }

    fn watchlist_snapshot(&self) -> WatchlistSnapshot {
        WatchlistSnapshot {
            revision: self.watchlist_revision,
            items: self.watchlist.items().to_vec(),
        }
    }

    fn daemon_snapshot(&self) -> DaemonSnapshot {
        DaemonSnapshot {
            instance_id: self.instance_id.clone(),
            sequence: self.sequence,
            watchlist: self.watchlist_snapshot(),
            settings: self.settings(),
            capabilities: SourceCapabilities {
                adjustments: self
                    .active_provider()
                    .market
                    .capabilities()
                    .adjustments
                    .to_vec(),
            },
            quotes: self.quote_snapshot(),
            health: self.health,
        }
    }

    fn replace_watchlist(&mut self, state: WatchlistState) -> Result<(), ServiceError> {
        self.watchlist = Watchlist::new(state.items).map_err(watchlist_error)?;
        self.watchlist_revision = state.revision;
        Ok(())
    }

    fn quote_batch(
        source: DataSource,
        quotes: Vec<Quote>,
        fetched_at: i64,
        cached: bool,
        mock: bool,
    ) -> QuoteBatch {
        let newest = quotes.iter().max_by_key(|quote| quote.updated_at);
        let as_of = newest.map(|quote| quote.updated_at);
        let stale = newest.is_some_and(|quote| quote.delayed_at(fetched_at));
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
            self.mock_mode(),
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
            self.mock_mode(),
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
        let wait = if trading {
            backoff_interval(chosen, failures)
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
            provider: self.active_provider().market.clone(),
            source: self.source,
            symbols,
            market_session,
            should_fetch,
            wait,
        })
    }

    fn publish(&mut self, kind: EventKind) {
        self.sequence = self.sequence.saturating_add(1);
        let event = Event {
            instance_id: self.instance_id.clone(),
            sequence: self.sequence,
            subscription_id: String::new(),
            kind,
        };
        let _ = self.events.send(event);
    }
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

    struct FailingCharts {
        mock: MockMarketData,
    }

    impl MarketData for FailingCharts {
        fn search<'a>(&'a self, query: &'a str) -> panban_core::MarketFuture<'a, Vec<SearchHit>> {
            self.mock.search(query)
        }

        fn quotes<'a>(
            &'a self,
            symbols: &'a [Symbol],
        ) -> panban_core::MarketFuture<'a, Vec<Quote>> {
            self.mock.quotes(symbols)
        }

        fn intraday<'a>(
            &'a self,
            _symbol: &'a Symbol,
        ) -> panban_core::MarketFuture<'a, IntradayData> {
            Box::pin(async { Err(MarketError::Unavailable("chart feed offline".into())) })
        }

        fn kline<'a>(
            &'a self,
            _symbol: &'a Symbol,
            _limit: usize,
            _adjustment: Adjustment,
        ) -> panban_core::MarketFuture<'a, KlineData> {
            Box::pin(async { Err(MarketError::Unavailable("chart feed offline".into())) })
        }
    }

    fn failing_charts_factory() -> ProviderFactory {
        Arc::new(|_| {
            Ok(Provider {
                market: Arc::new(FailingCharts {
                    mock: MockMarketData::new(),
                }),
                mock: false,
            })
        })
    }

    fn service() -> (tempfile::TempDir, ServiceHandle) {
        let directory = tempfile::tempdir().unwrap();
        let service =
            ServiceHandle::open(directory.path().join("panban.sqlite3"), mock_factory()).unwrap();
        (directory, service)
    }

    #[tokio::test]
    async fn sqlite_work_uses_the_blocking_pool() {
        let directory = tempfile::tempdir().unwrap();
        let store = SharedStore::new(Store::open(directory.path().join("test.sqlite3")).unwrap());
        let caller = std::thread::current().id();
        let (version, worker) = store
            .run(|store| {
                let version = store.schema_version()?;
                Ok((version, std::thread::current().id()))
            })
            .await
            .unwrap();
        assert_eq!(version, panban_storage::CURRENT_SCHEMA_VERSION);
        assert_ne!(caller, worker);
    }

    #[tokio::test]
    async fn watchlist_writes_are_idempotent_and_revisioned() {
        let (_directory, service) = service();
        let initial = service.watchlist().await;
        assert!(initial.items.is_empty());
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
    async fn snapshots_and_events_describe_the_same_revision() {
        let (_directory, service) = service();
        let subscription = service
            .subscribe_quotes(Vec::new(), None, 3_000)
            .await
            .unwrap();
        let initial = subscription.initial;
        let mut events = subscription.events;
        let added = service
            .add_watchlist(WatchItem::new(
                Symbol::new("600519", Market::Shanghai),
                "贵州茅台",
                1,
            ))
            .await
            .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.instance_id, initial.instance_id);
        assert!(event.sequence > initial.sequence);
        match event.kind {
            EventKind::Watchlist(snapshot) => assert_eq!(snapshot, added),
            other => panic!("unexpected event: {other:?}"),
        }
        let snapshot = service.snapshot().await;
        assert_eq!(snapshot.watchlist, added);
        assert!(
            snapshot
                .capabilities
                .adjustments
                .contains(&Adjustment::Forward)
        );
        assert_eq!(snapshot.sequence, event.sequence);
        service.stop();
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
    async fn providers_are_reused_across_search_queries_and_source_changes() {
        let directory = tempfile::tempdir().unwrap();
        let sources = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = sources.clone();
        let factory: ProviderFactory = Arc::new(move |source| {
            recorded.lock().unwrap().push(source);
            Ok(Provider {
                market: Arc::new(MockMarketData::new()),
                mock: true,
            })
        });
        let service =
            ServiceHandle::open(directory.path().join("panban.sqlite3"), factory).unwrap();

        service.search("茅台", None).await.unwrap();
        service.search("茅台", None).await.unwrap();
        service
            .search("平安", Some(DataSource::Eastmoney))
            .await
            .unwrap();
        service
            .quotes(
                &[Symbol::new("600519", Market::Shanghai)],
                Some(DataSource::Eastmoney),
                None,
                true,
            )
            .await
            .unwrap();
        service.set_source(DataSource::Eastmoney).await.unwrap();
        service.set_source(DataSource::Sina).await.unwrap();

        assert_eq!(
            sources.lock().unwrap().as_slice(),
            [DataSource::Sina, DataSource::Eastmoney]
        );
    }

    #[tokio::test]
    async fn cached_chart_fallback_is_explicit() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("panban.sqlite3");
        let symbol = Symbol::new("600519", Market::Shanghai);
        let mock = MockMarketData::new();
        let intraday = mock.intraday(&symbol).await.unwrap();
        let kline = mock.kline(&symbol, 20, Adjustment::None).await.unwrap();
        let now = clock::now_ms();
        let mut store = Store::open(&database).unwrap();
        store
            .save_intraday(DataSource::Sina, &intraday, now)
            .unwrap();
        store
            .save_kline(DataSource::Sina, &kline, Adjustment::None, now)
            .unwrap();
        drop(store);

        let service = ServiceHandle::open(&database, failing_charts_factory()).unwrap();
        let cached = service.intraday(&symbol, None).await.unwrap();
        assert!(cached.cached);
        assert!(cached.stale);
        assert!(cached.warning.is_some());
        assert_eq!(cached.source, DataSource::Sina);
        assert!(!cached.data.points.is_empty());

        let cached = service
            .kline(&symbol, 20, Adjustment::None, None)
            .await
            .unwrap();
        assert!(cached.cached);
        assert!(cached.stale);
        assert!(cached.warning.is_some());
        assert!(!cached.data.bars.is_empty());
        service.stop();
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
    async fn a_live_poll_never_relabels_an_older_cached_quote_as_fresh() {
        let (_directory, service) = service();
        let old = Symbol::new("600519", Market::Shanghai);
        let current = Symbol::new("000001", Market::Shenzhen);
        let previous = service
            .quotes(std::slice::from_ref(&old), None, None, true)
            .await
            .unwrap();
        assert_eq!(previous.quotes.len(), 1);
        let mut stream = service
            .subscribe_quotes(vec![current.clone()], None, 3_000)
            .await
            .unwrap();
        assert!(stream.initial.quotes.cached);
        assert_eq!(stream.initial.quotes.quotes[0].symbol, old);
        service.start_session();
        let event = tokio::time::timeout(Duration::from_secs(2), stream.events.recv())
            .await
            .unwrap()
            .unwrap();
        let EventKind::Quotes(batch) = event.kind else {
            panic!("expected poll results")
        };
        assert!(!batch.cached);
        assert_eq!(batch.quotes.len(), 1);
        assert_eq!(batch.quotes[0].symbol, current);
        let cache = service.snapshot().await.quotes;
        assert!(cache.cached);
        assert!(cache.quotes.iter().any(|q| q.symbol == old));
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

    /// A provider whose `quotes` call waits on a gate, so a test can add a
    /// subscription while the session loop is already awaiting the fetch.
    struct GatedQuotes {
        mock: MockMarketData,
        gate: Arc<tokio::sync::Semaphore>,
        entered: Arc<Notify>,
        fail: bool,
    }

    impl MarketData for GatedQuotes {
        fn search<'a>(&'a self, query: &'a str) -> panban_core::MarketFuture<'a, Vec<SearchHit>> {
            self.mock.search(query)
        }

        fn quotes<'a>(
            &'a self,
            symbols: &'a [Symbol],
        ) -> panban_core::MarketFuture<'a, Vec<Quote>> {
            let gate = self.gate.clone();
            let entered = self.entered.clone();
            Box::pin(async move {
                entered.notify_one();
                let _permit = gate.acquire().await.expect("quote gate is open");
                if self.fail {
                    Err(MarketError::Unavailable("old source failed".into()))
                } else {
                    self.mock.quotes(symbols).await
                }
            })
        }

        fn intraday<'a>(
            &'a self,
            symbol: &'a Symbol,
        ) -> panban_core::MarketFuture<'a, IntradayData> {
            self.mock.intraday(symbol)
        }

        fn kline<'a>(
            &'a self,
            symbol: &'a Symbol,
            limit: usize,
            adjustment: Adjustment,
        ) -> panban_core::MarketFuture<'a, KlineData> {
            self.mock.kline(symbol, limit, adjustment)
        }
    }

    #[tokio::test]
    async fn a_failure_from_the_previous_source_does_not_poison_the_new_source() {
        let directory = tempfile::tempdir().unwrap();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let entered = Arc::new(Notify::new());
        let factory: ProviderFactory = {
            let gate = gate.clone();
            let entered = entered.clone();
            Arc::new(move |source| {
                let market: Arc<dyn MarketData> = match source {
                    DataSource::Sina => Arc::new(GatedQuotes {
                        mock: MockMarketData::new(),
                        gate: gate.clone(),
                        entered: entered.clone(),
                        fail: true,
                    }),
                    DataSource::Eastmoney => Arc::new(MockMarketData::new()),
                };
                Ok(Provider { market, mock: true })
            })
        };
        let service =
            ServiceHandle::open(directory.path().join("panban.sqlite3"), factory).unwrap();
        let mut subscription = service
            .subscribe_quotes(vec![Symbol::new("600519", Market::Shanghai)], None, 120_000)
            .await
            .unwrap();
        service.start_session();
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("the old source should start fetching");

        service.set_source(DataSource::Eastmoney).await.unwrap();
        gate.add_permits(1);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = subscription.events.recv().await.unwrap();
                match event.kind {
                    EventKind::Health(health) => {
                        assert_eq!(health.consecutive_failures, 0);
                    }
                    EventKind::Quotes(batch) if batch.source == DataSource::Eastmoney => break,
                    _ => {}
                }
            }
        })
        .await
        .expect("the new source should publish quotes");
        service.stop();
    }

    #[tokio::test]
    async fn a_subscription_added_during_a_fetch_is_not_lost() {
        let directory = tempfile::tempdir().unwrap();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let entered = Arc::new(Notify::new());
        let factory: ProviderFactory = {
            let gate = gate.clone();
            let entered = entered.clone();
            Arc::new(move |_| {
                Ok(Provider {
                    market: Arc::new(GatedQuotes {
                        mock: MockMarketData::new(),
                        gate: gate.clone(),
                        entered: entered.clone(),
                        fail: false,
                    }),
                    mock: true,
                })
            })
        };
        let service =
            ServiceHandle::open(directory.path().join("panban.sqlite3"), factory).unwrap();
        service.start_session();

        let first = Symbol::new("600519", Market::Shanghai);
        let second = Symbol::new("000001", Market::Shenzhen);
        let _first_subscription = service
            .subscribe_quotes(vec![first], None, 120_000)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("the first quote fetch should start");

        // The session loop is awaiting the provider, so nothing is awaiting
        // `changed` right now. Adding a subscription here raises one wake-up
        // while the loop is busy: `notify_waiters` would drop it and the loop
        // would then sleep for the plan's interval (120s here, or the idle
        // wait) before noticing the new symbol. `notify_one` keeps a permit
        // for the next `changed.notified()`.
        let _second_subscription = service
            .subscribe_quotes(vec![second], None, 120_000)
            .await
            .unwrap();
        gate.add_permits(64);

        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("a subscription added mid-fetch must wake the session loop");

        service.stop();
    }
}
