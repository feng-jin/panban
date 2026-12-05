//! PanBan's desktop entry point: logging, GPUI bootstrap and the floating
//! watchlist window.

// A console-subsystem binary gets its own console window when Explorer launches
// it, which is the terminal that flashes on Windows. The release build uses the
// GUI subsystem; debug builds keep the console so `cargo run` still prints logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::sync::Arc;

use gpui_kit::AppContext as _;
use panban_core::{DataSource, MarketData};
use panban_eastmoney::EastmoneyClient;
use panban_sina::SinaClient;
use panban_storage::Store;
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

    // A second copy would duplicate the tray item, lose the hotkey and race the
    // database. Claim the slot first and bring the running copy forward instead.
    let _instance = match panban_platform::instance::InstanceGuard::acquire() {
        Ok(guard) => Some(guard),
        Err(panban_platform::instance::InstanceError::AlreadyRunning) => {
            info!("another instance is already running; focusing it");
            panban_platform::instance::focus_existing();
            return;
        }
        Err(error) => {
            // Losing the guard is annoying, refusing to start is worse.
            error!(%error, "single-instance guard unavailable");
            None
        }
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            panban_ui::init(cx);

            // One factory builds either transport; the settings window swaps the
            // active one at runtime. `PANBAN_MOCK=1` forces the deterministic mock
            // for UI work (the factory then returns None for every source).
            let force_mock = std::env::var("PANBAN_MOCK").is_ok_and(|value| value != "0");
            let factory: panban_state::ProviderFactory = Arc::new(move |source: DataSource| {
                if force_mock {
                    return None;
                }
                match source {
                    DataSource::Eastmoney => match EastmoneyClient::new() {
                        Ok(client) => Some(Arc::new(client) as Arc<dyn MarketData>),
                        Err(error) => {
                            error!(%error, "东方财富客户端初始化失败");
                            None
                        }
                    },
                    DataSource::Sina => match SinaClient::new() {
                        Ok(client) => Some(Arc::new(client) as Arc<dyn MarketData>),
                        Err(error) => {
                            error!(%error, "新浪财经客户端初始化失败");
                            None
                        }
                    },
                }
            });
            let store = match Store::open_default() {
                Ok(store) => Some(store),
                Err(error) => {
                    error!(%error, "本地数据库不可用，本次运行不会保存自选与设置");
                    None
                }
            };
            info!("building application state");
            let app = cx.new(|cx| panban_state::PanBanApp::new(factory, store, cx));
            info!("opening the main window");
            match panban_ui::main_window::open(app, None, true, cx) {
                Ok(()) => info!("main window opened"),
                Err(error) => error!(%error, "failed to open the main window"),
            }
            // After the window exists: GPUI sets the activation policy during
            // start-up, which resets the Dock tile.
            panban_platform::app_icon::install();
            cx.activate(true);
        });
}
