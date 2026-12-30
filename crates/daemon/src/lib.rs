#![forbid(unsafe_code)]

use std::{io, sync::Arc, time::Duration};

use panban_ipc::{Connection, Endpoint, Listener, Profile, ProfileLock};
use panban_protocol::{
    ErrorCode, Event, EventKind, Operation, ProtocolError, Request, Response, ResponseData,
};
use panban_service::{ProviderFactory, ServiceHandle};
use panban_watchlist::Symbol;
use tokio::{sync::Semaphore, sync::watch, task::JoinSet};

/// A client that connects and never sends its first request must not hold a
/// task forever. The same bound applies to a subscriber that stops reading:
/// a full send buffer would otherwise pin the subscription and make an
/// in-app update report "another client is still subscribed" forever.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(30);
const EVENT_SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Local clients are few; this only prevents a runaway process from
/// exhausting the daemon's task list.
const MAX_CONNECTIONS: usize = 64;
/// Released v0.10.2 clients compare `daemon_version` with their own app
/// version before every auto-starting request and try to replace a mismatch.
/// Their probe has no `client_version`, so answer that legacy probe with the
/// version they expect. This keeps a same-protocol v0.10.2 client working;
/// real compatibility still comes from the protocol version, and lifecycle
/// operations from such clients are refused so they cannot downgrade a newer
/// daemon.
const LEGACY_V0_10_2_VERSION: &str = "0.10.2";

pub async fn run(profile: Profile, provider_factory: ProviderFactory) -> io::Result<()> {
    let _lock = profile.acquire_lock()?;
    // The lock is held, so any error file left here is from a previous daemon.
    let _ = std::fs::remove_file(profile.startup_error_path());
    let error_profile = profile.clone();
    let result = run_locked(profile, provider_factory, _lock).await;
    if let Err(error) = &result
        && let Err(write_error) =
            std::fs::write(error_profile.startup_error_path(), format!("{error}\n"))
    {
        tracing::warn!(%write_error, "failed to record daemon startup error");
    }
    result
}

async fn run_locked(
    profile: Profile,
    provider_factory: ProviderFactory,
    _lock: ProfileLock,
) -> io::Result<()> {
    let service = ServiceHandle::open(profile.database_path(), provider_factory)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.message))?;
    let endpoint = Endpoint::new(profile);
    let mut listener = Listener::bind(&endpoint)?;
    let mut shutdown = service.shutdown_receiver();
    let mut tasks = JoinSet::new();
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    service.start_session();
    tracing::info!(root = %endpoint.profile().root().display(), "daemon ready");

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok(connection) => {
                        match slots.clone().try_acquire_owned() {
                            Ok(permit) => {
                                let service = service.clone();
                                let stopping = shutdown.clone();
                                tasks.spawn(async move {
                                    let _permit = permit;
                                    if let Err(error) =
                                        handle_connection(connection, service, stopping).await
                                    {
                                        tracing::debug!(%error, "client connection ended");
                                    }
                                });
                            }
                            Err(_) => {
                                tracing::warn!("too many local client connections; rejecting one");
                            }
                        }
                    }
                    Err(error) => tracing::warn!(%error, "failed to accept local client"),
                }
            }
            result = shutdown.changed() => {
                if result.is_ok() && *shutdown.borrow() {
                    break;
                }
                if result.is_err() {
                    break;
                }
            }
            result = tasks.join_next(), if !tasks.is_empty() => {
                if let Some(Err(error)) = result {
                    tracing::warn!(%error, "client task failed");
                }
            }
        }
    }
    drop(listener);
    service.stop();
    let drain = async {
        while let Some(result) = tasks.join_next().await {
            if let Err(error) = result {
                tracing::warn!(%error, "client task failed during drain");
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(5), drain)
        .await
        .is_err()
    {
        tasks.abort_all();
        tracing::warn!("client drain exceeded five seconds");
    }
    tracing::info!("daemon stopped");
    Ok(())
}

async fn handle_connection(
    mut connection: Connection,
    service: ServiceHandle,
    shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let request: Request =
        match tokio::time::timeout(FIRST_FRAME_TIMEOUT, connection.receive()).await {
            Ok(Ok(Some(request))) => request,
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                tracing::debug!("client sent no request before the first-frame timeout");
                return Ok(());
            }
        };
    let daemon_protocol = panban_protocol::PROTOCOL_VERSION;
    // Status and Ping are the frozen probe: every daemon answers them for any
    // protocol version so a client can discover what it is talking to.
    if !request.is_probe() && request.protocol_version != daemon_protocol {
        let response = Response::error(
            request.request_id,
            ProtocolError::new(
                ErrorCode::ProtocolMismatch,
                format!(
                    "daemon 使用 IPC 协议 {daemon_protocol}，客户端使用协议 {}；请升级客户端后再试",
                    request.protocol_version
                ),
            ),
        );
        return send_with_timeout(connection.send(&response)).await;
    }
    // v0.10.2 and earlier clients compare the app version and try to replace a
    // newer daemon. They cannot send `client_version`; refusing lifecycle
    // operations from such clients is what keeps them from downgrading this
    // daemon. New clients always identify themselves and send lifecycle
    // requests with the daemon's own protocol version.
    if matches!(
        request.operation,
        Operation::Shutdown | Operation::ShutdownIfIdle
    ) && request.client_version.is_none()
    {
        let response = Response::error(
            request.request_id,
            ProtocolError::new(
                ErrorCode::ProtocolMismatch,
                "客户端缺少版本标识，不能停止较新的 daemon；请升级客户端",
            ),
        );
        return send_with_timeout(connection.send(&response)).await;
    }
    let request_id = request.request_id.clone();
    let legacy_client = request.client_version.is_none();
    if *shutdown.borrow() && !matches!(request.operation, Operation::Ping | Operation::Status) {
        return connection
            .send(&Response::error(
                request_id,
                ProtocolError::new(ErrorCode::Closed, "daemon 正在停止"),
            ))
            .await;
    }
    match request.operation {
        Operation::SubscribeQuotes {
            symbols,
            source,
            interval_ms,
        } => {
            match service
                .subscribe_quotes(symbols.clone(), source, interval_ms)
                .await
            {
                Ok(subscription) => {
                    let mut snapshot = subscription.initial;
                    snapshot
                        .quotes
                        .quotes
                        .retain(|quote| symbols.contains(&quote.symbol));
                    let response = Response::ok(
                        request_id,
                        ResponseData::Subscribed {
                            subscription_id: subscription.id.clone(),
                            snapshot,
                        },
                    );
                    let subscription_id = subscription.id.clone();
                    let result = match send_with_timeout(connection.send(&response)).await {
                        Ok(()) => {
                            stream_events(
                                connection,
                                subscription_id.clone(),
                                subscription.events,
                                symbols,
                                shutdown,
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    tracing::debug!(%subscription_id, "subscription stream closed");
                    service.unsubscribe(&subscription_id).await;
                    result?;
                }
                Err(error) => {
                    send_with_timeout(connection.send(&Response::error(request_id, error))).await?;
                }
            }
            Ok(())
        }
        operation => {
            let result = dispatch(operation, service.clone(), legacy_client).await;
            let response = match result {
                Ok(data) => Response::ok(request_id, data),
                Err(error) => Response::error(request_id, error),
            };
            send_with_timeout(connection.send(&response)).await
        }
    }
}

async fn dispatch(
    operation: Operation,
    service: ServiceHandle,
    legacy_client: bool,
) -> Result<ResponseData, ProtocolError> {
    match operation {
        Operation::Ping => {
            let mut status = service.status().await?;
            if legacy_client {
                status.daemon_version = LEGACY_V0_10_2_VERSION.into();
            }
            Ok(ResponseData::Pong {
                instance_id: status.instance_id,
                daemon_version: status.daemon_version,
                protocol_version: status.protocol_version,
            })
        }
        Operation::Status => {
            let mut status = service.status().await?;
            if legacy_client {
                status.daemon_version = LEGACY_V0_10_2_VERSION.into();
            }
            Ok(ResponseData::Status(status))
        }
        Operation::Snapshot => Ok(ResponseData::Snapshot(service.snapshot().await)),
        Operation::Shutdown => {
            service.stop();
            Ok(ResponseData::Shutdown)
        }
        Operation::ShutdownIfIdle => {
            service.stop_if_idle().await?;
            Ok(ResponseData::Shutdown)
        }
        Operation::Capabilities => Ok(ResponseData::Capabilities(
            panban_protocol::daemon_capabilities(),
        )),
        Operation::WatchlistList => Ok(ResponseData::Watchlist(service.watchlist().await)),
        Operation::WatchlistAdd { item } => {
            Ok(ResponseData::Watchlist(service.add_watchlist(item).await?))
        }
        Operation::WatchlistRemove { symbol } => Ok(ResponseData::Watchlist(
            service.remove_watchlist(&symbol).await?,
        )),
        Operation::WatchlistRestore { item, position } => Ok(ResponseData::Watchlist(
            service.restore_watchlist(item, position).await?,
        )),
        Operation::WatchlistReorder {
            symbols,
            base_revision,
        } => Ok(ResponseData::Watchlist(
            service.reorder_watchlist(&symbols, base_revision).await?,
        )),
        Operation::Quotes {
            symbols,
            source,
            max_age_ms,
            fresh,
        } => Ok(ResponseData::Quotes(
            service.quotes(&symbols, source, max_age_ms, fresh).await?,
        )),
        Operation::Search { query, source } => {
            Ok(ResponseData::Search(service.search(&query, source).await?))
        }
        Operation::Intraday { symbol, source } => Ok(ResponseData::Intraday(
            service.intraday(&symbol, source).await?,
        )),
        Operation::Kline {
            symbol,
            limit,
            adjustment,
            source,
        } => Ok(ResponseData::Kline(
            service.kline(&symbol, limit, adjustment, source).await?,
        )),
        Operation::SettingsGet => Ok(ResponseData::Settings(service.settings().await)),
        Operation::SettingsSetSource { source } => {
            Ok(ResponseData::Settings(service.set_source(source).await?))
        }
        Operation::SettingsSetRefresh { seconds } => Ok(ResponseData::Settings(
            service.set_refresh_secs(seconds).await?,
        )),
        Operation::HealthGet => Ok(ResponseData::Health(service.health().await)),
        Operation::SubscribeQuotes { .. } => Err(ProtocolError::new(
            ErrorCode::InvalidRequest,
            "invalid subscription dispatch",
        )),
    }
}

/// Every response and event write is bounded: a client that stops reading
/// must not keep a subscription alive or block the daemon's update drain.
async fn send_with_timeout(
    send: impl std::future::Future<Output = io::Result<()>>,
) -> io::Result<()> {
    tokio::time::timeout(EVENT_SEND_TIMEOUT, send)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "client write timed out"))?
}

async fn stream_events(
    mut connection: Connection,
    subscription_id: String,
    mut events: tokio::sync::broadcast::Receiver<Event>,
    symbols: Vec<Symbol>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    loop {
        tokio::select! {
            result = connection.receive::<serde_json::Value>() => {
                match result {
                    Ok(None) | Err(_) => break,
                    Ok(Some(_)) => break,
                }
            }
            result = events.recv() => {
                match result {
                    Ok(mut event) => {
                        if let EventKind::Quotes(batch) = &mut event.kind {
                            batch.quotes.retain(|quote| symbols.contains(&quote.symbol));
                        }
                        event.subscription_id = subscription_id.clone();
                        match send_with_timeout(connection.send(&event)).await {
                            Ok(()) => {}
                            Err(_) => {
                                tracing::debug!(
                                    %subscription_id,
                                    "subscriber stopped reading; dropping its subscription"
                                );
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(%subscription_id, skipped, "subscription lagged; reconnecting with a full snapshot");
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = shutdown.changed() => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_core::mock::MockMarketData;
    use panban_service::Provider;
    use std::sync::Arc;

    fn mock_factory() -> ProviderFactory {
        Arc::new(|_| {
            Ok(Provider {
                market: Arc::new(MockMarketData::new()),
                mock: true,
            })
        })
    }

    async fn request(endpoint: &Endpoint, operation: Operation) -> Response {
        let mut connection = Connection::connect(endpoint).await.unwrap();
        connection
            .send(&Request::new("test", operation))
            .await
            .unwrap();
        connection.receive().await.unwrap().unwrap()
    }

    async fn send_request(endpoint: &Endpoint, request: Request) -> Response {
        let mut connection = Connection::connect(endpoint).await.unwrap();
        connection.send(&request).await.unwrap();
        connection.receive().await.unwrap().unwrap()
    }

    async fn wait_ready(endpoint: &Endpoint) {
        for _ in 0..50 {
            if let Ok(mut connection) = Connection::connect(endpoint).await {
                connection
                    .send(&Request::new("ready", Operation::Ping))
                    .await
                    .unwrap();
                let response = connection.receive::<Response>().await.unwrap().unwrap();
                assert!(matches!(response.result, Ok(ResponseData::Pong { .. })));
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("daemon did not become ready");
    }

    struct GatedQuotes {
        mock: MockMarketData,
        gate: Arc<tokio::sync::Semaphore>,
        entered: Arc<tokio::sync::Notify>,
    }

    impl panban_core::MarketData for GatedQuotes {
        fn search<'a>(
            &'a self,
            query: &'a str,
        ) -> panban_core::MarketFuture<'a, Vec<panban_core::SearchHit>> {
            self.mock.search(query)
        }

        fn quotes<'a>(
            &'a self,
            symbols: &'a [Symbol],
        ) -> panban_core::MarketFuture<'a, Vec<panban_core::Quote>> {
            let gate = self.gate.clone();
            let entered = self.entered.clone();
            Box::pin(async move {
                entered.notify_one();
                let _permit = gate.acquire().await.expect("quote gate is open");
                self.mock.quotes(symbols).await
            })
        }

        fn intraday<'a>(
            &'a self,
            symbol: &'a Symbol,
        ) -> panban_core::MarketFuture<'a, panban_chart::IntradayData> {
            self.mock.intraday(symbol)
        }

        fn kline<'a>(
            &'a self,
            symbol: &'a Symbol,
            limit: usize,
            adjustment: panban_chart::Adjustment,
        ) -> panban_core::MarketFuture<'a, panban_chart::KlineData> {
            self.mock.kline(symbol, limit, adjustment)
        }
    }

    #[tokio::test]
    async fn an_accepted_request_finishes_during_shutdown_drain() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let factory: ProviderFactory = {
            let gate = gate.clone();
            let entered = entered.clone();
            Arc::new(move |_| {
                Ok(Provider {
                    market: Arc::new(GatedQuotes {
                        mock: MockMarketData::new(),
                        gate: gate.clone(),
                        entered: entered.clone(),
                    }),
                    mock: true,
                })
            })
        };
        let daemon = tokio::spawn(run(profile, factory));
        wait_ready(&endpoint).await;
        let quote_endpoint = endpoint.clone();
        let quote = tokio::spawn(async move {
            request(
                &quote_endpoint,
                Operation::Quotes {
                    symbols: vec![Symbol::new("600519", panban_watchlist::Market::Shanghai)],
                    source: None,
                    max_age_ms: None,
                    fresh: true,
                },
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .expect("quote request should reach the provider");

        let stopped = request(&endpoint, Operation::Shutdown).await;
        assert!(matches!(stopped.result, Ok(ResponseData::Shutdown)));
        gate.add_permits(1);
        let quote = tokio::time::timeout(Duration::from_secs(2), quote)
            .await
            .expect("accepted quote request should drain")
            .unwrap();
        assert!(matches!(quote.result, Ok(ResponseData::Quotes(_))));
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn daemon_serves_real_requests_and_stops() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let daemon = tokio::spawn(run(profile.clone(), mock_factory()));
        wait_ready(&endpoint).await;
        let response = request(&endpoint, Operation::WatchlistList).await;
        assert!(matches!(response.result, Ok(ResponseData::Watchlist(_))));
        let response = request(&endpoint, Operation::Shutdown).await;
        assert!(matches!(response.result, Ok(ResponseData::Shutdown)));
        daemon.await.unwrap().unwrap();
        assert!(profile.acquire_lock().is_ok());
    }

    #[tokio::test]
    async fn status_and_ping_remain_probes_for_other_protocol_versions() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let daemon = tokio::spawn(run(profile.clone(), mock_factory()));
        wait_ready(&endpoint).await;

        for protocol in [
            panban_protocol::PROBE_PROTOCOL_VERSION,
            panban_protocol::PROTOCOL_VERSION + 1,
        ] {
            let response = send_request(
                &endpoint,
                Request::with_protocol(protocol, "probe-status", Operation::Status),
            )
            .await;
            match response.result.unwrap() {
                ResponseData::Status(status) => {
                    assert_eq!(status.protocol_version, panban_protocol::PROTOCOL_VERSION);
                    assert_eq!(status.daemon_version, env!("CARGO_PKG_VERSION"));
                    assert!(!status.capabilities.is_empty());
                }
                other => panic!("unexpected probe response: {other:?}"),
            }
            let response = send_request(
                &endpoint,
                Request::with_protocol(protocol, "probe-ping", Operation::Ping),
            )
            .await;
            assert!(matches!(response.result, Ok(ResponseData::Pong { .. })));
        }

        let response = send_request(
            &endpoint,
            Request::with_protocol(
                panban_protocol::PROTOCOL_VERSION + 1,
                "future-op",
                Operation::WatchlistList,
            ),
        )
        .await;
        assert!(matches!(
            response.result,
            Err(error) if error.code == ErrorCode::ProtocolMismatch
        ));

        request(&endpoint, Operation::Shutdown).await;
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn released_clients_without_client_version_cannot_stop_the_daemon() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let daemon = tokio::spawn(run(profile.clone(), mock_factory()));
        wait_ready(&endpoint).await;

        // v0.10.2 sends protocol_version/request_id/operation and no
        // client_version. It probes Status, then tries ShutdownIfIdle.
        let mut legacy_status = Request::with_protocol(
            panban_protocol::PROBE_PROTOCOL_VERSION,
            "legacy-status",
            Operation::Status,
        );
        legacy_status.client_version = None;
        let status = send_request(&endpoint, legacy_status).await;
        match status.result.unwrap() {
            ResponseData::Status(status) => {
                // The released client compares this string with its own
                // version and skips the replacement path when they match.
                assert_eq!(status.daemon_version, "0.10.2");
            }
            other => panic!("unexpected legacy probe response: {other:?}"),
        }

        // Normal operations from the released same-protocol client still work.
        let mut legacy_list = Request::with_protocol(
            panban_protocol::PROTOCOL_VERSION,
            "legacy-list",
            Operation::WatchlistList,
        );
        legacy_list.client_version = None;
        let response = send_request(&endpoint, legacy_list).await;
        assert!(matches!(response.result, Ok(ResponseData::Watchlist(_))));

        let mut legacy = Request::with_protocol(
            panban_protocol::PROTOCOL_VERSION,
            "legacy-stop",
            Operation::ShutdownIfIdle,
        );
        legacy.client_version = None;
        let response = send_request(&endpoint, legacy).await;
        assert!(matches!(
            response.result,
            Err(error) if error.code == ErrorCode::ProtocolMismatch
        ));
        // The daemon is still alive and serving.
        let response = request(&endpoint, Operation::Status).await;
        assert!(matches!(response.result, Ok(ResponseData::Status(_))));

        request(&endpoint, Operation::Shutdown).await;
        daemon.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_lagged_subscription_closes_so_the_client_reconnects() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile);
        let mut listener = Listener::bind(&endpoint).unwrap();
        let mut client = Connection::connect(&endpoint).await.unwrap();
        let server = listener.accept().await.unwrap();
        let (events, receiver) = tokio::sync::broadcast::channel(1);
        let event = |sequence| Event {
            instance_id: "daemon".into(),
            sequence,
            subscription_id: String::new(),
            kind: EventKind::Health(panban_core::FeedHealth::default()),
        };
        events.send(event(1)).unwrap();
        events.send(event(2)).unwrap();
        let (_shutdown, shutdown_rx) = watch::channel(false);
        let stream = tokio::spawn(stream_events(
            server,
            "subscription".into(),
            receiver,
            Vec::new(),
            shutdown_rx,
        ));

        let received = tokio::time::timeout(Duration::from_secs(1), client.receive::<Event>())
            .await
            .unwrap()
            .unwrap();
        assert!(received.is_none());
        stream.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_second_daemon_cannot_acquire_the_profile() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let _lock = profile.acquire_lock().unwrap();
        assert!(run(profile, mock_factory()).await.is_err());
    }
}
