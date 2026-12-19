//! The update channel's application side: status, check, download, relaunch.
//!
//! The channel itself (manifest, signature, installer) lives in panban-updater.
//! This module only drives it from the GPUI executor and reports progress to the
//! settings window, which is the only surface that shows it.

use gpui_kit::prelude::*;

use crate::PanBanApp;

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
        if self.update.is_busy() {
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

    /// Whether this build can replace itself in place. The settings window
    /// asks before offering an install button it cannot honour.
    pub fn can_self_update() -> bool {
        panban_updater::installer::current().supports_in_place_install()
    }

    /// Downloads the staged update and swaps it in; the caller restarts after.
    pub fn download_and_apply(&mut self, cx: &mut Context<Self>) {
        if !Self::can_self_update() {
            self.update = UpdateStatus::Failed("当前平台暂不支持应用内安装".to_string());
            cx.notify();
            return;
        }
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
                .install(&bytes, &version)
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

    /// Starts the platform installer or freshly installed build and exits only
    /// after that handoff succeeds.
    pub fn relaunch_after_update(&mut self, cx: &mut Context<Self>) {
        let UpdateStatus::ReadyToRestart { version } = self.update.clone() else {
            return;
        };
        self.update = UpdateStatus::Restarting { version };
        cx.notify();
        if !panban_updater::installer::current().requires_daemon_stop() {
            match panban_updater::installer::current().relaunch() {
                Ok(()) => cx.quit(),
                Err(error) => self.update_failed(error, cx),
            }
            return;
        }
        let Some(client) = self.client.clone() else {
            self.update_failed(
                panban_updater::UpdateError::Install("更新客户端不可用".into()),
                cx,
            );
            return;
        };
        let had_subscription = self.quote_subscription_task.take().is_some();
        cx.spawn(async move |this, cx| {
            let stopped = match client.stop_for_update().await {
                Ok(()) => true,
                Err(error) if error.code == panban_protocol::ErrorCode::Unavailable => false,
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        app.update = UpdateStatus::Failed(error.message);
                        if had_subscription {
                            app.restart_quote_subscription(cx);
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |app, cx| {
                match panban_updater::installer::current().relaunch() {
                    Ok(()) => cx.quit(),
                    Err(error) => {
                        app.update_failed(error, cx);
                        if had_subscription {
                            cx.spawn(async move |this, cx| {
                                if stopped && let Err(error) = client.start_daemon().await {
                                    let _ = this.update(cx, |app, cx| {
                                        app.source_error = Some(error.message);
                                        cx.notify();
                                    });
                                }
                                let _ =
                                    this.update(cx, |app, cx| app.restart_quote_subscription(cx));
                            })
                            .detach();
                        }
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
}

#[cfg(test)]
mod tests {
    use super::UpdateStatus;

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
            UpdateStatus::Restarting {
                version: "1.0.0".into()
            }
            .is_busy()
        );
        assert!(!UpdateStatus::Failed("network".into()).is_busy());
    }
}
