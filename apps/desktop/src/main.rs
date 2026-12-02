//! PanBan's desktop entry point: logging, GPUI bootstrap and the floating
//! watchlist window.

use std::sync::Arc;

use gpui_kit::AppContext as _;
use panban_core::{MarketData, mock::MockMarketData};
use panban_eastmoney::EastmoneyClient;
use panban_storage::Store;
use tracing::{error, info};

fn main() {
    init_logging();
    info!("starting PanBan");

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        panban_ui::init(cx);

        // Real quotes by default. `PANBAN_MOCK=1` switches to the deterministic
        // mock for UI work, and a client that cannot start falls back to it
        // rather than leaving the window empty.
        let force_mock = std::env::var("PANBAN_MOCK").is_ok_and(|value| value != "0");
        let (provider, provider_label): (Arc<dyn MarketData>, &'static str) = if force_mock {
            info!("using mock market data (PANBAN_MOCK)");
            (Arc::new(MockMarketData::new()), "模拟数据")
        } else {
            match EastmoneyClient::new() {
                Ok(client) => {
                    info!("using Eastmoney public quote endpoints");
                    (Arc::new(client), "东方财富")
                }
                Err(error) => {
                    error!(%error, "行情客户端初始化失败，回退到模拟数据");
                    (Arc::new(MockMarketData::new()), "模拟数据")
                }
            }
        };
        let store = match Store::open_default() {
            Ok(store) => Some(store),
            Err(error) => {
                error!(%error, "本地数据库不可用，本次运行不会保存自选与设置");
                None
            }
        };
        let app = cx.new(|cx| panban_ui::app::PanBanApp::new(provider, provider_label, store, cx));
        if let Err(error) = panban_ui::main_window::open(app, cx) {
            error!(%error, "failed to open the main window");
        }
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
