# PanBan engineering constraints

- Rust 1.100.0 is pinned in `rust-toolchain.toml`; GPUI 0.3.15 uses
  `str::trim_prefix`, which does not compile on older stable releases.
- GUI is GPUI + GPUI Kit (`gpui-kit = "=0.12.0"`). Do not add a second UI
  toolkit, WebView, Electron, Tauri, Node or Python runtime.
- Directory name mirrors package name: `crates/<x>` is `panban-<x>`.
  Refer to a crate by its path, not by a nickname.
- Dependency direction: `apps/desktop -> {ui, state}`,
  `ui -> {state, core, platform}`, and
  `state -> {core, platform, storage, updater, watchlist, chart}`.
  `core -> {watchlist, chart}`. `eastmoney`/`sina` implement the
  `MarketData` contract from `core` and share `panban-http`; `core`
  never depends on a transport. `platform` must not depend on GPUI; it adopts a
  window through `raw-window-handle`.
- `panban-ui` is views only: it does not depend on `storage`, `updater` or a
  transport. All SQLite, HTTP and update work lives in `state`; a view that
  needs a window-level action (rebuild the floating window, open settings) asks
  for it with `UiRequest` and lets the view perform it.
- `state` may apply OS-level window attributes (always-on-top, opacity,
  click-through) through the `NativeWindow` its `shell` module owns. The
  adopted window is one value there (native handle + GPUI handle + id), so the
  three cannot disagree. `state` must never create, destroy, move or lay out a
  window: those go through `UiRequest` and the view.
- GPUI owns window creation, rendering, layout, dragging, resizing and geometry.
  `platform` only carries always-on-top, whole-window opacity, click-through,
  the remaining OS chrome (frameless title bar/rounded backdrop), the tray
  entry and the global hotkey. Do not add native drag/resize loops or a second
  geometry API; use `Window::start_window_move`, `WindowControlArea::Drag` and
  `Window::bounds`.
- `panban-ui` must stay free of `#[cfg(target_os = ...)]`; platform differences
  are expressed by `platform` internals, not by branches in views.
- Never reach into GPUI private structures to find a native window. Use the
  public `HasWindowHandle` implementation plus AppKit/Win32.
- Market data comes only from the two supported public providers — Eastmoney
  (`eastmoney`) and Sina (`sina`) — behind their typed models and the
  `MarketData` contract. The active `DataSource` is persisted and chosen in
  settings; UI and business logic never see raw JSON.
- All pointer/keyboard work runs on GPUI's main thread. Native callbacks
  (Carbon hotkey, Win32 message threads, status item menu) only enqueue
  `platform::PlatformEvent` and wake the waiting task; the UI awaits
  `platform::events::next_event()` from a GPUI foreground task. Do not replace
  this with a periodic timer or frame polling.
- No silent error swallowing: log with `tracing` and surface user-visible state
  in the UI. Never log credentials or full response bodies.
- Every platform capability must be demonstrated on real hardware before it is
  called supported. Both targets have been validated on real hardware (Windows
  on 2026-12-04). The Windows in-app installer is still unimplemented, so the
  updater there stays check-only and `supports_in_place_install` stays false.
