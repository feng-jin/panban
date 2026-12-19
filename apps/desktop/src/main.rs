#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use gpui_kit::AppContext as _;
use panban_storage::DesktopStore;
use tracing::{error, info};

mod logging;

fn main() {
    logging::init();
    info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "starting PanBan"
    );

    let _instance = match panban_platform::instance::InstanceGuard::acquire() {
        Ok(guard) => Some(guard),
        Err(panban_platform::instance::InstanceError::AlreadyRunning) => {
            info!("another instance is already running; focusing it");
            panban_platform::instance::focus_existing();
            return;
        }
        Err(error) => {
            error!(%error, "single-instance guard unavailable");
            None
        }
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("panban-client")
        .build()
        .expect("tokio runtime");
    let _runtime = runtime.enter();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            panban_ui::init(cx);

            let profile = match std::env::var_os("PANBAN_PROFILE") {
                Some(path) => panban_ipc::Profile::new(std::path::PathBuf::from(path)),
                None => panban_ipc::Profile::default_location(),
            };
            let profile = match profile {
                Ok(profile) => profile,
                Err(error) => {
                    error!(%error, "无法确定本地 profile");
                    return;
                }
            };
            let _ = std::fs::remove_file(profile.stop_marker_path());
            let desktop = match DesktopStore::open(profile.root()) {
                Ok(store) => Some(store),
                Err(error) => {
                    error!(%error, "Desktop 配置不可用");
                    None
                }
            };
            let client =
                panban_client::Client::new(profile).with_daemon_executable(daemon_helper());
            info!("building application state");
            let app = cx.new(|cx| panban_state::PanBanApp::new(client, desktop, cx));
            info!("opening the main window");
            panban_ui::main_window::open(app, None, true, cx);
            panban_platform::app_icon::install();
            cx.activate(true);
        });
}

fn daemon_helper() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("PANBAN_DAEMON_PATH") {
        return path.into();
    }
    let name = if cfg!(windows) {
        "panban.exe"
    } else {
        "panban"
    };
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.join(name)))
        .unwrap_or_else(|| name.into())
}
