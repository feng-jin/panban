//! PanBan's desktop entry point: logging, GPUI bootstrap and the floating
//! watchlist window.

use tracing::{error, info};

fn main() {
    init_logging();
    info!("starting PanBan");

    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        panban_ui::init(cx);

        if let Err(error) = panban_ui::hover_window::open(cx) {
            error!(%error, "failed to open the main window");
        }
        // A desktop companion should be visible the moment it launches, even
        // when started from a terminal instead of Finder.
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
