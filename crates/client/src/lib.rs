#![forbid(unsafe_code)]

use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

#[cfg(unix)]
use std::process::Stdio;

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{DataSource, FeedHealth, SearchHit};
use panban_ipc::{Connection, Endpoint, Profile};
use panban_protocol::{
    ChartBatch, DaemonSnapshot, DaemonStatus, ErrorCode, Event, EventKind, Operation,
    PROTOCOL_VERSION, ProtocolError, QuoteBatch, Request, Response, ResponseData, SharedSettings,
    WatchlistSnapshot,
};
use panban_watchlist::{Symbol, WatchItem};

pub type ClientError = ProtocolError;

fn unavailable(error: io::Error) -> ClientError {
    ProtocolError::new(
        ErrorCode::Unavailable,
        format!("无法连接本地 daemon：{error}"),
    )
}

/// Whether a client and daemon can exchange the full protocol. Software
/// versions are deliberately not part of this decision: a patch or minor
/// release that keeps the same protocol stays compatible, while optional
/// features are gated by capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonCompatibility {
    Compatible,
    DaemonOlder {
        daemon_protocol: u16,
        client_protocol: u16,
    },
    DaemonNewer {
        daemon_protocol: u16,
        client_protocol: u16,
    },
}

impl DaemonCompatibility {
    pub fn is_compatible(self) -> bool {
        matches!(self, Self::Compatible)
    }
}

pub fn protocol_compatibility(daemon_protocol: u16) -> DaemonCompatibility {
    let client_protocol = PROTOCOL_VERSION;
    if daemon_protocol == client_protocol {
        DaemonCompatibility::Compatible
    } else if daemon_protocol < client_protocol {
        DaemonCompatibility::DaemonOlder {
            daemon_protocol,
            client_protocol,
        }
    } else {
        DaemonCompatibility::DaemonNewer {
            daemon_protocol,
            client_protocol,
        }
    }
}

fn newer_daemon_error(daemon_protocol: u16) -> ClientError {
    ClientError::new(
        ErrorCode::Unsupported,
        format!(
            "本地 daemon 使用 IPC 协议 {daemon_protocol}，当前客户端只支持协议 {PROTOCOL_VERSION}；请升级 PanBan 客户端，daemon 未被停止"
        ),
    )
}

#[derive(Debug, Clone)]
struct CheckedDaemon {
    instance_id: String,
    protocol_version: u16,
}

#[derive(Clone)]
pub struct Client {
    endpoint: Endpoint,
    auto_start: bool,
    next_id: Arc<AtomicU64>,
    /// Last daemon instance whose protocol was checked. Every auto-starting
    /// request probes again, so a daemon replaced between requests can never
    /// inherit an earlier compatibility result.
    checked_daemon: Arc<Mutex<Option<CheckedDaemon>>>,
    timeout: Duration,
    daemon_executable: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
pub struct DaemonUpdatePreparation {
    was_running: bool,
    remove_marker_on_restore: bool,
}

impl Client {
    pub fn new(profile: Profile) -> Self {
        Self {
            endpoint: Endpoint::new(profile),
            auto_start: true,
            next_id: Arc::new(AtomicU64::new(1)),
            checked_daemon: Arc::new(Mutex::new(None)),
            timeout: Duration::from_secs(30),
            daemon_executable: std::env::var_os("PANBAN_DAEMON_PATH").map(PathBuf::from),
        }
    }

    pub fn without_autostart(mut self) -> Self {
        self.auto_start = false;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_daemon_executable(mut self, executable: impl Into<PathBuf>) -> Self {
        self.daemon_executable = Some(executable.into());
        self
    }

    pub fn profile(&self) -> &Profile {
        self.endpoint.profile()
    }

    /// The daemon instance and protocol observed by the most recent probe.
    /// Exposed for diagnostics; compatibility decisions are always re-probed
    /// rather than trusted from this cache.
    pub fn last_checked_daemon(&self) -> Option<(String, u16)> {
        self.checked_daemon
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|daemon| (daemon.instance_id.clone(), daemon.protocol_version))
    }

    pub async fn request(&self, operation: Operation) -> Result<ResponseData, ClientError> {
        self.request_with_policy(operation, self.auto_start).await
    }

    async fn request_with_policy(
        &self,
        operation: Operation,
        auto_start: bool,
    ) -> Result<ResponseData, ClientError> {
        if auto_start {
            self.ensure_daemon_version().await?;
        }
        self.request_unchecked(operation, auto_start).await
    }

    async fn request_unchecked(
        &self,
        operation: Operation,
        auto_start: bool,
    ) -> Result<ResponseData, ClientError> {
        let request_id = self.next_request_id();
        let write = operation.is_write();
        let request = Request::new(request_id.clone(), operation);
        self.send_request(request, request_id, write, auto_start)
            .await
    }

    /// Sends an operation with the daemon's own protocol version. Used only
    /// for the frozen lifecycle operations that let a newer client ask an
    /// older daemon to step aside during a coordinated upgrade.
    async fn request_with_protocol(
        &self,
        protocol_version: u16,
        operation: Operation,
        auto_start: bool,
    ) -> Result<ResponseData, ClientError> {
        let request_id = self.next_request_id();
        let write = operation.is_write();
        let request = Request::with_protocol(protocol_version, request_id.clone(), operation);
        self.send_request(request, request_id, write, auto_start)
            .await
    }

    async fn send_request(
        &self,
        request: Request,
        request_id: String,
        write: bool,
        auto_start: bool,
    ) -> Result<ResponseData, ClientError> {
        // A transport failure before the request reaches the daemon is a
        // definite failure. Only once the request has been handed to the
        // socket may a write have committed without us seeing the response.
        let sent = Arc::new(AtomicBool::new(false));
        let future = self.request_once(request, auto_start, sent.clone());
        let response = match tokio::time::timeout(self.timeout, future).await {
            Err(_) => {
                let error = ClientError::new(ErrorCode::Timeout, "daemon 请求超时");
                return Err(outcome_unknown_if_sent(write, &sent, error));
            }
            Ok(Err(error)) => return Err(outcome_unknown_if_sent(write, &sent, error)),
            Ok(Ok(response)) => response,
        };
        if response.request_id != request_id {
            let error = ClientError::new(
                ErrorCode::InvalidRequest,
                "daemon 返回了不匹配的 request_id",
            );
            return Err(outcome_unknown_if_sent(write, &sent, error));
        }
        // An explicit error from the daemon is a definite answer, even for a
        // write: do not turn it into OutcomeUnknown.
        response.result
    }

    async fn request_once(
        &self,
        request: Request,
        auto_start: bool,
        sent: Arc<AtomicBool>,
    ) -> Result<Response, ClientError> {
        let mut connection = match Connection::connect(&self.endpoint).await {
            Ok(connection) => connection,
            Err(_error) if auto_start => {
                self.spawn_daemon()?;
                self.wait_until_ready()
                    .await
                    .map_err(|wait_error| self.startup_error_or(wait_error))?
            }
            Err(error) => return Err(unavailable(error)),
        };
        sent.store(true, Ordering::Release);
        connection.send(&request).await.map_err(unavailable)?;
        let response = connection
            .receive::<Response>()
            .await
            .map_err(unavailable)?
            .ok_or_else(|| ClientError::new(ErrorCode::Closed, "daemon 在返回结果前关闭了连接"))?;
        Ok(response)
    }

    async fn probe_status(&self) -> Result<ResponseData, ClientError> {
        let request_id = self.next_request_id();
        let request = Request::probe_status(request_id.clone());
        self.send_request(request, request_id, false, false).await
    }

    async fn probe_ping(&self, auto_start: bool) -> Result<ResponseData, ClientError> {
        let request_id = self.next_request_id();
        let request = Request::probe_ping(request_id.clone());
        self.send_request(request, request_id, false, auto_start)
            .await
    }

    fn remember_daemon(&self, status: &DaemonStatus) {
        let mut checked = self
            .checked_daemon
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *checked = Some(CheckedDaemon {
            instance_id: status.instance_id.clone(),
            protocol_version: status.protocol_version,
        });
    }

    fn forget_daemon(&self) {
        let mut checked = self
            .checked_daemon
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *checked = None;
    }

    fn spawn_daemon(&self) -> Result<(), ClientError> {
        if self.profile().stop_marker_path().exists() {
            return Err(ClientError::new(
                ErrorCode::Unavailable,
                "daemon 已手动停止；请执行 panban daemon start",
            ));
        }
        let executable = match &self.daemon_executable {
            Some(executable) => executable.clone(),
            None => std::env::current_exe().map_err(unavailable)?,
        };
        #[cfg(windows)]
        {
            panban_platform::process::spawn_daemon(&executable, self.profile().root())
                .map_err(unavailable)
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let mut command = std::process::Command::new(executable);
            command
                .arg("daemon")
                .arg("run")
                .arg("--profile")
                .arg(self.profile().root())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            command.spawn().map_err(unavailable)?;
            Ok(())
        }
    }

    /// Prefer the daemon's recorded startup failure over the bare "connection
    /// refused" error; that is how a schema mismatch becomes actionable.
    fn startup_error_or(&self, fallback: ClientError) -> ClientError {
        match std::fs::read_to_string(self.endpoint.profile().startup_error_path()) {
            Ok(message) if !message.trim().is_empty() => ClientError::new(
                ErrorCode::Unavailable,
                format!("本地 daemon 启动失败：{}", message.trim()),
            ),
            _ => fallback,
        }
    }

    /// Ensures the running daemon can speak this client's protocol.
    ///
    /// Compatibility is protocol-based, not app-version-based: a daemon from
    /// another PanBan release that speaks the same protocol keeps serving
    /// every request. Optional features are discovered through capabilities.
    /// An older-protocol daemon is replaced while idle; a newer-protocol
    /// daemon is never stopped. The decision is re-probed on every
    /// auto-starting request and recorded against the daemon's `instance_id`,
    /// so a restarted process cannot reuse an earlier result.
    async fn ensure_daemon_version(&self) -> Result<(), ClientError> {
        if !self.auto_start {
            return Ok(());
        }
        let status = match self.probe_status().await {
            Ok(ResponseData::Status(status)) => status,
            Ok(_) => return Ok(()),
            Err(error) if error.code == ErrorCode::Unavailable => {
                // No daemon yet; the caller's request starts the current helper.
                self.forget_daemon();
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        self.remember_daemon(&status);
        match protocol_compatibility(status.protocol_version) {
            DaemonCompatibility::Compatible => Ok(()),
            DaemonCompatibility::DaemonNewer { .. } => {
                Err(newer_daemon_error(status.protocol_version))
            }
            DaemonCompatibility::DaemonOlder { .. } => {
                let previous = status.protocol_version;
                self.stop_for_update().await.map_err(|error| {
                    if error.code == ErrorCode::Busy {
                        ClientError::new(
                            error.code,
                            format!(
                                "本地 daemon 使用较旧的 IPC 协议 {previous}（当前客户端协议 {PROTOCOL_VERSION}），且无法自动升级：{}",
                                error.message
                            ),
                        )
                    } else {
                        error
                    }
                })?;
                // stop_for_update wrote the stop marker. Starting the current
                // helper clears it and pings the new daemon. If startup fails,
                // the next request retries the whole decision.
                self.forget_daemon();
                self.start_daemon_unchecked().await
            }
        }
    }

    async fn wait_until_ready(&self) -> Result<Connection, ClientError> {
        let started = std::time::Instant::now();
        loop {
            match Connection::connect(&self.endpoint).await {
                Ok(connection) => return Ok(connection),
                Err(error) if started.elapsed() >= Duration::from_secs(5) => {
                    return Err(unavailable(error));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }

    fn next_request_id(&self) -> String {
        format!(
            "{}-{}",
            std::process::id(),
            self.next_id.fetch_add(1, Ordering::Relaxed)
        )
    }

    pub async fn status(&self) -> Result<DaemonStatus, ClientError> {
        match self.probe_status().await? {
            ResponseData::Status(status) => Ok(status),
            _ => Err(unexpected_response()),
        }
    }

    /// The compatibility decision for a status returned by the daemon. This
    /// only compares protocol versions; software versions do not participate.
    pub fn compatibility(status: &DaemonStatus) -> DaemonCompatibility {
        protocol_compatibility(status.protocol_version)
    }

    pub async fn capabilities(&self) -> Result<Vec<String>, ClientError> {
        match self.request(Operation::Capabilities).await? {
            ResponseData::Capabilities(capabilities) => Ok(capabilities),
            _ => Err(unexpected_response()),
        }
    }

    /// Feature gate for clients that need an operation introduced after the
    /// protocol was frozen. A compatible daemon that does not advertise the
    /// capability should be upgraded instead of restarting it on a version
    /// mismatch.
    pub async fn supports(&self, capability: &str) -> Result<bool, ClientError> {
        Ok(self
            .capabilities()
            .await?
            .iter()
            .any(|available| available == capability))
    }

    pub async fn snapshot(&self) -> Result<DaemonSnapshot, ClientError> {
        match self.request(Operation::Snapshot).await? {
            ResponseData::Snapshot(snapshot) => Ok(snapshot),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn stop(&self) -> Result<(), ClientError> {
        let status = match self.status().await {
            Ok(status) => status,
            Err(error) if error.code == ErrorCode::Unavailable => {
                self.mark_stopped()?;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if status.protocol_version > PROTOCOL_VERSION {
            return Err(newer_daemon_error(status.protocol_version));
        }
        match self
            .request_with_protocol(status.protocol_version, Operation::Shutdown, false)
            .await
        {
            Ok(ResponseData::Shutdown) => self.mark_stopped(),
            Ok(_) => Err(unexpected_response()),
            // `daemon stop` is idempotent from the user's point of view: a
            // daemon that is already gone still leaves a stop marker so the
            // next read does not silently start it again.
            Err(error) if error.code == ErrorCode::Unavailable => self.mark_stopped(),
            Err(error) => Err(error),
        }
    }

    pub async fn reset_profile(&self) -> Result<(), ClientError> {
        self.mark_stopped()?;
        self.stop().await?;
        self.wait_until_daemon_stopped().await?;
        let profile = self.profile().clone();
        tokio::task::spawn_blocking(move || profile.reset_local_data())
            .await
            .map_err(|error| {
                ClientError::new(ErrorCode::Storage, format!("重置本地数据任务失败：{error}"))
            })?
            .map_err(|error| {
                ClientError::new(ErrorCode::Storage, format!("重置本地数据失败：{error}"))
            })?;
        self.clear_stop_marker()
    }

    pub async fn stop_for_update(&self) -> Result<DaemonUpdatePreparation, ClientError> {
        let marker_existed = self.profile().stop_marker_path().exists();
        self.mark_stopped()?;
        let was_running = match self.stop_existing_daemon_for_update().await {
            Ok(was_running) => was_running,
            Err(error) => return Err(self.rollback_update_marker(marker_existed, error)),
        };
        if was_running && let Err(error) = self.wait_until_daemon_stopped().await {
            return Err(self.rollback_update_marker(marker_existed, error));
        }
        Ok(DaemonUpdatePreparation {
            was_running,
            remove_marker_on_restore: !marker_existed,
        })
    }

    async fn stop_existing_daemon_for_update(&self) -> Result<bool, ClientError> {
        let mut status = match self.status().await {
            Ok(status) => status,
            Err(error) if error.code == ErrorCode::Unavailable => return Ok(false),
            Err(error) => return Err(error),
        };
        if status.protocol_version > PROTOCOL_VERSION {
            return Err(newer_daemon_error(status.protocol_version));
        }
        let started = std::time::Instant::now();
        loop {
            if status.subscriptions == 0 {
                return match self
                    .request_with_protocol(
                        status.protocol_version,
                        Operation::ShutdownIfIdle,
                        false,
                    )
                    .await
                {
                    Ok(ResponseData::Shutdown) => Ok(true),
                    Ok(_) => Err(unexpected_response()),
                    Err(error) if error.code == ErrorCode::Unavailable => Ok(true),
                    Err(error) => Err(error),
                };
            }
            if started.elapsed() >= Duration::from_secs(2) {
                return Err(ClientError::new(
                    ErrorCode::Busy,
                    "其他客户端仍在订阅行情；请先退出它们，再重启并更新",
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            status = match self.status().await {
                Ok(status) => status,
                Err(error) if error.code == ErrorCode::Unavailable => return Ok(true),
                Err(error) => return Err(error),
            };
            if status.protocol_version > PROTOCOL_VERSION {
                return Err(newer_daemon_error(status.protocol_version));
            }
        }
    }

    pub async fn restore_after_update(
        &self,
        preparation: DaemonUpdatePreparation,
    ) -> Result<(), ClientError> {
        if preparation.was_running {
            self.start_daemon().await
        } else if preparation.remove_marker_on_restore {
            self.clear_stop_marker()
        } else {
            Ok(())
        }
    }

    fn rollback_update_marker(&self, marker_existed: bool, error: ClientError) -> ClientError {
        if marker_existed {
            return error;
        }
        match self.clear_stop_marker() {
            Ok(()) => error,
            Err(cleanup) => ClientError::new(
                error.code,
                format!(
                    "{}；清理更新停止标记失败：{}",
                    error.message, cleanup.message
                ),
            ),
        }
    }

    fn mark_stopped(&self) -> Result<(), ClientError> {
        std::fs::write(self.profile().stop_marker_path(), b"stopped\n").map_err(unavailable)
    }

    fn clear_stop_marker(&self) -> Result<(), ClientError> {
        match std::fs::remove_file(self.profile().stop_marker_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(unavailable(error)),
        }
    }

    pub async fn start_daemon(&self) -> Result<(), ClientError> {
        if self.auto_start {
            self.ensure_daemon_version().await?;
        }
        self.start_daemon_unchecked().await
    }

    async fn start_daemon_unchecked(&self) -> Result<(), ClientError> {
        self.clear_stop_marker()?;
        self.probe_ping(true).await.map(|_| ())
    }

    async fn wait_until_daemon_stopped(&self) -> Result<(), ClientError> {
        let started = std::time::Instant::now();
        loop {
            if Connection::connect(&self.endpoint).await.is_err() {
                break;
            }
            if started.elapsed() >= Duration::from_secs(10) {
                return Err(ClientError::new(
                    ErrorCode::Timeout,
                    "旧 daemon 未在重启期限内释放端点",
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        loop {
            match self.profile().acquire_lock() {
                Ok(lock) => {
                    drop(lock);
                    return Ok(());
                }
                Err(_) if started.elapsed() < Duration::from_secs(10) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(error) => return Err(unavailable(error)),
            }
        }
    }

    pub async fn restart_daemon(&self) -> Result<(), ClientError> {
        if self.status().await.is_ok() {
            self.stop().await?;
            self.wait_until_daemon_stopped().await?;
        }
        self.start_daemon().await
    }

    pub async fn watchlist(&self) -> Result<WatchlistSnapshot, ClientError> {
        match self.request(Operation::WatchlistList).await? {
            ResponseData::Watchlist(snapshot) => Ok(snapshot),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn add_watchlist(&self, item: WatchItem) -> Result<WatchlistSnapshot, ClientError> {
        self.write(Operation::WatchlistAdd { item }).await
    }

    pub async fn remove_watchlist(&self, symbol: Symbol) -> Result<WatchlistSnapshot, ClientError> {
        self.write(Operation::WatchlistRemove { symbol }).await
    }

    pub async fn restore_watchlist(
        &self,
        item: WatchItem,
        position: usize,
    ) -> Result<WatchlistSnapshot, ClientError> {
        self.write(Operation::WatchlistRestore { item, position })
            .await
    }

    pub async fn reorder_watchlist(
        &self,
        symbols: Vec<Symbol>,
        base_revision: u64,
    ) -> Result<WatchlistSnapshot, ClientError> {
        self.write(Operation::WatchlistReorder {
            symbols,
            base_revision,
        })
        .await
    }

    async fn write(&self, operation: Operation) -> Result<WatchlistSnapshot, ClientError> {
        match self.request(operation).await? {
            ResponseData::Watchlist(snapshot) => Ok(snapshot),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn quotes(
        &self,
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        max_age_ms: Option<i64>,
        fresh: bool,
    ) -> Result<QuoteBatch, ClientError> {
        match self
            .request(Operation::Quotes {
                symbols,
                source,
                max_age_ms,
                fresh,
            })
            .await?
        {
            ResponseData::Quotes(batch) => Ok(batch),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn search(
        &self,
        query: impl Into<String>,
        source: Option<DataSource>,
    ) -> Result<Vec<SearchHit>, ClientError> {
        match self
            .request(Operation::Search {
                query: query.into(),
                source,
            })
            .await?
        {
            ResponseData::Search(hits) => Ok(hits),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn intraday(
        &self,
        symbol: Symbol,
        source: Option<DataSource>,
    ) -> Result<ChartBatch<IntradayData>, ClientError> {
        match self.request(Operation::Intraday { symbol, source }).await? {
            ResponseData::Intraday(data) => Ok(data),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn kline(
        &self,
        symbol: Symbol,
        limit: usize,
        adjustment: Adjustment,
        source: Option<DataSource>,
    ) -> Result<ChartBatch<KlineData>, ClientError> {
        match self
            .request(Operation::Kline {
                symbol,
                limit,
                adjustment,
                source,
            })
            .await?
        {
            ResponseData::Kline(data) => Ok(data),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn settings(&self) -> Result<SharedSettings, ClientError> {
        match self.request(Operation::SettingsGet).await? {
            ResponseData::Settings(settings) => Ok(settings),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn set_source(&self, source: DataSource) -> Result<SharedSettings, ClientError> {
        match self
            .request(Operation::SettingsSetSource { source })
            .await?
        {
            ResponseData::Settings(settings) => Ok(settings),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn set_refresh_secs(&self, seconds: u64) -> Result<SharedSettings, ClientError> {
        match self
            .request(Operation::SettingsSetRefresh { seconds })
            .await?
        {
            ResponseData::Settings(settings) => Ok(settings),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn health(&self) -> Result<FeedHealth, ClientError> {
        match self.request(Operation::HealthGet).await? {
            ResponseData::Health(health) => Ok(health),
            _ => Err(unexpected_response()),
        }
    }

    pub async fn subscribe_quotes(
        &self,
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        interval_ms: u64,
    ) -> Result<Subscription, ClientError> {
        if self.auto_start {
            self.ensure_daemon_version().await?;
        }
        let mut connection =
            match tokio::time::timeout(self.timeout, Connection::connect(&self.endpoint)).await {
                Ok(Ok(connection)) => connection,
                Ok(Err(_)) if self.auto_start => {
                    self.spawn_daemon()?;
                    self.wait_until_ready()
                        .await
                        .map_err(|error| self.startup_error_or(error))?
                }
                Ok(Err(error)) => return Err(unavailable(error)),
                Err(_) => return Err(subscription_timeout()),
            };
        tokio::time::timeout(
            self.timeout,
            Self::send_subscription(&mut connection, symbols.clone(), source, interval_ms),
        )
        .await
        .map_err(|_| subscription_timeout())??;
        let response = tokio::time::timeout(self.timeout, connection.receive::<Response>())
            .await
            .map_err(|_| subscription_timeout())?
            .map_err(unavailable)?
            .ok_or_else(|| ClientError::new(ErrorCode::Closed, "订阅未建立"))?;
        let ResponseData::Subscribed {
            subscription_id,
            snapshot,
        } = response.result?
        else {
            return Err(unexpected_response());
        };
        Ok(Subscription {
            client: self.clone(),
            connection,
            subscription_id,
            symbols,
            source,
            interval_ms,
            initial: Some(snapshot),
        })
    }

    async fn send_subscription(
        connection: &mut Connection,
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        interval_ms: u64,
    ) -> Result<(), ClientError> {
        let request_id = uuid::Uuid::new_v4().to_string();
        connection
            .send(&Request::new(
                request_id,
                Operation::SubscribeQuotes {
                    symbols,
                    source,
                    interval_ms,
                },
            ))
            .await
            .map_err(unavailable)
    }
}

pub struct Subscription {
    client: Client,
    connection: Connection,
    pub subscription_id: String,
    symbols: Vec<Symbol>,
    source: Option<DataSource>,
    interval_ms: u64,
    initial: Option<DaemonSnapshot>,
}

impl Subscription {
    pub fn initial(&mut self) -> Option<DaemonSnapshot> {
        self.initial.take()
    }

    pub async fn next_event(&mut self) -> Result<Event, ClientError> {
        match self.connection.receive::<Event>().await {
            Ok(Some(event)) => Ok(event),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Err(ClientError::new(
                ErrorCode::InvalidRequest,
                format!("daemon 返回了无效订阅事件：{error}"),
            )),
            Ok(None) | Err(_) => {
                self.reconnect().await?;
                let snapshot = self.initial.as_ref().ok_or_else(unexpected_response)?;
                Ok(Event {
                    instance_id: snapshot.instance_id.clone(),
                    sequence: snapshot.sequence,
                    subscription_id: self.subscription_id.clone(),
                    kind: EventKind::Reset,
                })
            }
        }
    }

    async fn reconnect(&mut self) -> Result<(), ClientError> {
        if self.client.auto_start {
            self.client.ensure_daemon_version().await?;
            self.client.spawn_daemon()?;
        }
        let started = std::time::Instant::now();
        loop {
            let remaining = self
                .client
                .timeout
                .saturating_sub(started.elapsed())
                .max(Duration::from_millis(100));
            match tokio::time::timeout(remaining, Connection::connect(&self.client.endpoint)).await
            {
                Ok(Ok(mut connection)) => {
                    tokio::time::timeout(
                        self.client.timeout,
                        Client::send_subscription(
                            &mut connection,
                            self.symbols.clone(),
                            self.source,
                            self.interval_ms,
                        ),
                    )
                    .await
                    .map_err(|_| subscription_timeout())??;
                    let response =
                        tokio::time::timeout(self.client.timeout, connection.receive::<Response>())
                            .await
                            .map_err(|_| subscription_timeout())?
                            .map_err(unavailable)?
                            .ok_or_else(|| ClientError::new(ErrorCode::Closed, "订阅恢复失败"))?;
                    let ResponseData::Subscribed {
                        subscription_id,
                        snapshot,
                    } = response.result?
                    else {
                        return Err(unexpected_response());
                    };
                    self.connection = connection;
                    self.subscription_id = subscription_id;
                    self.initial = Some(snapshot);
                    return Ok(());
                }
                Ok(Err(error)) if started.elapsed() >= self.client.timeout => {
                    return Err(unavailable(error));
                }
                Ok(Err(_)) | Err(_) if started.elapsed() >= self.client.timeout => {
                    return Err(subscription_timeout());
                }
                Ok(Err(_)) | Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }
}

fn subscription_timeout() -> ClientError {
    ClientError::new(ErrorCode::Timeout, "本地 daemon 订阅握手超时")
}

fn unexpected_response() -> ClientError {
    ClientError::new(ErrorCode::InvalidRequest, "daemon 返回了不匹配的响应")
}

fn outcome_unknown_if_sent(write: bool, sent: &AtomicBool, mut error: ClientError) -> ClientError {
    if write && sent.load(Ordering::Acquire) {
        error.code = ErrorCode::OutcomeUnknown;
        error.message = format!("写入结果未知：{}；请查询最新状态后重试", error.message);
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_core::mock::MockMarketData;
    use panban_ipc::Listener;
    use panban_protocol::{DaemonState, DaemonStatus, PROTOCOL_VERSION};
    use panban_service::{Provider, ProviderFactory};

    fn mock_factory() -> ProviderFactory {
        Arc::new(|_| {
            Ok(Provider {
                market: Arc::new(MockMarketData::new()),
                mock: true,
            })
        })
    }

    fn fake_status_with(
        version: &str,
        protocol_version: u16,
        subscriptions: usize,
    ) -> ResponseData {
        ResponseData::Status(DaemonStatus {
            instance_id: "fake".into(),
            daemon_version: version.into(),
            protocol_version,
            schema_version: 4,
            state: DaemonState::Running,
            subscriptions,
            capabilities: panban_protocol::daemon_capabilities(),
        })
    }

    fn fake_status(version: &str) -> ResponseData {
        fake_status_with(version, PROTOCOL_VERSION, 0)
    }

    #[test]
    fn compatibility_depends_only_on_the_protocol_version() {
        assert_eq!(
            protocol_compatibility(PROTOCOL_VERSION),
            DaemonCompatibility::Compatible
        );
        assert_eq!(
            protocol_compatibility(PROTOCOL_VERSION - 1),
            DaemonCompatibility::DaemonOlder {
                daemon_protocol: PROTOCOL_VERSION - 1,
                client_protocol: PROTOCOL_VERSION,
            }
        );
        assert_eq!(
            protocol_compatibility(PROTOCOL_VERSION + 1),
            DaemonCompatibility::DaemonNewer {
                daemon_protocol: PROTOCOL_VERSION + 1,
                client_protocol: PROTOCOL_VERSION,
            }
        );
        assert!(DaemonCompatibility::Compatible.is_compatible());
        assert!(
            !DaemonCompatibility::DaemonOlder {
                daemon_protocol: 1,
                client_protocol: 2,
            }
            .is_compatible()
        );
    }

    #[tokio::test]
    async fn an_older_protocol_daemon_is_replaced_before_serving_requests() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let marker = profile.stop_marker_path();
        let mut old_listener = Listener::bind(&endpoint).unwrap();
        let server_profile = profile.clone();

        let server = tokio::spawn(async move {
            loop {
                let mut connection = old_listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                match request.operation {
                    Operation::Status => {
                        connection
                            .send(&Response::ok(
                                request.request_id,
                                fake_status_with("0.0.1", PROTOCOL_VERSION - 1, 0),
                            ))
                            .await
                            .unwrap();
                    }
                    Operation::ShutdownIfIdle => {
                        assert_eq!(request.protocol_version, PROTOCOL_VERSION - 1);
                        assert!(request.client_version.is_some());
                        connection
                            .send(&Response::ok(request.request_id, ResponseData::Shutdown))
                            .await
                            .unwrap();
                        break;
                    }
                    other => panic!("unexpected old daemon operation: {other:?}"),
                }
            }
            drop(old_listener);

            // start_daemon clears the stop marker before pinging; bind the
            // replacement after the old endpoint is gone.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while marker.exists() {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "stop marker was not cleared"
                );
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let mut new_listener = Listener::bind(&Endpoint::new(server_profile)).unwrap();
            loop {
                let mut connection = new_listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                let data = match request.operation {
                    Operation::Ping => ResponseData::Pong {
                        instance_id: "new".into(),
                        daemon_version: env!("CARGO_PKG_VERSION").into(),
                        protocol_version: PROTOCOL_VERSION,
                    },
                    Operation::WatchlistList => ResponseData::Watchlist(WatchlistSnapshot {
                        revision: 0,
                        items: Vec::new(),
                    }),
                    other => panic!("unexpected new daemon operation: {other:?}"),
                };
                connection
                    .send(&Response::ok(request.request_id, data))
                    .await
                    .unwrap();
                if matches!(request.operation, Operation::WatchlistList) {
                    break;
                }
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        let snapshot = client.watchlist().await.unwrap();
        assert!(snapshot.items.is_empty());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_newer_daemon_is_left_alone() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let mut listener = Listener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            let mut connection = listener.accept().await.unwrap();
            let request: Request = connection.receive().await.unwrap().unwrap();
            match request.operation {
                Operation::Status => {
                    connection
                        .send(&Response::ok(
                            request.request_id,
                            fake_status_with("99.0.0", PROTOCOL_VERSION + 1, 0),
                        ))
                        .await
                        .unwrap();
                }
                other => panic!("unexpected operation: {other:?}"),
            }
            // The client must close without sending Shutdown/ShutdownIfIdle.
            match tokio::time::timeout(Duration::from_millis(300), connection.receive::<Request>())
                .await
            {
                Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {}
                Ok(Ok(Some(other))) => panic!("newer daemon was asked to stop: {other:?}"),
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        let error = client.watchlist().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert!(error.message.contains("daemon 未被停止"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn the_same_protocol_with_a_different_app_version_does_not_restart_the_daemon() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let mut listener = Listener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            loop {
                let mut connection = listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                let data = match request.operation {
                    Operation::Status => fake_status_with("0.0.1", PROTOCOL_VERSION, 0),
                    Operation::WatchlistList => ResponseData::Watchlist(WatchlistSnapshot {
                        revision: 0,
                        items: Vec::new(),
                    }),
                    other => panic!("compatible daemon was asked to do {other:?}"),
                };
                connection
                    .send(&Response::ok(request.request_id, data))
                    .await
                    .unwrap();
                if matches!(request.operation, Operation::WatchlistList) {
                    break;
                }
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        let snapshot = client.watchlist().await.unwrap();
        assert!(snapshot.items.is_empty());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_busy_older_protocol_daemon_is_not_stopped() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let mut listener = Listener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            loop {
                let mut connection = listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                match request.operation {
                    Operation::Status => {
                        connection
                            .send(&Response::ok(
                                request.request_id,
                                fake_status_with("0.0.1", PROTOCOL_VERSION - 1, 1),
                            ))
                            .await
                            .unwrap();
                    }
                    Operation::ShutdownIfIdle => {
                        panic!("busy older daemon must not be asked to shut down")
                    }
                    other => panic!("unexpected operation: {other:?}"),
                }
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        let error = client.watchlist().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy);
        assert!(error.message.contains("较旧的 IPC 协议"));
        server.abort();
    }

    #[tokio::test]
    async fn compatibility_is_rechecked_after_the_daemon_instance_changes() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let mut listener = Listener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            let mut status_calls = 0;
            loop {
                let mut connection = listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                match request.operation {
                    Operation::Status => {
                        assert_eq!(
                            request.protocol_version,
                            panban_protocol::PROBE_PROTOCOL_VERSION
                        );
                        status_calls += 1;
                        let status = if status_calls == 1 {
                            fake_status_with("0.11.0", PROTOCOL_VERSION, 0)
                        } else {
                            // A new process with an older protocol. The previous
                            // instance was compatible, so only an instance-bound
                            // check notices this change.
                            ResponseData::Status(DaemonStatus {
                                instance_id: "restarted".into(),
                                daemon_version: "0.10.2".into(),
                                protocol_version: PROTOCOL_VERSION - 1,
                                schema_version: 4,
                                state: DaemonState::Running,
                                subscriptions: 0,
                                capabilities: Vec::new(),
                            })
                        };
                        connection
                            .send(&Response::ok(request.request_id, status))
                            .await
                            .unwrap();
                    }
                    Operation::ShutdownIfIdle => {
                        connection
                            .send(&Response::error(
                                request.request_id,
                                ProtocolError::new(ErrorCode::Busy, "keep me busy"),
                            ))
                            .await
                            .unwrap();
                    }
                    other => panic!("unexpected operation: {other:?}"),
                }
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        client.ensure_daemon_version().await.unwrap();
        assert_eq!(client.last_checked_daemon().unwrap().0.as_str(), "fake");
        let error = client.ensure_daemon_version().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy);
        assert_eq!(
            client.last_checked_daemon().unwrap().0.as_str(),
            "restarted"
        );
        server.abort();
    }

    #[tokio::test]
    async fn capabilities_are_available_without_restarting_a_compatible_daemon() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let mut listener = Listener::bind(&endpoint).unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let mut connection = listener.accept().await.unwrap();
                let request: Request = connection.receive().await.unwrap().unwrap();
                let data = match request.operation {
                    Operation::Status => fake_status("0.0.1"),
                    Operation::Capabilities => ResponseData::Capabilities(vec![
                        "watchlist.list".into(),
                        "watchlist.group".into(),
                    ]),
                    other => panic!("unexpected operation: {other:?}"),
                };
                connection
                    .send(&Response::ok(request.request_id, data))
                    .await
                    .unwrap();
            }
        });

        let client = Client::new(profile).with_daemon_executable(std::env::current_exe().unwrap());
        assert!(client.supports("watchlist.group").await.unwrap());
        assert!(!client.supports("quotes.alert").await.unwrap());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_queries_and_stops_an_existing_daemon() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let client = Client::new(profile).without_autostart();
        let mut snapshot = None;
        for _ in 0..50 {
            match client.watchlist().await {
                Ok(value) => {
                    snapshot = Some(value);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        assert!(snapshot.is_some());
        let subscription = client
            .subscribe_quotes(
                vec![Symbol::new("600519", panban_watchlist::Market::Shanghai)],
                None,
                1_000,
            )
            .await
            .unwrap();
        assert_eq!(client.status().await.unwrap().subscriptions, 1);
        drop(subscription);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if client.status().await.unwrap().subscriptions == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        client.stop().await.unwrap();
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn reset_stops_the_daemon_and_recreates_an_empty_profile_on_next_open() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let client = Client::new(profile.clone()).without_autostart();
        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        for _ in 0..50 {
            if client.watchlist().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        client
            .add_watchlist(WatchItem::new(
                Symbol::new("600519", panban_watchlist::Market::Shanghai),
                "贵州茅台",
                1,
            ))
            .await
            .unwrap();
        std::fs::write(profile.desktop_path(), b"desktop").unwrap();

        client.reset_profile().await.unwrap();
        daemon.await.unwrap().unwrap();
        assert!(!profile.database_path().exists());
        assert!(!profile.desktop_path().exists());
        assert!(!profile.stop_marker_path().exists());

        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let mut restored = None;
        for _ in 0..50 {
            if let Ok(snapshot) = client.watchlist().await {
                restored = Some(snapshot);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(restored.expect("reopened profile").items.is_empty());
        client.stop().await.unwrap();
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_update_does_not_stop_another_clients_subscription() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let client = Client::new(profile.clone()).without_autostart();
        let mut subscription = None;
        for _ in 0..50 {
            match client
                .subscribe_quotes(
                    vec![Symbol::new("600519", panban_watchlist::Market::Shanghai)],
                    None,
                    1_000,
                )
                .await
            {
                Ok(value) => {
                    subscription = Some(value);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        let subscription = subscription.expect("daemon subscription");
        let error = client.stop_for_update().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy);
        assert_eq!(client.status().await.unwrap().subscriptions, 1);
        assert!(!profile.stop_marker_path().exists());
        drop(subscription);
        let preparation = client.stop_for_update().await.unwrap();
        assert!(preparation.was_running);
        assert!(preparation.remove_marker_on_restore);
        assert!(profile.stop_marker_path().exists());
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_update_with_no_daemon_blocks_then_restores_auto_start() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let client = Client::new(profile.clone()).without_autostart();
        let preparation = client.stop_for_update().await.unwrap();
        assert!(!preparation.was_running);
        assert!(preparation.remove_marker_on_restore);
        assert!(profile.stop_marker_path().exists());
        client.restore_after_update(preparation).await.unwrap();
        assert!(!profile.stop_marker_path().exists());
    }

    #[tokio::test]
    async fn a_manual_daemon_stop_survives_an_update_failure() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let client = Client::new(profile.clone()).without_autostart();
        client.stop().await.unwrap();
        let preparation = client.stop_for_update().await.unwrap();
        assert!(!preparation.was_running);
        assert!(!preparation.remove_marker_on_restore);
        client.restore_after_update(preparation).await.unwrap();
        assert!(profile.stop_marker_path().exists());
    }

    #[tokio::test]
    async fn a_reconnect_returns_a_full_reset_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let client = Client::new(profile.clone()).without_autostart();
        let mut subscription = None;
        for _ in 0..50 {
            match client
                .subscribe_quotes(
                    vec![Symbol::new("600519", panban_watchlist::Market::Shanghai)],
                    None,
                    1_000,
                )
                .await
            {
                Ok(value) => {
                    subscription = Some(value);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        let mut subscription = subscription.expect("daemon subscription");
        let first_instance = subscription.initial().unwrap().instance_id;
        client.stop().await.unwrap();
        daemon.await.unwrap().unwrap();

        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = subscription.next_event().await.unwrap();
                if matches!(event.kind, EventKind::Reset) {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert!(matches!(event.kind, EventKind::Reset));
        let restored = subscription.initial().expect("restored snapshot");
        assert_ne!(restored.instance_id, first_instance);
        assert_eq!(event.instance_id, restored.instance_id);
        assert_eq!(restored.settings.source, DataSource::Sina);
        assert!(restored.watchlist.items.is_empty());

        client.stop().await.unwrap();
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn status_does_not_auto_start_a_daemon() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let client = Client::new(profile).with_timeout(Duration::from_millis(100));
        assert!(client.status().await.is_err());
    }

    #[tokio::test]
    async fn stopping_an_already_stopped_daemon_still_blocks_auto_start() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let client = Client::new(profile.clone());
        client.stop().await.unwrap();
        assert!(profile.stop_marker_path().exists());
        let error = client.watchlist().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Unavailable);
    }

    #[tokio::test]
    async fn a_write_stopped_before_it_is_sent_is_not_outcome_unknown() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        std::fs::write(profile.stop_marker_path(), b"stopped\n").unwrap();
        let client = Client::new(profile);
        let error = client
            .add_watchlist(WatchItem::new(
                Symbol::new("600519", panban_watchlist::Market::Shanghai),
                "贵州茅台",
                1,
            ))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert!(!error.message.contains("写入结果未知"));
    }

    #[tokio::test]
    async fn an_explicit_daemon_write_error_is_not_outcome_unknown() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let daemon = tokio::spawn(panban_daemon::run(profile.clone(), mock_factory()));
        let client = Client::new(profile).without_autostart();
        for _ in 0..50 {
            if client.watchlist().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let item = WatchItem::new(
            Symbol::new("600519", panban_watchlist::Market::Shanghai),
            "贵州茅台",
            1,
        );
        let added = client.add_watchlist(item.clone()).await.unwrap();
        assert!(added.revision > 0);
        // The reorder is rejected by the daemon with a definite Conflict error;
        // the client must not rewrite it as an unknown write outcome.
        let error = client
            .reorder_watchlist(vec![item.symbol.clone()], 0)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict);
        client.stop().await.unwrap();
        daemon.await.unwrap().unwrap();
    }

    #[test]
    fn only_a_sent_write_can_have_an_unknown_outcome() {
        let unsent = AtomicBool::new(false);
        let error = outcome_unknown_if_sent(
            true,
            &unsent,
            ClientError::new(ErrorCode::Unavailable, "not started"),
        );
        assert_eq!(error.code, ErrorCode::Unavailable);

        let sent = AtomicBool::new(true);
        let error = outcome_unknown_if_sent(
            true,
            &sent,
            ClientError::new(ErrorCode::Timeout, "no reply"),
        );
        assert_eq!(error.code, ErrorCode::OutcomeUnknown);
        assert!(error.message.starts_with("写入结果未知"));

        let read_error =
            outcome_unknown_if_sent(false, &sent, ClientError::new(ErrorCode::Timeout, "read"));
        assert_eq!(read_error.code, ErrorCode::Timeout);
    }
}
