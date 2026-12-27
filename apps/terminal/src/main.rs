#![forbid(unsafe_code)]

use std::{process::ExitCode, sync::Arc};

use clap::{CommandFactory, Parser};
use panban_cli::{Cli, Command, DaemonCommand};
use panban_core::{DataSource, MarketError};
use panban_service::{Provider, ProviderFactory};

#[tokio::main]
async fn main() -> ExitCode {
    let mut cli = Cli::parse();
    let json = cli.json
        || matches!(
            cli.command.as_ref(),
            Some(Command::Quote { jsonl: true, .. })
        );
    if cli.command.is_none() {
        let mut command = Cli::command();
        let _ = command.print_help();
        println!();
        return ExitCode::SUCCESS;
    }
    if cli.command.as_ref().is_some_and(Command::is_local) {
        init_tracing(None);
        let command = cli.command.take().expect("command was checked above");
        return finish(panban_cli::execute_local(command, json), json);
    }
    let client = match cli.client() {
        Ok(client) => client,
        Err(error) => return report(error, json),
    };
    let log_path = if std::env::var_os("PANBAN_DAEMON_DEBUG").is_some()
        && matches!(
            &cli.command,
            Some(Command::Daemon {
                command: DaemonCommand::Run,
            })
        ) {
        Some(client.profile().root().join("daemon.log"))
    } else {
        None
    };
    init_tracing(log_path);
    let command = cli.command.take().expect("command was checked above");
    let result = match command {
        Command::Daemon {
            command: DaemonCommand::Run,
        } => {
            let profile = client.profile().clone();
            match std::fs::remove_file(profile.stop_marker_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return report(
                        panban_client::ClientError::new(
                            panban_protocol::ErrorCode::Unavailable,
                            format!("无法清除 daemon 停止标记：{error}"),
                        ),
                        json,
                    );
                }
            }
            panban_daemon::run(profile, provider_factory())
                .await
                .map_err(|error| {
                    panban_client::ClientError::new(
                        panban_protocol::ErrorCode::Unavailable,
                        error.to_string(),
                    )
                })
        }
        Command::Daemon { command } => panban_cli::daemon_command(command, client, json).await,
        command => panban_cli::execute(command, client, json).await,
    };
    finish(result, json)
}

fn finish(result: Result<(), panban_client::ClientError>, json: bool) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(error, json),
    }
}

fn init_tracing(log_path: Option<std::path::PathBuf>) {
    let log = log_path.and_then(|path| match std::fs::File::create(&path) {
        Ok(file) => Some(file),
        Err(error) => {
            eprintln!("panban: 无法创建 daemon 日志 {}：{error}", path.display());
            None
        }
    });
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into());
    match log {
        Some(log) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(move || log.try_clone().expect("clone daemon log"))
                .try_init();
        }
        None => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .try_init();
        }
    }
}

fn provider_factory() -> ProviderFactory {
    let force_mock = std::env::var("PANBAN_MOCK").is_ok_and(|value| value != "0");
    Arc::new(move |source: DataSource| {
        if force_mock {
            return Ok(Provider {
                market: Arc::new(panban_core::mock::MockMarketData::new()),
                mock: true,
            });
        }
        match source {
            DataSource::Eastmoney => panban_eastmoney::EastmoneyClient::new()
                .map(|client| Provider {
                    market: Arc::new(client),
                    mock: false,
                })
                .map_err(|error| MarketError::Unavailable(error.to_string())),
            DataSource::Sina => panban_sina::SinaClient::new()
                .map(|client| Provider {
                    market: Arc::new(client),
                    mock: false,
                })
                .map_err(|error| MarketError::Unavailable(error.to_string())),
        }
    })
}

fn report(error: panban_client::ClientError, json: bool) -> ExitCode {
    if json {
        let value = serde_json::json!({
            "output_version": panban_cli::OUTPUT_VERSION,
            "error": {
                "code": error.code,
                "message": error.message,
            }
        });
        eprintln!("{}", panban_cli::json_text(&value));
    } else {
        eprintln!("panban: {}", error.message);
    }
    ExitCode::FAILURE
}
