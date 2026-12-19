#![forbid(unsafe_code)]

use std::{fmt::Write as _, io::Write, path::PathBuf, time::Duration};

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use panban_chart::Adjustment;
use panban_client::{Client, ClientError};
use panban_core::{DataSource, clock};
use panban_protocol::{
    ErrorCode, EventKind, OUTPUT_VERSION, Operation, PROTOCOL_VERSION, ResponseData,
};
use panban_watchlist::{Symbol, WatchItem, Watchlist};

#[derive(Debug, Parser)]
#[command(name = "panban", version, about = "PanBan A 股行情、CLI 与终端看板")]
pub struct Cli {
    #[arg(long, global = true)]
    pub profile: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
    #[arg(long, global = true, default_value = "30")]
    pub timeout: u64,
    #[arg(long, global = true)]
    pub source: Option<SourceArg>,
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
    List,
    Quote {
        symbols: Vec<String>,
        #[arg(long)]
        watch: bool,
        #[arg(long)]
        jsonl: bool,
        #[arg(long)]
        fresh: bool,
        #[arg(long)]
        max_age_ms: Option<i64>,
        #[arg(long, default_value = "3000")]
        interval_ms: u64,
    },
    Search {
        query: String,
    },
    Intraday {
        symbol: String,
    },
    Kline {
        symbol: String,
        #[arg(long, default_value = "240")]
        days: usize,
        #[arg(long, default_value = "forward")]
        adjustment: AdjustmentArg,
    },
    Add {
        symbol: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    Remove {
        symbol: String,
        #[arg(long)]
        yes: bool,
    },
    Move {
        symbol: String,
        to: usize,
    },
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    Health,
    Capabilities,
    Version,
    Migrate {
        #[arg(long)]
        dry_run: bool,
    },
    Completions {
        shell: clap_complete::Shell,
    },
    Manpage,
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    Tui,
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    Get,
    SetSource { source: SourceArg },
    SetRefresh { seconds: u64 },
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum DaemonCommand {
    Run,
    Start,
    Stop,
    Status,
    Restart,
}

pub async fn execute(
    command: Command,
    client: Client,
    json: bool,
    source: Option<SourceArg>,
) -> Result<(), ClientError> {
    match command {
        Command::List => {
            let snapshot = client.watchlist().await?;
            if json {
                print_json(&snapshot)?;
            } else {
                for item in snapshot.items {
                    println!(
                        "{}\t{}\t{}",
                        item.symbol.market, item.symbol.code, item.name
                    );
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
        } => {
            let symbols = parse_symbols(symbols)?;
            if watch {
                let mut subscription = client
                    .subscribe_quotes(symbols, source.map(Into::into), interval_ms)
                    .await?;
                if let Some(snapshot) = subscription.initial() {
                    print_quotes(&snapshot, json || jsonl)?;
                }
                loop {
                    let event = subscription.next_event().await?;
                    if let EventKind::Quotes(snapshot) = event.kind {
                        print_quotes(&snapshot, json || jsonl)?;
                    }
                }
            } else {
                let batch = client
                    .quotes(symbols, source.map(Into::into), max_age_ms, fresh)
                    .await?;
                print_quotes(&batch, json || jsonl)?;
            }
        }
        Command::Search { query } => {
            let hits = client.search(query, source.map(Into::into)).await?;
            if json {
                print_json(&hits)?;
            } else {
                for hit in hits {
                    println!("{}\t{}\t{}", hit.symbol.market, hit.symbol.code, hit.name);
                }
            }
        }
        Command::Intraday { symbol } => {
            let data = client
                .intraday(parse_symbol(&symbol)?, source.map(Into::into))
                .await?;
            if json {
                print_json(&data)?;
            } else if let Some(last) = data.last() {
                println!("{}\t{:.2}\t{}", data.symbol, last.price, data.points.len());
            } else {
                println!("{}\t--\t0", data.symbol);
            }
        }
        Command::Kline {
            symbol,
            days,
            adjustment,
        } => {
            let data = client
                .kline(
                    parse_symbol(&symbol)?,
                    days,
                    adjustment.into(),
                    source.map(Into::into),
                )
                .await?;
            if json {
                print_json(&data)?;
            } else {
                println!(
                    "{}\t{}\t{} bars",
                    data.symbol,
                    data.adjustment.label(),
                    data.bars.len()
                );
            }
        }
        Command::Add { symbol, name, .. } => {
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
            let mut list = Watchlist::new(current.items.clone());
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
        Command::Settings { command } => {
            let settings = match command {
                SettingsCommand::Get => client.settings().await?,
                SettingsCommand::SetSource { source } => client.set_source(source.into()).await?,
                SettingsCommand::SetRefresh { seconds } => client.set_refresh_secs(seconds).await?,
            };
            if json {
                print_json(&settings)?;
            } else {
                println!(
                    "source={} refresh_secs={}",
                    settings.source.id(),
                    settings.refresh_secs
                );
            }
        }
        Command::Health => {
            let health = client.health().await?;
            if json {
                print_json(&health)?;
            } else {
                println!(
                    "market_open={} consecutive_failures={} last_success_ms={}",
                    health.market_open,
                    health.consecutive_failures,
                    health
                        .last_success_ms
                        .map_or_else(|| "--".into(), |value| value.to_string())
                );
            }
        }
        Command::Capabilities => {
            let capabilities = client.request(Operation::Capabilities).await?;
            if json {
                print_json(&capabilities)?;
            } else if let ResponseData::Capabilities(capabilities) = capabilities {
                for capability in capabilities {
                    println!("{capability}");
                }
            }
        }
        Command::Version => {
            if json {
                print_json(&serde_json::json!({
                    "application_version": env!("CARGO_PKG_VERSION"),
                    "protocol_version": PROTOCOL_VERSION,
                    "output_version": OUTPUT_VERSION,
                }))?;
            } else {
                println!("panban {}", env!("CARGO_PKG_VERSION"));
            }
        }
        Command::Migrate { .. }
        | Command::Completions { .. }
        | Command::Manpage
        | Command::Daemon { .. }
        | Command::Tui => {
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
                println!("daemon {}", daemon_state_label(status.state));
            }
        }
        DaemonCommand::Stop => {
            client.stop().await?;
            if json {
                print_json(&serde_json::json!({"state":"stopped"}))?;
            } else {
                println!("daemon stopped");
            }
        }
        DaemonCommand::Status => {
            let status = client.status().await?;
            if json {
                print_json(&status)?;
            } else {
                println!(
                    "{} {} {:?}",
                    status.instance_id, status.daemon_version, status.state
                );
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
        panban_protocol::DaemonState::Starting => "starting",
        panban_protocol::DaemonState::Running => "running",
        panban_protocol::DaemonState::Draining => "draining",
        panban_protocol::DaemonState::Upgrading => "upgrading",
        panban_protocol::DaemonState::Stopped => "stopped",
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
        let mut value = serde_json::to_value(batch).map_err(json_error)?;
        value
            .as_object_mut()
            .ok_or_else(|| ClientError::new(ErrorCode::Provider, "行情输出格式错误"))?
            .insert("output_version".into(), OUTPUT_VERSION.into());
        print_value(&value)
    } else {
        for quote in &batch.quotes {
            println!(
                "{}\t{}\t{:.2}\t{:+.2}%\t{}",
                quote.symbol,
                quote.name,
                quote.last,
                quote.change_pct(),
                batch.source.id()
            );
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
        println!(
            "revision={} symbols={}",
            snapshot.revision,
            snapshot.items.len()
        );
        Ok(())
    }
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
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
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

fn json_error(error: serde_json::Error) -> ClientError {
    ClientError::new(ErrorCode::Provider, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
