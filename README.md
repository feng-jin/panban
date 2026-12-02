# PanBan 盘伴

A lightweight A-share watchlist that lives on the desktop instead of taking
over the screen. Built with Rust, GPUI and GPUI Kit.

## Status

Phase 1 (desktop window foundation) is implemented and verified on macOS:

- frameless, rounded, frosted window with no native title bar
- always-on-top, per-window opacity, click-through ("mouse passthrough")
- drag from the custom title bar, resize from the bottom-right grip
- global shortcut `⌥⇧Space` (macOS) / `Ctrl+Shift+Space` (Windows) restores
  interaction when click-through is on
- menu bar (macOS) / notification area (Windows) entry with show, hide,
  restore-interaction and quit
- multi-display placement

Quotes, watchlist management, charts and persistence arrive in later phases;
the window still shows a capability panel rather than market data.

Windows code is written and type-checked with
`cargo check --target x86_64-pc-windows-msvc -p panban-platform`, but has not
been run on Windows hardware.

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
