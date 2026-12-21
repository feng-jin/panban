#![forbid(unsafe_code)]

use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_core::{DataSource, FeedHealth, Quote, SearchHit};
use panban_watchlist::{Symbol, WatchItem};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u16 = 2;
pub const OUTPUT_VERSION: u16 = 3;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub protocol_version: u16,
    pub request_id: String,
    pub operation: Operation,
}

impl Request {
    pub fn new(request_id: impl Into<String>, operation: Operation) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            request_id: request_id.into(),
            operation,
        }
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
}
