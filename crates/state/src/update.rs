//! The update channel's application side: status, check, download, relaunch.
//!
//! The channel itself (manifest, signature, installer) lives in panban-updater.
//! This module only drives it from the GPUI executor and reports progress to the
//! settings window, which is the only surface that shows it.

use gpui_kit::prelude::*;

use crate::PanBanApp;

/// Finish the updater's deferred cleanup once the new build's daemon has
/// opened the database and returned its first snapshot. A no-op when the last
/// launch was not an update.
pub fn cleanup_update_leftovers() {
    panban_updater::installer::cleanup_after_startup();
}

#[derive(Debug, Clone, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: String,
        asset: panban_updater::Asset,
    },
    Downloading {
        version: String,
    },
    ReadyToRestart {
        version: String,
    },
    /// The package is already staged, but the daemon could not be stopped
    /// because another client still has a subscription. The staged package is
    /// kept so the user can retry without downloading again.
    Blocked {
        version: String,
        message: String,
    },
    Restarting {
        version: String,
    },
    Failed(String),
}

impl UpdateStatus {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Restarting { .. }
        )
    }
}

impl PanBanApp {
    /// Runs the update check on a background thread and reports back here.
    pub fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.update.is_busy()
            || matches!(
                self.update,
                UpdateStatus::ReadyToRestart { .. } | UpdateStatus::Blocked { .. }
            )
        {
            return;
        }
        self.update = UpdateStatus::Checking;
        cx.notify();
        let current = env!("CARGO_PKG_VERSION").to_string();
        let task = cx.background_executor().spawn(async move {
            let client = match panban_updater::client::UpdateClient::new() {
                Ok(client) => client,
                Err(error) => return UpdateStatus::Failed(error.to_string()),
            };
            match client.check(&current) {
                Ok(panban_updater::client::CheckOutcome::UpToDate) => UpdateStatus::UpToDate,
                Ok(panban_updater::client::CheckOutcome::Available(available)) => {
                    UpdateStatus::Available {
                        version: available.manifest.version.clone(),
                        notes: available.manifest.notes.clone(),
                        asset: available.asset.clone(),
                    }
                }
                Err(error) => UpdateStatus::Failed(error.to_string()),
            }
        });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |app, cx| {
                app.update = status;
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads and validates an update without changing the running app.
    pub fn download_and_stage(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::Available { version, asset, .. } = self.update.clone() else {
            return;
        };
        self.update = UpdateStatus::Downloading {
            version: version.clone(),
        };
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let client =
                panban_updater::client::UpdateClient::new().map_err(|error| error.to_string())?;
            let bytes = client.download(&asset).map_err(|error| error.to_string())?;
            panban_updater::installer::current()
                .stage(&bytes, &version)
                .map_err(|error| error.to_string())?;
            Ok::<String, String>(version)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| {
                app.update = match result {
                    Ok(version) => UpdateStatus::ReadyToRestart { version },
                    Err(error) => UpdateStatus::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Applies the staged update only after the daemon cannot be restarted by
    /// another client, then exits after the platform handoff succeeds.
    pub fn relaunch_after_update(&mut self, cx: &mut Context<Self>) {
        let version = match self.update.clone() {
            UpdateStatus::ReadyToRestart { version } | UpdateStatus::Blocked { version, .. } => {
                version
            }
            _ => return,
        };
        self.update = UpdateStatus::Restarting {
            version: version.clone(),
        };
        cx.notify();
        let client = self.client.clone();
        let had_subscription = self.quote_subscription_task.take().is_some();
        cx.spawn(async move |this, cx| {
            let preparation = match client.stop_for_update().await {
                Ok(preparation) => preparation,
                Err(error) => {
                    let status = stop_failure_status(version, error);
                    let _ = this.update(cx, |app, cx| {
                        app.update = status;
                        if had_subscription {
                            app.restart_quote_subscription(cx);
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |app, cx| {
                match panban_updater::installer::current().apply_and_relaunch() {
                    Ok(()) => cx.quit(),
                    Err(error) => {
                        app.update_failed(error, cx);
                        cx.spawn(async move |this, cx| {
                            if let Err(error) = client.restore_after_update(preparation).await {
                                let _ = this.update(cx, |app, cx| {
                                    app.source_error = Some(error.message);
                                    cx.notify();
                                });
                            }
                            if had_subscription {
                                let _ =
                                    this.update(cx, |app, cx| app.restart_quote_subscription(cx));
                            }
                        })
                        .detach();
                    }
                }
            });
        })
        .detach();
    }

    fn update_failed(&mut self, error: panban_updater::UpdateError, cx: &mut Context<Self>) {
        self.update = UpdateStatus::Failed(error.to_string());
        cx.notify();
    }

    /// Confirms the updated build actually opened the shared database through
    /// its own daemon. The previous app bundle is removed only after this
    /// snapshot succeeds, so a failed migration or startup keeps the old app
    /// and the database backup available for recovery.
    pub(crate) fn confirm_updated_startup(&mut self, cx: &mut Context<Self>) {
        if self.update_cleanup_confirmed {
            return;
        }
        self.update_cleanup_confirmed = true;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let confirmed = match client.status().await {
                Ok(status) => daemon_version_confirms_update(&status),
                Err(_) => false,
            };
            if confirmed {
                cleanup_update_leftovers();
            } else {
                // A compatible daemon from another release may still be
                // serving. Try again after the next successful snapshot.
                let _ = this.update(cx, |app, _| app.update_cleanup_confirmed = false);
            }
        })
        .detach();
    }
}

fn daemon_version_confirms_update(status: &panban_protocol::DaemonStatus) -> bool {
    status.daemon_version == env!("CARGO_PKG_VERSION")
}

fn stop_failure_status(version: String, error: panban_client::ClientError) -> UpdateStatus {
    if error.code == panban_protocol::ErrorCode::Busy {
        UpdateStatus::Blocked {
            version,
            message: error.message,
        }
    } else {
        UpdateStatus::Failed(error.message)
    }
}

#[cfg(test)]
mod tests {
    use super::{UpdateStatus, daemon_version_confirms_update, stop_failure_status};

    #[test]
    fn busy_states_reject_another_check_or_download() {
        assert!(UpdateStatus::Checking.is_busy());
        assert!(
            UpdateStatus::Downloading {
                version: "1.0.0".into()
            }
            .is_busy()
        );
        assert!(!UpdateStatus::Idle.is_busy());
        assert!(!UpdateStatus::UpToDate.is_busy());
        assert!(
            !UpdateStatus::ReadyToRestart {
                version: "1.0.0".into()
            }
            .is_busy()
        );
        assert!(
            !UpdateStatus::Blocked {
                version: "1.0.0".into(),
                message: "busy".into()
            }
            .is_busy()
        );
        assert!(
            UpdateStatus::Restarting {
                version: "1.0.0".into()
            }
            .is_busy()
        );
        assert!(!UpdateStatus::Failed("network".into()).is_busy());
    }

    #[test]
    fn a_busy_daemon_keeps_the_staged_package_retryable() {
        let busy = stop_failure_status(
            "1.2.3".into(),
            panban_client::ClientError::new(
                panban_protocol::ErrorCode::Busy,
                "another client is subscribed",
            ),
        );
        assert!(matches!(
            busy,
            UpdateStatus::Blocked { ref version, ref message }
                if version == "1.2.3" && message.contains("subscribed")
        ));
        assert!(!busy.is_busy());

        let other = stop_failure_status(
            "1.2.3".into(),
            panban_client::ClientError::new(
                panban_protocol::ErrorCode::Unavailable,
                "daemon failed",
            ),
        );
        assert!(matches!(other, UpdateStatus::Failed(_)));
    }

    #[test]
    fn only_this_builds_daemon_confirms_an_updated_startup() {
        let status = |version: &str| panban_protocol::DaemonStatus {
            instance_id: "daemon".into(),
            daemon_version: version.into(),
            protocol_version: panban_protocol::PROTOCOL_VERSION,
            schema_version: 4,
            state: panban_protocol::DaemonState::Running,
            subscriptions: 0,
            capabilities: Vec::new(),
        };
        assert!(daemon_version_confirms_update(&status(env!(
            "CARGO_PKG_VERSION"
        ))));
        assert!(!daemon_version_confirms_update(&status("0.0.1")));
    }
}
