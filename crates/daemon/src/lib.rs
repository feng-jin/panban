#![forbid(unsafe_code)]

use std::{io, time::Duration};

use panban_ipc::{Connection, Endpoint, Listener, Profile, ProfileLock};
use panban_protocol::{
    ErrorCode, Event, EventKind, Operation, ProtocolError, Request, Response, ResponseData,
};
use panban_service::{ProviderFactory, ServiceHandle};
use panban_watchlist::Symbol;
use tokio::{sync::watch, task::JoinSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationReport {
    pub from: i64,
    pub to: i64,
    pub dry_run: bool,
}

pub fn migrate(profile: &Profile, dry_run: bool) -> io::Result<MigrationReport> {
    let database = profile.database_path();
    if !dry_run {
        let _lock = profile.acquire_lock()?;
        let from = if database.exists() {
            panban_storage::Store::open_readonly(&database)
                .and_then(|store| store.schema_version())
                .map_err(|error| io::Error::other(error.to_string()))?
        } else {
            0
        };
        let store = panban_storage::Store::open(&database)
            .map_err(|error| io::Error::other(error.to_string()))?;
        drop(store);
        return Ok(MigrationReport {
            from,
            to: panban_storage::CURRENT_SCHEMA_VERSION,
            dry_run,
        });
    }
    if !database.exists() {
        return Ok(MigrationReport {
            from: 0,
            to: panban_storage::CURRENT_SCHEMA_VERSION,
            dry_run,
        });
    }
    let source = panban_storage::Store::open_readonly(&database)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let from = source
        .schema_version()
        .map_err(|error| io::Error::other(error.to_string()))?;
    let copy = profile
        .run_dir()
        .join(format!("migration-dry-run-{}.sqlite3", std::process::id()));
    match std::fs::remove_file(&copy) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    source
        .copy_for_migration(&copy)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let migrated =
        panban_storage::Store::open(&copy).map_err(|error| io::Error::other(error.to_string()))?;
    let to = migrated
        .schema_version()
        .map_err(|error| io::Error::other(error.to_string()))?;
    drop(migrated);
    std::fs::remove_file(copy)?;
    Ok(MigrationReport { from, to, dry_run })
}

pub async fn run(profile: Profile, provider_factory: ProviderFactory) -> io::Result<()> {
    let _lock = profile.acquire_lock()?;
    run_locked(profile, provider_factory, _lock).await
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
    service.start_session();
    tracing::info!(root = %endpoint.profile().root().display(), "daemon ready");

    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok(connection) => {
                        let service = service.clone();
                        let stopping = shutdown.clone();
                        tasks.spawn(async move {
                            if let Err(error) = handle_connection(connection, service, stopping).await {
                                tracing::debug!(%error, "client connection ended");
                            }
                        });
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
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let request: Request = match connection.receive().await {
        Ok(Some(request)) => request,
        Ok(None) => return Ok(()),
        Err(error) => return Err(error),
    };
    if request.protocol_version != panban_protocol::PROTOCOL_VERSION {
        let response = Response::error(
            request.request_id,
            ProtocolError::new(
                ErrorCode::ProtocolMismatch,
                format!(
                    "client protocol {}, daemon protocol {}",
                    request.protocol_version,
                    panban_protocol::PROTOCOL_VERSION
                ),
            ),
        );
        return connection.send(&response).await;
    }
    let request_id = request.request_id.clone();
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
                    let result = match connection.send(&response).await {
                        Ok(()) => {
                            stream_events(
                                connection,
                                service.clone(),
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
                    connection
                        .send(&Response::error(request_id, ProtocolError::from(error)))
                        .await?;
                }
            }
            Ok(())
        }
        operation => {
            let result = if matches!(&operation, Operation::Shutdown | Operation::ShutdownIfIdle) {
                dispatch(operation, service.clone()).await
            } else {
                tokio::select! {
                    result = dispatch(operation, service.clone()) => result,
                    _ = shutdown.changed() => Err(ProtocolError::new(ErrorCode::Closed, "daemon 正在停止")),
                }
            };
            let response = match result {
                Ok(data) => Response::ok(request_id, data),
                Err(error) => Response::error(request_id, error),
            };
            connection.send(&response).await
        }
    }
}

async fn dispatch(
    operation: Operation,
    service: ServiceHandle,
) -> Result<ResponseData, ProtocolError> {
    match operation {
        Operation::Ping => {
            let status = service.status().await.map_err(ProtocolError::from)?;
            Ok(ResponseData::Pong {
                instance_id: status.instance_id,
                daemon_version: status.daemon_version,
                protocol_version: status.protocol_version,
            })
        }
        Operation::Status => Ok(ResponseData::Status(
            service.status().await.map_err(ProtocolError::from)?,
        )),
        Operation::Snapshot => Ok(ResponseData::Snapshot(service.snapshot().await)),
        Operation::Shutdown => {
            service.stop();
            Ok(ResponseData::Shutdown)
        }
        Operation::ShutdownIfIdle => {
            service.stop_if_idle().await.map_err(ProtocolError::from)?;
            Ok(ResponseData::Shutdown)
        }
        Operation::Capabilities => Ok(ResponseData::Capabilities(
            [
                "watchlist.list",
                "watchlist.add",
                "watchlist.remove",
                "watchlist.restore",
                "watchlist.reorder",
                "quotes.get",
                "quotes.subscribe",
                "symbols.search",
                "charts.intraday",
                "charts.kline",
                "settings.get",
                "settings.update",
                "health.get",
                "state.snapshot",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        )),
        Operation::WatchlistList => Ok(ResponseData::Watchlist(service.watchlist().await)),
        Operation::WatchlistAdd { item } => Ok(ResponseData::Watchlist(
            service
                .add_watchlist(item)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::WatchlistRemove { symbol } => Ok(ResponseData::Watchlist(
            service
                .remove_watchlist(&symbol)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::WatchlistRestore { item, position } => Ok(ResponseData::Watchlist(
            service
                .restore_watchlist(item, position)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::WatchlistReorder {
            symbols,
            base_revision,
        } => Ok(ResponseData::Watchlist(
            service
                .reorder_watchlist(&symbols, base_revision)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::Quotes {
            symbols,
            source,
            max_age_ms,
            fresh,
        } => Ok(ResponseData::Quotes(
            service
                .quotes(&symbols, source, max_age_ms, fresh)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::Search { query, source } => Ok(ResponseData::Search(
            service
                .search(&query, source)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::Intraday { symbol, source } => Ok(ResponseData::Intraday(
            service
                .intraday(&symbol, source)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::Kline {
            symbol,
            limit,
            adjustment,
            source,
        } => Ok(ResponseData::Kline(
            service
                .kline(&symbol, limit, adjustment, source)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::SettingsGet => Ok(ResponseData::Settings(service.settings().await)),
        Operation::SettingsSetSource { source } => Ok(ResponseData::Settings(
            service
                .set_source(source)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::SettingsSetRefresh { seconds } => Ok(ResponseData::Settings(
            service
                .set_refresh_secs(seconds)
                .await
                .map_err(ProtocolError::from)?,
        )),
        Operation::HealthGet => Ok(ResponseData::Health(service.health().await)),
        Operation::SubscribeQuotes { .. } => Err(ProtocolError::new(
            ErrorCode::InvalidRequest,
            "invalid subscription dispatch",
        )),
    }
}

async fn stream_events(
    mut connection: Connection,
    service: ServiceHandle,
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
                        connection.send(&event).await?;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let status = service.status().await.map_err(|error| io::Error::other(error.message))?;
                        connection.send(&Event {
                            instance_id: status.instance_id,
                            sequence: 0,
                            subscription_id: subscription_id.clone(),
                            kind: EventKind::Reset,
                        }).await?;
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

    #[tokio::test]
    async fn daemon_serves_real_requests_and_stops() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let endpoint = Endpoint::new(profile.clone());
        let daemon = tokio::spawn(run(profile.clone(), mock_factory()));
        let mut ready = None;
        for _ in 0..50 {
            match Connection::connect(&endpoint).await {
                Ok(mut connection) => {
                    connection
                        .send(&Request::new("ready", Operation::Ping))
                        .await
                        .unwrap();
                    ready = connection.receive::<Response>().await.unwrap();
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        assert!(ready.is_some());
        let response = request(&endpoint, Operation::WatchlistList).await;
        assert!(matches!(response.result, Ok(ResponseData::Watchlist(_))));
        let response = request(&endpoint, Operation::Shutdown).await;
        assert!(matches!(response.result, Ok(ResponseData::Shutdown)));
        daemon.await.unwrap().unwrap();
        assert!(profile.acquire_lock().is_ok());
    }

    #[test]
    fn migration_dry_run_uses_a_consistent_copy() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let store = panban_storage::Store::open(profile.database_path()).unwrap();
        drop(store);
        let _lock = profile.acquire_lock().unwrap();
        let report = migrate(&profile, true).unwrap();
        assert_eq!(report.from, panban_storage::CURRENT_SCHEMA_VERSION);
        assert_eq!(report.to, panban_storage::CURRENT_SCHEMA_VERSION);
        let store = panban_storage::Store::open_readonly(profile.database_path()).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            panban_storage::CURRENT_SCHEMA_VERSION
        );
    }

    #[tokio::test]
    async fn a_second_daemon_cannot_acquire_the_profile() {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::new(directory.path()).unwrap();
        let _lock = profile.acquire_lock().unwrap();
        assert!(run(profile, mock_factory()).await.is_err());
    }
}
