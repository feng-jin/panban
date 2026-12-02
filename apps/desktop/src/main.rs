//! PanBan's desktop entry point: logging, GPUI bootstrap and the floating
//! watchlist window.

use std::sync::Arc;

use gpui_kit::AppContext as _;
use panban_core::{MarketData, mock::MockMarketData};
use tracing::{error, info};

fn main() {
    init_logging();
    info!("starting PanBan");

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        panban_ui::init(cx);

        // Phase 2 renders mock quotes; the Eastmoney provider replaces this in
        // Phase 3 behind the same `MarketData` contract.
        let provider: Arc<dyn MarketData> = Arc::new(MockMarketData::new());
        let app = cx.new(|cx| panban_ui::app::PanBanApp::new(provider, cx));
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
