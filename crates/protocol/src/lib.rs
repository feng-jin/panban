#![forbid(unsafe_code)]

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{DataSource, FeedHealth, Quote, SearchHit};
use panban_watchlist::{Symbol, WatchItem};
use serde::{Deserialize, Serialize};

/// Version of the full request/response protocol. Increment it only when an
/// existing operation changes incompatibly. Adding an optional field or a new
/// operation is additive and does not require a bump.
pub const PROTOCOL_VERSION: u16 = 2;

/// Wire version of the frozen `Status` / `Ping` probe. Every future daemon must
/// keep accepting this exact request shape, even when `PROTOCOL_VERSION` moves
/// on. New clients always send probes with this version so they can still ask
/// an old daemon which protocol it speaks before deciding what to do.
pub const PROBE_PROTOCOL_VERSION: u16 = 2;

/// Operations advertised through `Operation::Capabilities` and
/// `DaemonStatus::capabilities`. Clients use these names to decide whether an
/// optional feature is available without restarting a compatible daemon.
pub const DAEMON_CAPABILITIES: &[&str] = &[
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
];

pub fn daemon_capabilities() -> Vec<String> {
    DAEMON_CAPABILITIES
        .iter()
        .map(|capability| (*capability).to_owned())
        .collect()
}

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub protocol_version: u16,
    /// Absent on requests from already-released clients. A daemon requires it
    /// for lifecycle operations so an old client cannot stop (and thereby
    /// downgrade) a newer daemon even when both speak the same protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    pub request_id: String,
    pub operation: Operation,
}

impl Request {
    pub fn new(request_id: impl Into<String>, operation: Operation) -> Self {
        Self::with_protocol(PROTOCOL_VERSION, request_id, operation)
    }

    /// Builds a request that speaks the daemon's protocol. A newer client uses
    /// the version reported by `Status` when asking an older daemon to shut
    /// down; the operation itself must remain wire-compatible.
    pub fn with_protocol(
        protocol_version: u16,
        request_id: impl Into<String>,
        operation: Operation,
    ) -> Self {
        Self {
            protocol_version,
            client_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            request_id: request_id.into(),
            operation,
        }
    }

    /// A frozen probe request. It deliberately carries
    /// [`PROBE_PROTOCOL_VERSION`] rather than the client's current protocol.
    pub fn probe_status(request_id: impl Into<String>) -> Self {
        Self::with_protocol(PROBE_PROTOCOL_VERSION, request_id, Operation::Status)
    }

    pub fn probe_ping(request_id: impl Into<String>) -> Self {
        Self::with_protocol(PROBE_PROTOCOL_VERSION, request_id, Operation::Ping)
    }

    /// Whether the daemon must answer this request regardless of protocol
    /// version. The response shapes for `Status` and `Pong` are frozen too.
    pub fn is_probe(&self) -> bool {
        matches!(self.operation, Operation::Status | Operation::Ping)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "method", content = "params")]
pub enum Operation {
    Ping,
    Status,
    Snapshot,
    Shutdown,
    ShutdownIfIdle,
    Capabilities,
    WatchlistList,
    WatchlistAdd {
        item: WatchItem,
    },
    WatchlistRemove {
        symbol: Symbol,
    },
    WatchlistRestore {
        item: WatchItem,
        position: usize,
    },
    WatchlistReorder {
        symbols: Vec<Symbol>,
        base_revision: u64,
    },
    Quotes {
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        max_age_ms: Option<i64>,
        fresh: bool,
    },
    SubscribeQuotes {
        symbols: Vec<Symbol>,
        source: Option<DataSource>,
        interval_ms: u64,
    },
    Search {
        query: String,
        source: Option<DataSource>,
    },
    Intraday {
        symbol: Symbol,
        source: Option<DataSource>,
    },
    Kline {
        symbol: Symbol,
        limit: usize,
        adjustment: Adjustment,
        source: Option<DataSource>,
    },
    SettingsGet,
    SettingsSetSource {
        source: DataSource,
    },
    SettingsSetRefresh {
        seconds: u64,
    },
    HealthGet,
}

impl Operation {
    /// Whether the operation mutates shared daemon state. The client uses this
    /// one definition to decide when a lost response needs an `OutcomeUnknown`
    /// warning; never duplicate the list at the call site.
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::WatchlistAdd { .. }
                | Self::WatchlistRemove { .. }
                | Self::WatchlistRestore { .. }
                | Self::WatchlistReorder { .. }
                | Self::SettingsSetSource { .. }
                | Self::SettingsSetRefresh { .. }
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub request_id: String,
    pub result: Result<ResponseData, ProtocolError>,
}

impl Response {
    pub fn ok(request_id: impl Into<String>, data: ResponseData) -> Self {
        Self {
            request_id: request_id.into(),
            result: Ok(data),
        }
    }

    pub fn error(request_id: impl Into<String>, error: ProtocolError) -> Self {
        Self {
            request_id: request_id.into(),
            result: Err(error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum ResponseData {
    Pong {
        instance_id: String,
        daemon_version: String,
        protocol_version: u16,
    },
    Status(DaemonStatus),
    Snapshot(DaemonSnapshot),
    Shutdown,
    Capabilities(Vec<String>),
    Watchlist(WatchlistSnapshot),
    Quotes(QuoteBatch),
    Subscribed {
        subscription_id: String,
        snapshot: DaemonSnapshot,
    },
    Search(Vec<SearchHit>),
    Intraday(ChartBatch<IntradayData>),
    Kline(ChartBatch<KlineData>),
    Settings(SharedSettings),
    Health(FeedHealth),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub instance_id: String,
    pub daemon_version: String,
    pub protocol_version: u16,
    pub schema_version: i64,
    pub state: DaemonState,
    pub subscriptions: usize,
    /// Additive field: older daemons omit it and older clients ignore it.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonState {
    Running,
    Draining,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistSnapshot {
    pub revision: u64,
    pub items: Vec<WatchItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartBatch<T> {
    pub data: T,
    pub source: DataSource,
    pub fetched_at: i64,
    pub cached: bool,
    pub stale: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuoteBatch {
    pub source: DataSource,
    pub quotes: Vec<Quote>,
    pub as_of: Option<i64>,
    pub fetched_at: i64,
    pub cached: bool,
    pub stale: bool,
    pub mock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSettings {
    pub source: DataSource,
    pub refresh_secs: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCapabilities {
    pub adjustments: Vec<Adjustment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSnapshot {
    pub instance_id: String,
    pub sequence: u64,
    pub watchlist: WatchlistSnapshot,
    pub settings: SharedSettings,
    pub capabilities: SourceCapabilities,
    pub quotes: QuoteBatch,
    pub health: FeedHealth,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub instance_id: String,
    pub sequence: u64,
    pub subscription_id: String,
    pub kind: EventKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum EventKind {
    Quotes(QuoteBatch),
    Watchlist(WatchlistSnapshot),
    Settings(SharedSettings),
    Health(FeedHealth),
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ProtocolMismatch,
    InvalidRequest,
    Unavailable,
    Busy,
    Timeout,
    Conflict,
    Unsupported,
    Storage,
    Provider,
    Closed,
    OutcomeUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolError {
    pub code: ErrorCode,
    pub message: String,
}

impl ProtocolError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProtocolError {}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;

    #[test]
    fn request_and_event_round_trip() {
        let request = Request::new(
            "r1",
            Operation::Quotes {
                symbols: vec![Symbol::new("600519", Market::Shanghai)],
                source: Some(DataSource::Eastmoney),
                max_age_ms: Some(3_000),
                fresh: false,
            },
        );
        let encoded = serde_json::to_string(&request).unwrap();
        let decoded: Request = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.protocol_version, PROTOCOL_VERSION);
        assert_eq!(decoded.request_id, "r1");

        let event = Event {
            instance_id: "d1".into(),
            sequence: 7,
            subscription_id: "s1".into(),
            kind: EventKind::Settings(SharedSettings {
                source: DataSource::Sina,
                refresh_secs: 3,
                revision: 0,
            }),
        };
        let encoded = serde_json::to_string(&event).unwrap();
        let decoded: Event = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.sequence, 7);
        assert!(matches!(decoded.kind, EventKind::Settings(_)));
    }

    #[test]
    fn probes_keep_the_frozen_wire_version() {
        let status = Request::probe_status("probe");
        assert_eq!(status.protocol_version, PROBE_PROTOCOL_VERSION);
        assert!(status.is_probe());
        let encoded = serde_json::to_value(&status).unwrap();
        assert_eq!(encoded["protocol_version"], PROBE_PROTOCOL_VERSION);
        assert_eq!(encoded["operation"]["method"], "status");
        assert_eq!(encoded["client_version"], env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn requests_from_released_clients_without_client_version_still_parse() {
        // This is the shape v0.10.2 sends: protocol_version, request_id and
        // operation, with no client_version field.
        let legacy = serde_json::json!({
            "protocol_version": 2,
            "request_id": "legacy",
            "operation": {"method": "shutdown_if_idle"}
        });
        let decoded: Request = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.protocol_version, 2);
        assert_eq!(decoded.client_version, None);
        assert!(matches!(decoded.operation, Operation::ShutdownIfIdle));
    }

    #[test]
    fn status_capabilities_are_stable_and_additive() {
        let status = DaemonStatus {
            instance_id: "d".into(),
            daemon_version: "0.11.0".into(),
            protocol_version: PROTOCOL_VERSION,
            schema_version: 4,
            state: DaemonState::Running,
            subscriptions: 0,
            capabilities: daemon_capabilities(),
        };
        let decoded: DaemonStatus = serde_json::from_value(serde_json::json!({
            "instance_id": "d",
            "daemon_version": "0.10.2",
            "protocol_version": 2,
            "schema_version": 4,
            "state": "running",
            "subscriptions": 0
        }))
        .unwrap();
        assert!(decoded.capabilities.is_empty());
        assert!(
            status
                .capabilities
                .iter()
                .any(|value| value == "watchlist.list")
        );
    }
}
