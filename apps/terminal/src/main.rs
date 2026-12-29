#![forbid(unsafe_code)]

use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
};

use clap::{CommandFactory, Parser};
use panban_cli::{Cli, Command, DaemonCommand};
use panban_core::{DataSource, MarketError};
use panban_service::{Provider, ProviderFactory};
use tracing_subscriber::fmt::writer::MakeWriter;

/// Daemon logs are always written next to the profile, with one rotated copy,
/// so a support report can find why the helper exited or a client failed.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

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
    let log_path = if matches!(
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
        // The downstream reader went away (for example `panban list | head`).
        // That is a clean exit, after any watch subscription has been dropped.
        Err(error) if panban_cli::is_stdout_closed(&error) => ExitCode::SUCCESS,
        Err(error) => report(error, json),
    }
}

fn init_tracing(log_path: Option<std::path::PathBuf>) {
    let log = log_path.and_then(|path| match RotatingFile::open(path.clone()) {
        Ok(file) => Some(FileWriter(Arc::new(Mutex::new(file)))),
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
                .with_writer(log)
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

#[derive(Clone)]
struct FileWriter(Arc<Mutex<RotatingFile>>);

impl Write for FileWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if let Ok(mut log) = self.0.lock() {
            let _ = log.write(buffer);
        }
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for FileWriter {
    type Writer = FileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

struct RotatingFile {
    path: PathBuf,
    file: Option<std::fs::File>,
    written: u64,
}

impl RotatingFile {
    fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut log = Self {
            path,
            file: None,
            written: 0,
        };
        log.reopen()?;
        Ok(log)
    }

    fn reopen(&mut self) -> io::Result<()> {
        if std::fs::metadata(&self.path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES) {
            self.move_aside();
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        self.file = Some(file);
        Ok(())
    }

    fn write(&mut self, buffer: &[u8]) -> io::Result<()> {
        if self.written > 0 && self.written + buffer.len() as u64 > MAX_LOG_BYTES {
            self.file.take();
            self.move_aside();
            self.file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
            self.written = 0;
        }
        if let Some(file) = self.file.as_mut() {
            file.write_all(buffer)?;
            self.written += buffer.len() as u64;
        }
        Ok(())
    }

    fn move_aside(&self) {
        let rotated = self.path.with_file_name("daemon.1.log");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(&self.path, rotated);
    }
}

fn provider_factory() -> ProviderFactory {
    let force_mock = panban_core::mock_mode_requested();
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
