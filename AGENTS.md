# PanBan engineering constraints

- Rust 1.100.0 is pinned in `rust-toolchain.toml`; GPUI publishes no MSRV, so
  the pin names the compiler the workspace is validated against.
- Desktop GUI is GPUI + GPUI Kit (`gpui-kit = "=1.2.0"`). Do not add another
  desktop toolkit, WebView, Electron, Tauri, Node or Python runtime. CLI and
  daemon code must not link GPUI.
- `patches/accesskit_macos` is a vendored copy of accesskit_macos 0.26.3 with
  the teardown fix from upstream 0.27.2 (accesskit PR #835). Without it, closing
  any window on a Touch Bar Mac aborts the process: GPUI's macOS backend pins
  `^0.26`, and 0.26.3 restores the content view's class while AppKit's Touch Bar
  key-value observer still subclasses it. Delete the patch and the
  `[patch.crates-io]` entry once GPUI moves to accesskit_macos 0.27.
- Window creation is asynchronous: `gpui_kit::open_window` returns a `Task`, and
  dropping it before it resolves cancels the window. `main_window::open` and the
  `*_window::show` functions own that task, so a view never holds one.
- Directory name mirrors package name: `crates/<x>` is `panban-<x>`.
  Refer to a crate by its path, not by a nickname.
- Dependency direction: `apps/desktop -> {ui, state, client}` and
  `apps/terminal -> {cli, client, daemon}`. `cli`/`state` consume
  `client`; `client -> {protocol, ipc}` and, on Windows, `platform` for detached
  daemon launch; `daemon -> {service, protocol, ipc}`;
  `service -> {core, storage, watchlist, chart}`. `core -> {watchlist, chart}` and
  `storage -> {watchlist, chart, core}`; `eastmoney`/`sina` implement
  `MarketData` and share `panban-http`. `core` never depends on a transport.
  Provider factories are installed only at the daemon entry; `Service` constructs
  each source at most once and owns its lifetime, HTTP throttle and caches.
  `platform` must not depend on GPUI; it adopts a window through
  `raw-window-handle`.
- `panban-ui` is views only: it does not depend on `storage`, `updater` or a
  transport. The daemon owns shared SQLite and HTTP state; `state` owns only
  Desktop interaction, updater and the atomically-written `desktop.json`. A view
  that needs a window-level action (rebuild the floating window, open settings)
  asks for it with `UiRequest` and lets the view perform it.
- Prefer GPUI Kit's semantic controls over clickable `div`s: its menus, tabs,
  button groups and command palette own focus, keyboard navigation, dismissal
  and virtualization. Reserve custom elements for domain behavior such as the
  watchlist drag interaction and financial charts. Keep `render` declarative;
  apply native window changes from lifecycle observers or explicit requests.
- `state` may apply OS-level window attributes (always-on-top, opacity,
  click-through) through the `NativeWindow` its `shell` module owns. The
  adopted window is one value there (native handle + GPUI handle + id), so the
  three cannot disagree. `state` must never create, destroy, move or lay out a
  window: those go through `UiRequest` and the view.
- GPUI owns window creation, rendering, layout, dragging, resizing and geometry.
  `platform` only carries always-on-top, whole-window opacity, click-through,
  the remaining OS chrome (frameless title bar/rounded backdrop), detached daemon
  launch on Windows, the tray entry, the global hotkey and CLI entry registration.
  Do not add native drag/resize loops or a second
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
- A failed storage read is not empty data: make Desktop read-only or refuse
  daemon startup rather than seeding or overwriting older data. Window saved
  checkpoints advance only after the atomic Desktop file write succeeds; user
  changes use preview-versus-commit writes so slider movement does not persist
  per pointer event. The daemon is the only writer of shared SQLite; clients
  never fall back to direct storage when IPC is unavailable. Runtime database
  work uses Tokio's blocking pool without weakening transaction or revision
  ordering. Schema 3 is the migration baseline; published migrations are
  immutable, contiguous and one-way, and a multi-step upgrade takes one
  pre-migration backup and runs all steps in one transaction. A future schema is
  refused with an upgrade instruction; an unsupported old or unreadable schema is
  preserved with recovery guidance, never a reset suggestion. Reset is an
  explicit user action that must stop the daemon and hold the profile lock while
  deleting only the current profile's data; never reset automatically after a
  read or schema error. Protocol compatibility is based on the protocol version
  and capabilities, not the app version; `Status`/`Ping` are the frozen probe
  and lifecycle operations require `client_version`. See
  `docs/versioning.md`.
- Every platform capability must be demonstrated on real hardware before it is
  called supported. macOS has been validated on real hardware. On Windows only
  the 8 rows with a dated Result in `docs/windows-validation.md` are recorded
  (2026-12-19/20/27); every other row is unverified, so do not describe Windows
  support more strongly than that table allows. Windows updates stage the
  existing per-user Inno Setup installer; any install or relaunch change must
  pass the update rows in `docs/windows-validation.md` before release.

## Commands

Run these before calling a change done; CI runs the same set.

```bash
cargo check --workspace --all-targets                 # fast feedback
cargo test --workspace                                # unit + daemon integration tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
./scripts/arch-guard.sh                               # layering rules, ~1s
```

```bash
cargo build -p panban-terminal                        # Desktop's daemon helper
PANBAN_MOCK=1 cargo run                               # Desktop with deterministic mock data
PANBAN_MOCK=1 cargo run -p panban-terminal -- quote 600519 --watch # CLI watch + daemon
cargo check -p panban-platform --target x86_64-pc-windows-msvc   # Windows code, compile only
```

CI adds `--locked`; use it when the dependency graph matters.

## Documentation

- [docs/architecture.md](docs/architecture.md) — the layers, the invariants,
  where each is enforced.
- [docs/versioning.md](docs/versioning.md) — app/protocol/schema versions,
  daemon compatibility, migrations and update recovery.
- [docs/windows-validation.md](docs/windows-validation.md) — what "supported"
  means on Windows, and what is still unimplemented.
- [docs/eastmoney-api.md](docs/eastmoney-api.md) — what the Eastmoney endpoints
  actually returned.
- [RELEASING.md](RELEASING.md) — the one path from a commit to a published
  build.

One fact, one home: if a change needs the same edit in two documents, one of
them should have been a link.
