# PanBan 盘伴

A lightweight A-share watchlist that lives on the desktop instead of taking
over the screen. Built with Rust, GPUI and GPUI Kit.

## Status

V1 features implemented and verified on macOS (Apple Silicon):

- floating, frameless, frosted watchlist window with rounded corners; its
  height hugs the content (header + rows + footer) while the width stays
  resizable
- always-on-top, window opacity and click-through; the title bar is dragged
  with GPUI's own window move (the OS move on Windows), not a native drag loop;
  a drag lock in settings freezes the window in place
- global shortcut `⌥⇧Space` (macOS) / `Ctrl+Shift+Space` (Windows) restores
  interaction; the menu bar (macOS) / notification area (Windows) entry shows the
  watchlist status, a show/hide toggle, checkable 始终置顶 / 点击穿透 / 锁定位置
  switches, settings, check-for-updates and quit; Escape closes the search/menu/cancels a drag,
  then hides the floating window; Cmd+W (Ctrl+W on Windows) hides it
- watchlist with A-share colour rules, search by name or code (live Eastmoney
  search), add, drag-to-reorder with a lifted preview, insertion line and a
  short settle animation (edge auto-scroll included; 上移/下移 also in the
  right-click menu), delete, empty state
- a compact floating watchlist; clicking a row selects it and opens (or
  focuses) the separate detail window with intraday and daily-K tabs, a
  crosshair, pan and zoom. The right-click menu also opens the detail window
  for a specific stock
- settings panel grouped into 窗口 (topmost, click-through, compact, drag lock,
  window/detail opacity), 启动与刷新 (launch at login, 3/5/10/30 s cadence),
  行情 (东方财富 / 新浪财经) and 快捷键, with an About line for version and
  updates; Escape closes it
- SQLite persistence for watchlist, settings, window position/size and quote
  caches, restored on restart
- feed health states: 正常 / 延迟 / 陈旧 / 已断开 / 休市, with a 15s poll while
  the window is hidden instead of 3s

### Verification status

macOS (Apple Silicon), 2026-12-03: window creation/rendering, Escape handling,
hide/show, the global-hotkey wake path, always-on-top on/off, window opacity,
click-through, watchlist drag-to-reorder (insertion line, FLIP settle, edge
auto-scroll, persisted across restart), the compact/standard floating-window
profiles (live resize, persisted), and the settings/detail windows were
exercised end to end.

Still verify by hand: native title-bar dragging, tray menu actions, multiple
Spaces / full-screen apps, and Chinese IME composition. Windows code is
compile-checked but not run there.

Market data comes from one of two providers, selectable in settings and
persisted: Sina Finance (`crates/sina`, the default) or Eastmoney
(`crates/eastmoney`). Sina is the fallback for networks where Eastmoney's quote
edge is unreachable; it returns unadjusted prices and daily bars without an
amount.

Sina was verified end to end from this machine: snapshot quotes, the search
suggest endpoint, 1-minute bars (used as the intraday chart) and daily bars all
render in the app. Caveats: first intraday bar is 09:31, daily volume arrives as
shares (converted to lots), and there is no adjustment parameter.

Eastmoney's public endpoints (`crates/eastmoney`) were verified as follows:

- stock search (`searchapi.eastmoney.com/api/suggest/get`) — verified, used by
  the running app
- realtime single quote (`push2.eastmoney.com/api/qt/stock/get`) — verified,
  including the live prices shown in the app once

Batch quotes, intraday (`trends2`) and daily K (`kline`) parsing is implemented
from the documented response contracts but could **not** be verified end to end:
the quote edge (`push2*.eastmoney.com/api/qt/*`) drops this network's requests
most of the time (empty replies, HTTP 000) and only occasionally answered. Those
three paths validate every column and fall back to the verified single-quote
endpoint when a batch response does not match, and the UI shows an explicit
error with a retry button instead of pretending to have data. Re-verify them
with `cargo run -p panban-eastmoney --example probe` on a network that can reach
the endpoints, and record the real fixtures in `docs/eastmoney-api.md`.

Windows code is written and type-checked
(`cargo check --target x86_64-pc-windows-msvc -p panban-platform`) but has not
been run on Windows hardware.

## Install / run

macOS app bundle:

```bash
./scripts/bundle-macos.sh
open dist/PanBan.app
```

The bundle is ad-hoc signed; distribution needs a Developer ID certificate and
notarisation, otherwise Gatekeeper blocks a first download. The Windows
installer is unsigned, so SmartScreen warns until an Authenticode certificate is
used.

Windows (built in CI) ships a single artifact: the Inno Setup installer
`PanBan-<version>-setup.exe`. It is also the in-app update payload, so there is
no separate portable exe to keep in sync. The installer is per-user (under
`LocalAppData`, no elevation) and the release build uses the GUI subsystem, so
launching it never opens a console window.

The in-app installer is macOS-only for now: on Windows the settings panel checks
for a new version and points at the release page instead of offering an install
it cannot perform.

## Requirements

- Rust 1.100.0 (pinned in `rust-toolchain.toml`; GPUI 0.3.15 needs
  `str::trim_prefix`, stabilised in 1.100)
- macOS 13+ on Apple Silicon or Intel, or Windows 10/11 x86_64
- No system SDK beyond the stock Xcode command line tools on macOS

## Run

```bash
cargo run -p panban
```

Logs go to `~/Library/Logs/PanBan/panban.log`
(`%LOCALAPPDATA%\PanBan\logs` on Windows) and to stderr; the file rotates once
past 5 MB and a panic is recorded there before the process exits. Raise detail
with `RUST_LOG=debug`.

A second launch focuses the running window instead of starting another copy
(one tray item, one hotkey, one writer on the database).

State is persisted in SQLite at `~/Library/Application Support/PanBan/panban.sqlite3`
(macOS) or `%APPDATA%\PanBan\panban.sqlite3` (Windows):

| table | contents |
|---|---|
| `watchlist` | code, market, name, order, added time |
| `settings` | always-on-top, opacity 50–100%, click-through, detail opacity 50–100%, compact mode, drag lock, refresh cadence, launch-at-login, data source |
| `window_state` | main/detail window position and size |
| `intraday_cache` / `kline_cache` | last successful series with TTL and payload version |

Quotes themselves are not stored; only these caches, so a restart starts from
the cached series and refreshes immediately.

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`PANBAN_MOCK=1 cargo run -p panban` runs the UI against deterministic mock
quotes instead of the network.

Windows-specific compile check (needs the Windows target installed):
`rustup target add x86_64-pc-windows-msvc`, then
`cargo check --target x86_64-pc-windows-msvc -p panban-platform`. That crate
holds every `cfg(windows)` line the app has (window, tray, hotkey, single
instance).

The rest of the workspace cannot be cross-checked from macOS: `gpui-pre`'s build
script runs `llvm-rc` for its Windows manifest, and neither the stock toolchain
nor `cargo xwin` provides it without a separate LLVM install. The `windows` job
in `build.yml` lints and tests the whole workspace on Windows, which is the
authoritative check.

`cargo audit` runs in CI; Dependabot opens weekly cargo updates.

## Releasing

Releases are cut from conventional commits, in one path:

```bash
scripts/bump.sh 0.2.0
```

That bumps `Cargo.toml`, regenerates `CHANGELOG.md` with `git-cliff`, commits,
tags and pushes. The tag starts `.github/workflows/release.yml`, which builds the
three artifacts, writes `SHA256SUMS` and the signed update manifest, verifies the
signature against the key compiled into the app, and publishes a draft-then-live
GitHub release. See [RELEASING.md](RELEASING.md) for the secrets it needs, how to
re-run a failed publish, and how to roll back.

## Icons

Sources live in `assets/`. `icon.svg` is the 1024px app icon (824px rounded
square on Apple's grid), `icon-small.svg` is the bolder variant used by the
16px and 20px Windows frames, and `menubar.svg` is the macOS status item
template — black shapes only, so AppKit recolours it for light and dark menu
bars.

After editing an SVG, re-export `icon.png` / `icon-small.png` at 1024px with a
transparent background and run:

```bash
./scripts/make-icons.sh
```

which writes `icon.icns` (10 slots), `icon.ico` (9 frames: 16, 20, 24, 32, 40,
48, 64, 128, 256) and `menubar.pdf` (vector, transparent). The Windows
executable gets its icon from `icon.ico` through `apps/desktop/build.rs`; the
status item reads `Contents/Resources/menubar.pdf` and falls back to the text
title `盘` when the bundle does not contain it.

`cargo run` produces a bare executable with no bundle, so `platform::app_icon`
and the status item fall back to the artwork compiled into the binary
(`include_bytes!` of `assets/icon.png` and `assets/menubar.pdf`), which keeps a
development run looking like the shipped app. A bundle copy still wins when it
exists.

## Layout

```text
apps/desktop        binary: logging, GPUI bootstrap, provider selection
crates/platform     minimal native layer (AppKit, Win32): topmost, opacity,
                    click-through, tray, global hotkey and the single-instance
                    guard; no GPUI, and no view reaches into AppKit/Win32
crates/app-ui       GPUI views only: windows, chart drawing, design tokens,
                    drag state; depends on state, not on SQLite or HTTP
crates/app-state    application state: watchlist, quotes, feed health, settings,
                    persistence, update flow; queues UiRequest for the views
crates/app-core     models, feed health rules, trading clock, MarketData contract
crates/http         shared throttled HTTP client (runtime, retry, TLS)
crates/eastmoney    Eastmoney provider (implements MarketData)
crates/sina         Sina provider (implements MarketData)
crates/watchlist    Symbol/market rules and the watchlist
crates/chart-data   chart models, sanitising, viewport maths
crates/storage      SQLite migrations, watchlist/settings/window/cache
crates/updater      manifest, signature and the platform installer
```

Dependencies point in one direction: views depend on state, state depends on
storage/providers/platform, and `app-core` depends on no transport. That is what
keeps "the UI never performs I/O" true rather than aspirational.
