# PanBan 盘伴

A lightweight A-share watchlist that lives on the desktop instead of taking
over the screen. Built with Rust, GPUI and GPUI Kit.

## Status

V1 features implemented and verified on macOS (Apple Silicon):

- floating, frameless, frosted watchlist window with rounded corners; its
  height hugs the content (header + rows + footer) while the width stays
  resizable
- always-on-top, window opacity, click-through, custom drag and resize grip
- global shortcut `⌥⇧Space` (macOS) / `Ctrl+Shift+Space` (Windows) restores
  interaction; the menu bar (macOS) / notification area (Windows) entry offers
  show, hide, restore and quit
- watchlist with A-share colour rules, search by name or code (live Eastmoney
  search), add, delete via the right-click menu, empty state
- one compact 272x372 window holds the watchlist and the chart of the selected
  stock at the same time; clicking a row only swaps the chart, so nothing
  jumps. The chart can be collapsed to a 272x194 list-only strip with the
  header toggle (remembered across restarts); the standalone zoom/pan detail
  window stays in the right-click menu
- settings window (topmost, click-through, opacity, shortcut state, feed status,
  and the 东方财富 / 新浪财经 data-source selector)
- SQLite persistence for watchlist, settings, window position/size and quote
  caches, restored on restart
- feed health states: 正常 / 延迟 / 陈旧 / 已断开 / 休市, with a 15s poll while
  the window is hidden instead of 3s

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

The bundle is ad-hoc signed; distribution needs a Developer ID certificate.
Windows (built in CI) ships `PanBan.exe` from `cargo build --release --bin panban`.

## Requirements

- Rust 1.100.0 (pinned in `rust-toolchain.toml`; GPUI 0.3.15 needs
  `str::trim_prefix`, stabilised in 1.100)
- macOS 13+ on Apple Silicon or Intel, or Windows 10/11 x86_64
- No system SDK beyond the stock Xcode command line tools on macOS

## Run

```bash
cargo run -p panban
```

Logs go to stderr; raise detail with `RUST_LOG=debug`.

State is persisted in SQLite at `~/Library/Application Support/PanBan/panban.sqlite3`
(macOS) or `%APPDATA%\PanBan\panban.sqlite3` (Windows):

| table | contents |
|---|---|
| `watchlist` | code, market, name, order, added time |
| `settings` | always-on-top, opacity, click-through, data source |
| `window_state` | main window position and size |
| `intraday_cache` / `kline_cache` | last successful series with TTL and payload version |

Quotes themselves are not stored; only these caches, so a restart starts from
the cached series and refreshes immediately.

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`PANBAN_MOCK=1 cargo run -p panban` runs the UI against deterministic mock
quotes instead of the network.

Windows-specific compile check (needs the Windows target installed):
`rustup target add x86_64-pc-windows-msvc`, then
`cargo check --target x86_64-pc-windows-msvc -p panban-platform`.

## Layout

```text
apps/desktop        binary: logging, GPUI bootstrap, provider selection
crates/platform     native window/tray/hotkey layer (AppKit, Win32); no GPUI
crates/app-ui       GPUI views, chart drawing, design tokens
crates/app-core     state, feed health, trading clock, MarketData contract
crates/eastmoney    Eastmoney HTTP provider (implements MarketData)
crates/watchlist    Symbol/market rules and the watchlist
crates/chart-data   chart models, sanitising, viewport maths
crates/storage      SQLite migrations, watchlist/settings/window/cache
```
