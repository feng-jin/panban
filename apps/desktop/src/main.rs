#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

use gpui_kit::AppContext as _;
use panban_state::DesktopStore;
use tracing::{error, info};

mod logging;

gpui_kit::actions!(panban, [OpenSettings, OpenSearch, QuitApplication]);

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
            match std::fs::remove_file(profile.stop_marker_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    error!(%error, "无法清除 daemon 停止标记");
                    return;
                }
            }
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
            let settings_app = app.clone();
            cx.on_action(move |_: &OpenSettings, cx| {
                panban_ui::settings_window::show(settings_app.clone(), cx)
            });
            let search_app = app.clone();
            cx.on_action(move |_: &OpenSearch, cx| {
                search_app.update(cx, |app, cx| app.open_search_from_command(cx));
            });
            cx.on_action(|_: &QuitApplication, cx| cx.quit());
            cx.bind_keys([
                gpui_kit::KeyBinding::new("cmd-,", OpenSettings, None),
                gpui_kit::KeyBinding::new("ctrl-,", OpenSettings, None),
                gpui_kit::KeyBinding::new("cmd-k", OpenSearch, None),
                gpui_kit::KeyBinding::new("ctrl-k", OpenSearch, None),
                gpui_kit::KeyBinding::new("cmd-q", QuitApplication, None),
            ]);
            cx.set_menus([gpui_kit::Menu::new("盘伴").items([
                gpui_kit::MenuItem::action("添加自选…", OpenSearch),
                gpui_kit::MenuItem::action("设置…", OpenSettings),
                gpui_kit::MenuItem::separator(),
                gpui_kit::MenuItem::action("退出盘伴", QuitApplication),
            ])]);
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
