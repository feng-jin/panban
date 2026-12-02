# PanBan 盘伴

A lightweight A-share watchlist that lives on the desktop instead of taking
over the screen. Built with Rust, GPUI and GPUI Kit.

## Status

Phase 1 (desktop shell) and Phase 2 (complete UI on mock data) are implemented
and verified on macOS:

- frameless, rounded, frosted floating window with no native title bar
- always-on-top, per-window opacity, click-through ("mouse passthrough")
- drag from the custom title bar, resize from the bottom-right grip
- global shortcut `⌥⇧Space` (macOS) / `Ctrl+Shift+Space` (Windows) restores
  interaction; the menu bar (macOS) / notification area (Windows) entry offers
  show, hide, restore and quit
- watchlist with A-share colour rules, search by name or code, add, delete via
  the right-click menu, and an empty state
- detail window with an intraday chart (price, average line, previous close,
  volume) and a daily-K candlestick chart, crosshair tooltips, wheel zoom and
  drag panning; one detail window is reused per selection
- settings window with always-on-top, click-through, opacity, shortcut state
  and data status

Market data is still the deterministic mock (`panban-core::mock`) and the
watchlist lives in memory: persistence and the Eastmoney provider are Phase 3
and 4 work. The window says so in its footer ("行情" status) and the mock is
never presented as a real quote.

Windows code is written and type-checked with
`cargo check --target x86_64-pc-windows-msvc -p panban-platform`, but has not
been run on Windows hardware yet.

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

## Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

Windows-specific compile check (needs the Windows target installed):
`rustup target add x86_64-pc-windows-msvc`, then
`cargo check --target x86_64-pc-windows-msvc -p panban-platform`.

## Layout

```text
apps/desktop        binary: logging, GPUI bootstrap, window creation
crates/platform     native window/tray/hotkey layer (AppKit, Win32); no GPUI
crates/app-ui       GPUI views, chart drawing, design tokens
```
