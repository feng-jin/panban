#![forbid(unsafe_code)]

use std::{fmt::Write as _, io::Write, path::PathBuf, time::Duration};

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use panban_chart::Adjustment;
use panban_client::{Client, ClientError, DaemonCompatibility};
use panban_core::{DataSource, clock};
use panban_protocol::{ErrorCode, EventKind, Operation, PROTOCOL_VERSION, ResponseData};
use panban_watchlist::{Symbol, WatchItem, Watchlist};

pub const OUTPUT_VERSION: u16 = 3;

const SOURCE_HELP: &str = "本次请求使用指定数据源，不修改持久化设置";
const ROOT_EXAMPLES: &str = "常用示例：
  panban list
  panban quote 600519 300750
  panban search 茅台
  panban add 600519
  panban kline 600519 --days 240
  panban quote 600519 --watch --jsonl
  panban daemon status
  panban doctor

脚本与 Agent：
  panban capabilities --json
  panban version --json

正常数据写入 stdout，运行错误写入 stderr。退出码 0 表示成功，1 表示运行失败，
2 表示命令行参数错误。使用 `panban <命令> --help` 查看命令说明和示例。";

#[derive(Debug, Parser)]
#[command(
    name = "panban",
    version,
    about = "PanBan A 股自选、行情与本地自动化工具",
    long_about = "Desktop 用于持续看盘，CLI 用于快速查询、自选股管理和自动化。\n\
所有客户端通过本地 daemon 共享自选股、设置和行情；需要数据的命令会自动启动 daemon。\n\
默认输出便于阅读，--json 和 --jsonl 适合脚本与 Agent。",
    after_help = ROOT_EXAMPLES
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help = "使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC"
    )]
    pub profile: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr"
    )]
    pub json: bool,
    #[arg(
        long,
        global = true,
        default_value = "30",
        value_name = "SECONDS",
        help = "daemon 请求超时时间，单位为秒"
    )]
    pub timeout: u64,
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    pub fn client(&self) -> Result<Client, ClientError> {
        let profile = match (&self.profile, std::env::var_os("PANBAN_PROFILE")) {
            (Some(path), _) => panban_ipc::Profile::new(path.clone()),
            (None, Some(path)) => panban_ipc::Profile::new(PathBuf::from(path)),
            (None, None) => panban_ipc::Profile::default_location(),
        }
        .map_err(|error| ClientError::new(ErrorCode::InvalidRequest, error.to_string()))?;
        Ok(Client::new(profile).with_timeout(Duration::from_secs(self.timeout.max(1))))
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SourceArg {
    Eastmoney,
    Sina,
}

impl From<SourceArg> for DataSource {
    fn from(value: SourceArg) -> Self {
        match value {
            SourceArg::Eastmoney => DataSource::Eastmoney,
            SourceArg::Sina => DataSource::Sina,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AdjustmentArg {
    None,
    Forward,
    Backward,
}

impl From<AdjustmentArg> for Adjustment {
    fn from(value: AdjustmentArg) -> Self {
        match value {
            AdjustmentArg::None => Adjustment::None,
            AdjustmentArg::Forward => Adjustment::Forward,
            AdjustmentArg::Backward => Adjustment::Backward,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "列出自选股，保持当前显示顺序")]
    List,
    #[command(
        about = "查询一只或多只股票的最新行情，也可持续订阅",
        after_help = "示例：
  panban quote 600519 300750
  panban quote 600519 --fresh --json
  panban quote 600519 --max-age-ms 3000 --json
  panban quote 600519 --source eastmoney --json
  panban quote 600519 --watch --jsonl

--watch 持续运行，Ctrl+C 只退出当前订阅。休市时可能没有新的快照。
daemon 重启或重连后会发送新的完整快照，调用方应替换本地状态。
--watch 不能与 --fresh、--max-age-ms、--source 同用。"
    )]
    Quote {
        #[arg(
            value_name = "SYMBOL",
            help = "六位 A 股或指数代码，也可用带市场的代码，可输入多只"
        )]
        symbols: Vec<String>,
        #[arg(long, help = "持续订阅行情，直到按 Ctrl+C 退出")]
        watch: bool,
        #[arg(
            long,
            help = "逐行输出完整 JSON 快照，运行错误也使用 JSON；供脚本和 Agent 使用"
        )]
        jsonl: bool,
        #[arg(long, conflicts_with = "watch", help = "忽略缓存，强制请求最新行情")]
        fresh: bool,
        #[arg(
            long,
            conflicts_with = "watch",
            value_name = "MILLISECONDS",
            help = "接受不超过指定时间的缓存，单位为毫秒"
        )]
        max_age_ms: Option<i64>,
        #[arg(
            long,
            default_value = "3000",
            requires = "watch",
            value_name = "MILLISECONDS",
            help = "持续订阅的期望刷新间隔，单位为毫秒；daemon 会合并多个客户端的请求"
        )]
        interval_ms: u64,
        #[arg(long, conflicts_with = "watch", help = SOURCE_HELP)]
        source: Option<SourceArg>,
    },
    #[command(
        about = "按名称、代码或拼音搜索 A 股和指数，默认使用当前设置的数据源",
        after_help = "示例：\n  panban search 茅台\n  panban search 上证指数\n  panban search 600519 --json\n\n搜索跟随设置中的行情数据源；--source 可显式指定其他搜索数据源。"
    )]
    Search {
        #[arg(
            value_name = "TEXT",
            help = "股票或指数的名称、代码，例如：茅台、上证指数、600519"
        )]
        query: String,
        #[arg(long, help = SOURCE_HELP)]
        source: Option<SourceArg>,
    },
    #[command(
        about = "获取一只股票的当日分时数据",
        after_help = "示例：\n  panban intraday 600519\n  panban intraday 600519 --json\n\n默认显示最后一个数据点；--json 返回完整分时数据。"
    )]
    Intraday {
        #[arg(
            value_name = "SYMBOL",
            help = "六位 A 股或指数代码，也可用带市场的代码"
        )]
        symbol: String,
        #[arg(long, help = SOURCE_HELP)]
        source: Option<SourceArg>,
    },
    #[command(
        about = "获取一只股票的日 K 数据，支持复权方式选择",
        after_help = "示例：\n  panban kline 600519\n  panban kline 600519 --days 240 --adjustment forward --json\n\n新浪仅支持不复权数据；不支持的复权方式会返回错误，不会静默替换。"
    )]
    Kline {
        #[arg(
            value_name = "SYMBOL",
            help = "六位 A 股或指数代码，也可用带市场的代码"
        )]
        symbol: String,
        #[arg(
            long,
            default_value = "240",
            value_name = "N",
            help = "返回最近 N 根日 K"
        )]
        days: usize,
        #[arg(
            long,
            default_value = "forward",
            help = "复权方式：none 不复权，forward 前复权，backward 后复权"
        )]
        adjustment: AdjustmentArg,
        #[arg(long, help = SOURCE_HELP)]
        source: Option<SourceArg>,
    },
    #[command(
        about = "添加自选股，重复添加不会产生重复项",
        after_help = "示例：\n  panban add 600519\n  panban add 000001 --name 平安银行 --json\n\n命令直接执行，不等待交互确认。"
    )]
    Add {
        #[arg(
            value_name = "SYMBOL",
            help = "要添加的六位 A 股或指数代码，也可用带市场的代码"
        )]
        symbol: String,
        #[arg(long, value_name = "NAME", help = "指定显示名称；省略时通过行情源查询")]
        name: Option<String>,
        #[arg(long, help = SOURCE_HELP)]
        source: Option<SourceArg>,
    },
    #[command(
        about = "移除自选股，移除不存在的股票也会成功返回",
        after_help = "示例：\n  panban remove 600519\n  panban remove 600519 --json\n\n命令直接执行，不等待交互确认。"
    )]
    Remove {
        #[arg(
            value_name = "SYMBOL",
            help = "要移除的六位 A 股或指数代码，也可用带市场的代码"
        )]
        symbol: String,
    },
    #[command(
        about = "调整自选股顺序，目标位置从 0 开始",
        after_help = "示例：\n  panban move 600519 0\n\n0 表示移到最前。并发修改时使用 revision 防止覆盖其他客户端。"
    )]
    Move {
        #[arg(value_name = "SYMBOL", help = "要移动的自选股代码")]
        symbol: String,
        #[arg(value_name = "INDEX", help = "目标位置，从 0 开始")]
        to: usize,
    },
    #[command(
        about = "停止 daemon 并清空当前 profile 的全部本地数据",
        after_help = "删除自选股、共享设置、行情缓存和 Desktop 配置，不删除日志。\n执行前必须显式指定 --yes。重置后下次数据命令会启动新的空 daemon。"
    )]
    Reset {
        #[arg(long, help = "确认永久删除当前 profile 的本地数据")]
        yes: bool,
    },
    #[command(about = "查看或修改 daemon 共享的数据源与刷新周期")]
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    #[command(about = "查看行情连接、最近成功时间和连续失败次数")]
    Health,
    #[command(about = "列出 daemon 支持的操作，供脚本和 Agent 发现能力")]
    Capabilities,
    #[command(about = "显示应用、IPC 协议和 JSON 输出协议版本")]
    Version,
    #[command(
        about = "诊断 CLI、Desktop、daemon 与数据库版本，不启动、升级或重启 daemon",
        after_help = "doctor 只读取已运行 daemon 的状态；daemon 未运行时不会启动它。\n它不会触发升级、重启或数据库迁移，适合用户和 Agent 排查版本兼容问题。"
    )]
    Doctor,
    #[command(about = "打印供 Agent 读取的 Markdown 使用说明（始终为 Markdown）")]
    Skill,
    #[command(about = "生成 Shell 自动补全脚本并写入 stdout")]
    Completions {
        #[arg(value_name = "SHELL", help = "目标 Shell")]
        shell: clap_complete::Shell,
    },
    #[command(about = "生成 man page 并写入 stdout")]
    Manpage,
    #[command(
        about = "管理本地 daemon 的启动、状态、停止和重启",
        after_help = "需要数据的普通命令会自动启动 daemon。status 和 stop 不会自动启动已停止的 daemon。"
    )]
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
}

impl Command {
    pub fn is_local(&self) -> bool {
        matches!(
            self,
            Self::Version | Self::Skill | Self::Completions { .. } | Self::Manpage
        )
    }
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    #[command(about = "显示当前共享数据源、刷新周期和设置 revision")]
    Get,
    #[command(about = "设置并持久化默认行情数据源")]
    SetSource {
        #[arg(value_name = "SOURCE", help = "默认数据源：eastmoney 或 sina")]
        source: SourceArg,
    },
    #[command(about = "设置并持久化行情刷新周期，有效范围为 1–60 秒")]
    SetRefresh {
        #[arg(
            value_name = "SECONDS",
            help = "刷新周期，单位为秒，超出范围时收敛到 1–60"
        )]
        seconds: u64,
    },
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum DaemonCommand {
    #[command(about = "在前台运行 daemon；通常由客户端自动启动，用于诊断")]
    Run,
    #[command(about = "启动当前 CLI 对应的 daemon，并解除手动停止状态")]
    Start,
    #[command(about = "停止 daemon，并阻止客户端自动重新拉起")]
    Stop,
    #[command(about = "显示 daemon 版本、协议、数据库和订阅状态，不自动启动")]
    Status,
    #[command(about = "协调停止并重启 daemon，使用当前 CLI 对应的版本")]
    Restart,
}

pub fn execute_local(command: Command, json: bool) -> Result<(), ClientError> {
    match command {
        Command::Version => version(json),
        Command::Skill => write_skill(&mut std::io::stdout().lock()),
        Command::Completions { shell } => {
            write_completions(shell, &mut std::io::stdout().lock());
            Ok(())
        }
        Command::Manpage => write_manpage(&mut std::io::stdout().lock()),
        _ => Err(ClientError::new(
            ErrorCode::InvalidRequest,
            "该命令需要本地 profile",
        )),
    }
}

fn version(json: bool) -> Result<(), ClientError> {
    if json {
        print_json(&serde_json::json!({
            "application_version": env!("CARGO_PKG_VERSION"),
            "protocol_version": PROTOCOL_VERSION,
            "output_version": OUTPUT_VERSION,
        }))
    } else {
        print_text(format_args!("panban {}", env!("CARGO_PKG_VERSION")))?;
        Ok(())
    }
}

async fn doctor_report(client: &Client) -> serde_json::Value {
    let profile = client.profile();
    let status = client.status().await;
    let (
        daemon_running,
        daemon_version,
        daemon_protocol,
        schema_version,
        daemon_state,
        subscriptions,
        capabilities,
        compatibility,
        daemon_error,
    ) = match status {
        Ok(status) => {
            let compatibility = Client::compatibility(&status);
            (
                true,
                Some(status.daemon_version),
                Some(status.protocol_version),
                Some(status.schema_version),
                Some(status.state),
                Some(status.subscriptions),
                status.capabilities,
                Some(compatibility),
                None,
            )
        }
        Err(error) => {
            let startup_error = std::fs::read_to_string(profile.startup_error_path())
                .ok()
                .map(|message| message.trim().to_owned())
                .filter(|message| !message.is_empty());
            let message = match (startup_error, error.code == ErrorCode::Unavailable) {
                (Some(startup), true) => Some(startup),
                (_, true) => Some(error.message),
                (Some(startup), false) => Some(format!("{}；{}", error.message, startup)),
                (None, false) => Some(error.message),
            };
            (
                false,
                None,
                None,
                None,
                None,
                None,
                Vec::new(),
                None,
                message,
            )
        }
    };
    let backups = profile
        .migration_backups()
        .map(|paths| {
            paths
                .into_iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    serde_json::json!({
        "cli_version": env!("CARGO_PKG_VERSION"),
        "desktop_version": desktop_version(),
        "daemon_running": daemon_running,
        "daemon_version": daemon_version,
        "client_protocol": PROTOCOL_VERSION,
        "daemon_protocol": daemon_protocol,
        "schema_version": schema_version,
        "daemon_state": daemon_state,
        "compatibility": compatibility.map(compatibility_label),
        "active_subscriptions": subscriptions,
        "capabilities": capabilities,
        "cli_installation": cli_installation(),
        "migration_backups": backups,
        "daemon_error": daemon_error,
    })
}

fn compatibility_label(compatibility: DaemonCompatibility) -> &'static str {
    match compatibility {
        DaemonCompatibility::Compatible => "compatible",
        DaemonCompatibility::DaemonOlder { .. } => "daemon_older",
        DaemonCompatibility::DaemonNewer { .. } => "daemon_newer",
    }
}

fn print_doctor(report: &serde_json::Value) -> Result<(), ClientError> {
    let value = |key: &str| -> String {
        match report.get(key) {
            Some(serde_json::Value::String(value)) => value.clone(),
            Some(serde_json::Value::Null) | None => "--".into(),
            Some(value) => value.to_string(),
        }
    };
    let compatibility = match report.get("compatibility").and_then(|value| value.as_str()) {
        Some("compatible") => "Compatible",
        Some("daemon_older") => "Daemon older (upgrade available)",
        Some("daemon_newer") => "Daemon newer (upgrade client)",
        _ => "Daemon not running",
    };
    let rows = [
        ("CLI Version", value("cli_version")),
        ("Desktop Version", value("desktop_version")),
        ("Daemon Version", value("daemon_version")),
        ("Client Protocol", value("client_protocol")),
        ("Daemon Protocol", value("daemon_protocol")),
        ("Database Schema", value("schema_version")),
        ("Compatibility", compatibility.into()),
        ("Active Subscriptions", value("active_subscriptions")),
        ("CLI Installation", value("cli_installation")),
    ];
    for (label, value) in rows {
        print_text(format_args!("{label:<22}{value}"))?;
    }
    if let Some(error) = report.get("daemon_error").and_then(|value| value.as_str()) {
        print_text(format_args!("{:<22}{}", "Daemon Error", error))?;
    }
    let backups = report
        .get("migration_backups")
        .and_then(|value| value.as_array())
        .map(|backups| backups.len())
        .unwrap_or(0);
    if backups > 0 {
        print_text(format_args!("{:<22}{backups}", "Migration Backups"))?;
    }
    Ok(())
}

fn cli_installation() -> &'static str {
    let Ok(executable) = std::env::current_exe() else {
        return "unknown";
    };
    let executable = std::fs::canonicalize(&executable).unwrap_or(executable);
    #[cfg(target_os = "macos")]
    {
        if executable
            .ancestors()
            .any(|path| path.extension().is_some_and(|extension| extension == "app"))
        {
            "desktop_managed"
        } else {
            "standalone"
        }
    }
    #[cfg(target_os = "windows")]
    {
        if executable
            .parent()
            .map(|directory| directory.join("PanBanDesktop.exe"))
            .is_some_and(|path| path.is_file())
        {
            "desktop_managed"
        } else {
            "standalone"
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = executable;
        "standalone"
    }
}

fn desktop_version() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = Vec::new();
        if let Ok(executable) = std::env::current_exe() {
            let executable = std::fs::canonicalize(&executable).unwrap_or(executable);
            if let Some(bundle) = executable
                .ancestors()
                .find(|path| path.extension().is_some_and(|extension| extension == "app"))
            {
                candidates.push(bundle.to_path_buf());
            }
        }
        candidates.push(PathBuf::from("/Applications/PanBan.app"));
        if let Some(home) = std::env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join("Applications/PanBan.app"));
        }
        for bundle in candidates {
            let Ok(plist) = std::fs::read_to_string(bundle.join("Contents/Info.plist")) else {
                continue;
            };
            if let Some(version) = plist_string(&plist, "CFBundleShortVersionString") {
                return Some(version);
            }
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let rest = plist.split_once(&marker)?.1;
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    let value = rest[start..end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub async fn execute(command: Command, client: Client, json: bool) -> Result<(), ClientError> {
    match command {
        Command::List => {
            let snapshot = client.watchlist().await?;
            if json {
                print_json(&snapshot)?;
            } else {
                for item in snapshot.items {
                    print_text(format_args!(
                        "{}\t{}\t{}",
                        item.symbol.market, item.symbol.code, item.name
                    ))?;
                }
            }
        }
        Command::Quote {
            symbols,
            watch,
            jsonl,
            fresh,
            max_age_ms,
            interval_ms,
            source,
        } => {
            let symbols = parse_symbols(symbols)?;
            if watch {
                let mut subscription = client
                    .subscribe_quotes(symbols, source.map(Into::into), interval_ms)
                    .await?;
                if let Some(snapshot) = subscription.initial() {
                    print_quotes(&snapshot.quotes, json || jsonl)?;
                }
                loop {
                    let event = subscription.next_event().await?;
                    match event.kind {
                        EventKind::Quotes(snapshot) => {
                            print_quotes(&snapshot, json || jsonl)?;
                        }
                        EventKind::Reset => {
                            if let Some(snapshot) = subscription.initial() {
                                print_quotes(&snapshot.quotes, json || jsonl)?;
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                let batch = client
                    .quotes(symbols, source.map(Into::into), max_age_ms, fresh)
                    .await?;
                print_quotes(&batch, json || jsonl)?;
            }
        }
        Command::Search { query, source } => {
            let hits = client.search(query, source.map(Into::into)).await?;
            if json {
                print_json(&hits)?;
            } else {
                for hit in hits {
                    print_text(format_args!(
                        "{}\t{}\t{}",
                        hit.symbol.market, hit.symbol.code, hit.name
                    ))?;
                }
            }
        }
        Command::Intraday { symbol, source } => {
            let batch = client
                .intraday(parse_symbol(&symbol)?, source.map(Into::into))
                .await?;
            if json {
                print_json(&batch)?;
            } else if let Some(last) = batch.data.last() {
                print_text(format_args!(
                    "{}\t{:.2}\t{}",
                    batch.data.symbol,
                    last.price,
                    batch.data.points.len()
                ))?;
            } else {
                print_text(format_args!("{}\t--\t0", batch.data.symbol))?;
            }
            if let Some(warning) = &batch.warning {
                eprintln!("panban: {warning}");
            }
        }
        Command::Kline {
            symbol,
            days,
            adjustment,
            source,
        } => {
            let batch = client
                .kline(
                    parse_symbol(&symbol)?,
                    days,
                    adjustment.into(),
                    source.map(Into::into),
                )
                .await?;
            if json {
                print_json(&batch)?;
            } else {
                print_text(format_args!(
                    "{}\t{}\t{} bars",
                    batch.data.symbol,
                    batch.data.adjustment.label(),
                    batch.data.bars.len()
                ))?;
            }
            if let Some(warning) = &batch.warning {
                eprintln!("panban: {warning}");
            }
        }
        Command::Add {
            symbol,
            name,
            source,
        } => {
            let symbol = parse_symbol(&symbol)?;
            let name = match name {
                Some(name) => name,
                None => client
                    .search(symbol.code.clone(), source.map(Into::into))
                    .await?
                    .into_iter()
                    .find(|hit| hit.symbol == symbol)
                    .map(|hit| hit.name)
                    .unwrap_or_else(|| symbol.code.clone()),
            };
            let snapshot = client
                .add_watchlist(WatchItem::new(symbol, name, clock::now_ms() / 1000))
                .await?;
            print_mutation(snapshot, json)?;
        }
        Command::Remove { symbol, .. } => {
            let snapshot = client.remove_watchlist(parse_symbol(&symbol)?).await?;
            print_mutation(snapshot, json)?;
        }
        Command::Move { symbol, to } => {
            let current = client.watchlist().await?;
            let symbol = parse_symbol(&symbol)?;
            let mut list = Watchlist::new(current.items.clone())
                .map_err(|error| ClientError::new(ErrorCode::InvalidRequest, error.to_string()))?;
            let from = list
                .items()
                .iter()
                .position(|item| item.symbol == symbol)
                .ok_or_else(|| ClientError::new(ErrorCode::InvalidRequest, "股票不在自选股中"))?;
            if list.reorder(from, to) {
                let symbols = list
                    .items()
                    .iter()
                    .map(|item| item.symbol.clone())
                    .collect();
                let snapshot = client.reorder_watchlist(symbols, current.revision).await?;
                print_mutation(snapshot, json)?;
            } else if json {
                print_json(&current)?;
            }
        }
        Command::Reset { yes } => {
            if !yes {
                return Err(ClientError::new(
                    ErrorCode::InvalidRequest,
                    "重置会永久删除当前 profile 的本地数据；确认请使用 panban reset --yes",
                ));
            }
            client.reset_profile().await?;
            if json {
                print_json(&serde_json::json!({"state":"reset"}))?;
            } else {
                print_text(format_args!("本地数据已重置"))?;
            }
        }
        Command::Settings { command } => {
            let settings = match command {
                SettingsCommand::Get => client.settings().await?,
                SettingsCommand::SetSource { source } => client.set_source(source.into()).await?,
                SettingsCommand::SetRefresh { seconds } => client.set_refresh_secs(seconds).await?,
            };
            if json {
                print_json(&settings)?;
            } else {
                print_text(format_args!(
                    "source={} refresh_secs={}",
                    settings.source.id(),
                    settings.refresh_secs
                ))?;
            }
        }
        Command::Health => {
            let health = client.health().await?;
            if json {
                print_json(&health)?;
            } else {
                print_text(format_args!(
                    "market_open={} consecutive_failures={} last_success_ms={}",
                    health.market_open,
                    health.consecutive_failures,
                    health
                        .last_success_ms
                        .map_or_else(|| "--".into(), |value| value.to_string())
                ))?;
            }
        }
        Command::Doctor => {
            let report = doctor_report(&client).await;
            if json {
                print_json(&report)?;
            } else {
                print_doctor(&report)?;
            }
        }
        Command::Capabilities => {
            let capabilities = client.request(Operation::Capabilities).await?;
            if json {
                print_json(&capabilities)?;
            } else if let ResponseData::Capabilities(capabilities) = capabilities {
                for capability in capabilities {
                    print_text(format_args!("{capability}"))?;
                }
            }
        }
        Command::Completions { .. }
        | Command::Manpage
        | Command::Version
        | Command::Skill
        | Command::Daemon { .. } => {
            return Err(ClientError::new(
                ErrorCode::InvalidRequest,
                "该命令由终端入口执行",
            ));
        }
    }
    Ok(())
}

pub async fn daemon_command(
    command: DaemonCommand,
    client: Client,
    json: bool,
) -> Result<(), ClientError> {
    match command {
        DaemonCommand::Start | DaemonCommand::Restart => {
            if matches!(command, DaemonCommand::Restart) {
                client.restart_daemon().await?;
            } else {
                client.start_daemon().await?;
            }
            let status = client.status().await?;
            if json {
                print_json(&status)?;
            } else {
                print_text(format_args!("daemon {}", daemon_state_label(status.state)))?;
            }
        }
        DaemonCommand::Stop => {
            client.stop().await?;
            if json {
                print_json(&serde_json::json!({"state":"stopped"}))?;
            } else {
                print_text(format_args!("daemon stopped"))?;
            }
        }
        DaemonCommand::Status => {
            let status = client.status().await?;
            if json {
                print_json(&status)?;
            } else {
                print_text(format_args!(
                    "instance={} version={} protocol={} schema={} state={} subscriptions={}",
                    status.instance_id,
                    status.daemon_version,
                    status.protocol_version,
                    status.schema_version,
                    daemon_state_label(status.state),
                    status.subscriptions
                ))?;
            }
        }
        DaemonCommand::Run => {
            return Err(ClientError::new(
                ErrorCode::InvalidRequest,
                "run 由终端入口执行",
            ));
        }
    }
    Ok(())
}

fn daemon_state_label(state: panban_protocol::DaemonState) -> &'static str {
    match state {
        panban_protocol::DaemonState::Running => "running",
        panban_protocol::DaemonState::Draining => "draining",
    }
}

pub fn write_completions(shell: clap_complete::Shell, writer: &mut dyn Write) {
    clap_complete::generate(shell, &mut Cli::command(), "panban", writer);
}

pub fn write_manpage(writer: &mut dyn Write) -> Result<(), ClientError> {
    let mut rendered = Vec::new();
    clap_mangen::Man::new(Cli::command())
        .render(&mut rendered)
        .map_err(|error| ClientError::new(ErrorCode::Closed, error.to_string()))?;
    let rendered = String::from_utf8(rendered)
        .map_err(|error| ClientError::new(ErrorCode::Provider, error.to_string()))?;
    for line in rendered.lines() {
        writeln!(writer, "{}", line.trim_end())
            .map_err(|error| ClientError::new(ErrorCode::Closed, error.to_string()))?;
    }
    Ok(())
}

/// The same file an Agent reads from the repository, embedded in the binary so
/// `panban skill` works from an installed CLI too.
pub const AGENT_SKILL: &str = include_str!("../../../skills/panban/SKILL.md");

pub fn write_skill(writer: &mut dyn Write) -> Result<(), ClientError> {
    writer
        .write_all(AGENT_SKILL.as_bytes())
        .map_err(|error| ClientError::new(ErrorCode::Closed, error.to_string()))
}

fn parse_symbols(values: Vec<String>) -> Result<Vec<Symbol>, ClientError> {
    if values.is_empty() {
        return Err(ClientError::new(
            ErrorCode::InvalidRequest,
            "至少输入一个股票代码",
        ));
    }
    values.iter().map(|value| parse_symbol(value)).collect()
}

fn parse_symbol(value: &str) -> Result<Symbol, ClientError> {
    Symbol::parse(value).ok_or_else(|| {
        ClientError::new(
            ErrorCode::InvalidRequest,
            format!("无法识别股票代码：{value}"),
        )
    })
}

fn print_quotes(batch: &panban_protocol::QuoteBatch, json: bool) -> Result<(), ClientError> {
    if json {
        print_json(batch)
    } else {
        let suffix = if batch.stale {
            " [stale]"
        } else if batch.cached {
            " [cached]"
        } else {
            ""
        };
        for quote in &batch.quotes {
            if quote.has_price() {
                print_text(format_args!(
                    "{}\t{}\t{:.2}\t{:+.2}%\t{}{}",
                    quote.symbol,
                    quote.name,
                    quote.last,
                    quote.change_pct(),
                    batch.source.id(),
                    suffix
                ))?;
            } else {
                // A suspended or pre-open quote has no trade; zero would look
                // like a real price.
                print_text(format_args!(
                    "{}\t{}\t--\t--\t{}{}",
                    quote.symbol,
                    quote.name,
                    batch.source.id(),
                    suffix
                ))?;
            }
        }
        Ok(())
    }
}

fn print_mutation(
    snapshot: panban_protocol::WatchlistSnapshot,
    json: bool,
) -> Result<(), ClientError> {
    if json {
        print_json(&snapshot)
    } else {
        print_text(format_args!(
            "revision={} symbols={}",
            snapshot.revision,
            snapshot.items.len()
        ))?;
        Ok(())
    }
}

/// Human output shares the JSON writer's BrokenPipe handling so
/// `panban list | head -1` exits cleanly instead of panicking.
fn print_text(arguments: std::fmt::Arguments<'_>) -> Result<(), ClientError> {
    let mut stdout = std::io::stdout().lock();
    match writeln!(stdout, "{arguments}") {
        Ok(()) => flush_stdout(&mut stdout),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Err(stdout_closed()),
        Err(error) => Err(ClientError::new(ErrorCode::Closed, error.to_string())),
    }
}

fn flush_stdout(stdout: &mut std::io::StdoutLock<'_>) -> Result<(), ClientError> {
    match stdout.flush() {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Err(stdout_closed()),
        Err(error) => Err(ClientError::new(ErrorCode::Closed, error.to_string())),
    }
}

fn stdout_closed() -> ClientError {
    ClientError::new(ErrorCode::Closed, "stdout closed")
}

/// True when the output pipe was closed by the downstream reader. The top
/// level exits successfully, but a `quote --watch` loop must observe the error
/// and drop its subscription instead of spinning forever.
pub fn is_stdout_closed(error: &ClientError) -> bool {
    error.code == ErrorCode::Closed && error.message == "stdout closed"
}

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), ClientError> {
    let value = serde_json::json!({
        "output_version": OUTPUT_VERSION,
        "data": value,
    });
    print_value(&value)
}

fn print_value(value: &serde_json::Value) -> Result<(), ClientError> {
    let text = json_text(value);
    let mut stdout = std::io::stdout().lock();
    match writeln!(stdout, "{text}") {
        // stdout is block-buffered when piped. Flush each JSONL record so
        // `--watch` streams promptly and a closed reader is noticed at once.
        Ok(()) => flush_stdout(&mut stdout),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Err(stdout_closed()),
        Err(error) => Err(ClientError::new(ErrorCode::Closed, error.to_string())),
    }
}

pub fn json_text(value: &serde_json::Value) -> String {
    let text = serde_json::to_string(value).expect("a JSON value is serializable");
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_ascii() {
            output.push(character);
        } else {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                write!(output, "\\u{unit:04x}").expect("writing to a JSON string cannot fail");
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_documented(command: &clap::Command) {
        if command.get_name() != "help" {
            assert!(
                command.get_about().is_some(),
                "missing command help: {}",
                command.get_name()
            );
        }
        for argument in command.get_arguments() {
            assert!(
                argument.get_help().is_some(),
                "missing argument help: {} {}",
                command.get_name(),
                argument.get_id()
            );
        }
        for subcommand in command.get_subcommands() {
            if subcommand.get_name() != "help" {
                assert_documented(subcommand);
            }
        }
    }

    #[test]
    fn every_command_and_argument_is_documented() {
        assert_documented(&Cli::command());

        let mut command = Cli::command();
        let help = command.render_long_help().to_string();
        assert!(help.contains("panban quote 600519 300750"));
        assert!(help.contains("脚本与 Agent"));
    }

    #[test]
    fn source_is_scoped_to_market_operations() {
        let cli = Cli::parse_from(["panban", "quote", "600519", "--source", "eastmoney"]);
        assert!(matches!(
            cli.command,
            Some(Command::Quote {
                source: Some(SourceArg::Eastmoney),
                ..
            })
        ));

        let mut command = Cli::command();
        let daemon = command.find_subcommand_mut("daemon").unwrap();
        let restart = daemon.find_subcommand_mut("restart").unwrap();
        assert!(
            restart
                .get_arguments()
                .all(|argument| argument.get_id() != "source")
        );
        assert!(Cli::try_parse_from(["panban", "add", "000001", "--yes"]).is_err());
    }

    #[test]
    fn version_does_not_need_a_profile() {
        let cli = Cli::parse_from(["panban", "version", "--json"]);
        assert!(matches!(cli.command, Some(Command::Version)));
    }

    #[test]
    fn agent_flags_parse_without_interactive_input() {
        let cli = Cli::parse_from([
            "panban",
            "quote",
            "600519",
            "300750",
            "--json",
            "--fresh",
            "--source",
            "eastmoney",
        ]);
        assert_eq!(cli.timeout, 30);
        assert!(cli.json);
    }

    #[test]
    fn json_output_is_ascii_and_preserves_unicode() {
        let value = serde_json::json!({"name": "贵州茅台", "emoji": "🦀"});
        let text = json_text(&value);
        assert!(text.is_ascii());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            value
        );
    }

    #[test]
    fn invalid_symbols_are_structured_errors() {
        let error = parse_symbol("not-a-stock").unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn watch_rejects_one_shot_only_quote_flags() {
        for args in [
            vec!["panban", "quote", "600519", "--watch", "--fresh"],
            vec![
                "panban",
                "quote",
                "600519",
                "--watch",
                "--max-age-ms",
                "3000",
            ],
            vec![
                "panban",
                "quote",
                "600519",
                "--watch",
                "--source",
                "eastmoney",
            ],
            vec!["panban", "quote", "600519", "--interval-ms", "3000"],
        ] {
            assert!(
                Cli::try_parse_from(args).is_err(),
                "expected clap to reject the one-shot flag combination"
            );
        }
    }

    #[test]
    fn the_agent_skill_is_embedded_in_the_binary() {
        assert!(AGENT_SKILL.contains("# PanBan CLI"));
        assert!(AGENT_SKILL.contains("## Read data"));
    }
}
