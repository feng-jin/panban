//! PanBan's desktop entry point: logging, GPUI bootstrap and the floating
//! watchlist window.

use std::sync::Arc;

use gpui_kit::AppContext as _;
use panban_core::{DataSource, MarketData};
use panban_eastmoney::EastmoneyClient;
use panban_sina::SinaClient;
use panban_storage::Store;
use tracing::{error, info};

fn main() {
    init_logging();
    info!("starting PanBan");

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        panban_ui::init(cx);

        // One factory builds either transport; the settings window swaps the
        // active one at runtime. `PANBAN_MOCK=1` forces the deterministic mock
        // for UI work (the factory then returns None for every source).
        let force_mock = std::env::var("PANBAN_MOCK").is_ok_and(|value| value != "0");
        let factory: panban_ui::app::ProviderFactory = Arc::new(move |source: DataSource| {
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
        let app = cx.new(|cx| panban_ui::app::PanBanApp::new(factory, store, cx));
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

fn init_logging() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("panban=info,panban_ui=info,panban_platform=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}
