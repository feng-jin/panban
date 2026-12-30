#![forbid(unsafe_code)]

use std::{
    path::Path,
    process::{Command, Output},
};

struct DaemonProfile {
    directory: tempfile::TempDir,
}

impl DaemonProfile {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_panban"));
        command
            .env("PANBAN_MOCK", "1")
            .env("PANBAN_DAEMON_PATH", env!("CARGO_BIN_EXE_panban"))
            .env("PANBAN_DAEMON_DEBUG", "1");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = self.command();
        command.arg("--profile").arg(self.path());
        self.execute(&mut command, args)
    }

    fn run_with_env(&self, args: &[&str]) -> Output {
        let mut command = self.command();
        command.env("PANBAN_PROFILE", self.path());
        self.execute(&mut command, args)
    }

    fn execute(&self, command: &mut Command, args: &[&str]) -> Output {
        let output = command.args(args).output().unwrap();
        if !output.status.success() {
            eprintln!("helper={} args={args:?}", env!("CARGO_BIN_EXE_panban"));
            if let Ok(log) = std::fs::read_to_string(self.path().join("daemon.log")) {
                eprintln!("daemon log:\n{log}");
            }
        }
        output
    }
}

impl Drop for DaemonProfile {
    fn drop(&mut self) {
        let _ = self.run(&["daemon", "stop"]);
    }
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cli_auto_starts_and_stops_the_real_daemon() {
    let profile = DaemonProfile::new();
    let listed = json(&profile.run(&["list", "--json"]));
    assert_eq!(listed["output_version"], 3);
    assert!(listed["data"]["items"].as_array().unwrap().is_empty());

    let added = json(&profile.run(&["add", "000001", "--name", "平安银行", "--json"]));
    assert_eq!(added["data"]["items"].as_array().unwrap().len(), 1);

    let quotes = json(&profile.run(&["quote", "600519", "300750", "--json"]));
    assert_eq!(quotes["data"]["mock"], true);
    assert_eq!(quotes["data"]["quotes"].as_array().unwrap().len(), 2);

    let moved = json(&profile.run(&["move", "000001", "0", "--json"]));
    assert_eq!(moved["data"]["items"][0]["symbol"]["code"], "000001");

    let status = json(&profile.run(&["daemon", "status", "--json"]));
    assert_eq!(status["data"]["state"], "running");
    let restarted = json(&profile.run(&["daemon", "restart", "--json"]));
    assert_ne!(
        restarted["data"]["instance_id"],
        status["data"]["instance_id"]
    );
    profile.run(&["daemon", "stop"]);
    assert!(
        !profile
            .run(&["daemon", "status", "--json"])
            .status
            .success()
    );
}

#[test]
fn profile_env_is_used_without_initializing_the_daemon() {
    let profile = DaemonProfile::new();
    let version = json(&profile.run_with_env(&["version", "--json"]));
    assert_eq!(version["data"]["protocol_version"], 2);
    assert!(!profile.path().join("run").exists());
    assert!(!profile.path().join("daemon.lock").exists());
    assert!(!profile.path().join("panban.sqlite3").exists());
}

#[test]
fn reset_requires_confirmation_and_recreates_an_empty_profile() {
    let profile = DaemonProfile::new();
    json(&profile.run(&["add", "000001", "--name", "平安银行", "--json"]));
    std::fs::write(profile.path().join("desktop.json"), b"desktop").unwrap();
    let refused = profile.run(&["reset", "--json"]);
    assert!(!refused.status.success());
    assert!(profile.path().join("panban.sqlite3").exists());

    let reset = json(&profile.run(&["reset", "--yes", "--json"]));
    assert_eq!(reset["data"]["state"], "reset");
    assert!(!profile.path().join("panban.sqlite3").exists());
    assert!(!profile.path().join("desktop.json").exists());
    assert!(!profile.path().join("daemon.stopped").exists());

    let listed = json(&profile.run(&["list", "--json"]));
    assert_eq!(listed["data"]["items"].as_array().unwrap().len(), 0);
}

#[test]
fn reset_does_not_need_to_open_an_incompatible_database() {
    let profile = DaemonProfile::new();
    std::fs::write(
        profile.path().join("panban.sqlite3"),
        b"incompatible old data",
    )
    .unwrap();

    let reset = json(&profile.run(&["reset", "--yes", "--json"]));
    assert_eq!(reset["data"]["state"], "reset");
    assert!(!profile.path().join("panban.sqlite3").exists());

    let listed = json(&profile.run(&["list", "--json"]));
    assert!(listed["data"]["items"].as_array().unwrap().is_empty());
}

#[test]
fn jsonl_errors_remain_structured() {
    let profile = DaemonProfile::new();
    std::fs::write(profile.path().join("daemon.stopped"), b"stopped\n").unwrap();

    let output = profile.run(&["quote", "600519", "--watch", "--jsonl"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["output_version"], 3);
    assert_eq!(error["error"]["code"], "unavailable");
}

#[test]
fn skill_prints_the_embedded_agent_guide_without_a_daemon() {
    let profile = DaemonProfile::new();
    let output = profile.run(&["skill"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("# PanBan CLI"));
    assert!(text.contains("## Read data"));
    assert!(!profile.path().join("run").exists());
    assert!(!profile.path().join("daemon.lock").exists());

    for args in [&["completions", "bash"][..], &["manpage"][..]] {
        let output = profile.run(args);
        assert!(output.status.success());
        assert!(!output.stdout.is_empty());
        assert!(!profile.path().join("run").exists());
    }
}

#[test]
fn doctor_reports_versions_without_starting_a_daemon() {
    let profile = DaemonProfile::new();
    let report = json(&profile.run(&["doctor", "--json"]));
    assert_eq!(report["data"]["cli_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["data"]["daemon_running"], false);
    assert_eq!(report["data"]["client_protocol"], 2);
    assert_eq!(report["data"]["daemon_protocol"], serde_json::Value::Null);
    assert_eq!(report["data"]["compatibility"], serde_json::Value::Null);
    assert!(!profile.path().join("panban.sqlite3").exists());
    assert!(!profile.path().join("daemon.stopped").exists());

    // A normal request starts the daemon; doctor only observes the next state.
    json(&profile.run(&["list", "--json"]));
    let report = json(&profile.run(&["doctor", "--json"]));
    assert_eq!(report["data"]["daemon_running"], true);
    assert_eq!(report["data"]["compatibility"], "compatible");
    assert_eq!(report["data"]["client_protocol"], 2);
    assert_eq!(report["data"]["daemon_protocol"], 2);
    assert_eq!(report["data"]["schema_version"], 4);
    assert!(
        report["data"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|capability| capability == "watchlist.list")
    );
}
