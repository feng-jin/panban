# PanBan engineering constraints

- Rust 1.100.0 is pinned in `rust-toolchain.toml`; GPUI 0.3.15 uses
  `str::trim_prefix`, which does not compile on older stable releases.
- GUI is GPUI + GPUI Kit (`gpui-kit = "=0.12.0"`). Do not add a second UI
  toolkit, WebView, Electron, Tauri, Node or Python runtime.
- Dependency direction: `apps/desktop -> app-ui -> {app-core, platform}` and
  `app-core -> {watchlist, chart-data, storage}`. `eastmoney` implements the
  `MarketData` contract from `app-core`; `app-core` never depends on a
  transport. `platform` must not depend on GPUI; it adopts a window through
  `raw-window-handle`. UI never performs HTTP or SQLite access directly.
- Never reach into GPUI private structures to find a native window. Use the
  public `HasWindowHandle` implementation plus AppKit/Win32.
- Market data comes only from the two supported public providers — Eastmoney
  (`eastmoney`) and Sina (`sina`) — behind their typed models and the
  `MarketData` contract. The active `DataSource` is persisted and chosen in
  settings; UI and business logic never see raw JSON.
- All pointer/keyboard work runs on GPUI's main thread. Native callbacks
  (Carbon hotkey, Win32 message threads, status item menu) only enqueue
  `platform::PlatformEvent`; the UI drains that queue from a foreground task.
- No silent error swallowing: log with `tracing` and surface user-visible state
  in the UI. Never log credentials or full response bodies.
- Every platform capability must be demonstrated on real hardware before it is
  called supported. Windows code is compile-checked only until it runs there.
