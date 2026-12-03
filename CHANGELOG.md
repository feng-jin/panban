# Changelog

All notable changes to PanBan. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
`MAJOR.MINOR.PATCH` tags (`v0.1.3`).

## [Unreleased]

### Fixed

- Charts keep the newest sample when a provider repeats a timestamp; the K-line
  and intraday tests now assert the surviving values instead of only the
  timestamps.
- The Sina snapshot fixture is a verbatim capture, so the parser test exercises
  the real field layout (including the variable tail on Beijing listings).
- A missing row in Eastmoney's batch response no longer discards the quotes that
  did arrive; only the missing symbols are retried one by one.
- Intraday zoom and pan now move the data: the viewport is measured in session
  slots, and the grid, time labels and hover sampling share that axis.
- Switching stocks resets the chart viewports; the crosshair clears when the
  pointer leaves the chart; the K-line change is quoted against the previous
  close.
- A suspended symbol shows `--` instead of `-100.00%` with a red row.
- Search drops the previous query's results when the text changes, so Enter
  cannot add a stock the user is no longer looking at.
- Sliders write to SQLite once, on release, instead of on every pointer move.
- The detail window rejects a saved frame that no longer lands on a display.
- The drag lock holds on Windows: the native drag region is only registered
  while the window is unlocked.
- macOS updates relaunch through a detached shell after exit, so the app comes
  back with the new build.

### Changed

- Logs go to `~/Library/Logs/PanBan/panban.log` (`%LOCALAPPDATA%\PanBan\logs` on
  Windows) as well as stderr, with a panic hook and 5 MB rotation.
- The default log filter keeps dependency warnings (`info,panban=debug`).
- A second launch focuses the running instance instead of starting a twin.
- SQLite waits up to 2 s for a contended write instead of dropping it.
- reqwest uses native-tls (Security.framework / Schannel) everywhere, so the
  workspace no longer builds aws-lc-rs and cross-checks for Windows work again.
- Windows no longer offers an in-app install it cannot perform; the panel says a
  manual download is required.
- Release: the arm64 bundle is built by `scripts/bundle-macos.sh` (correct
  `Info.plist` version), the manifest signature is verified against the key
  compiled into the app, and a missing signing key fails the job.
- CI: `--locked`, a Windows lint/test step, `cargo audit`, Dependabot, a
  toolchain guard and per-ref concurrency.
- The macOS deployment target is pinned to 13.0 to match `Info.plist`.

### Added

- `LICENSE` (MIT) and this changelog.
- Single-instance guard, file logging and a panic hook.
- `scripts/verify_manifest.py` for checking a release signature.
- `panban-state`: the application state (watchlist, quotes, feed health,
  settings, SQLite, providers, updates) is its own crate. `panban-ui` now holds
  views only and cannot reach storage or a transport.
- `panban-http`: one throttled client, runtime and retry policy shared by both
  quote providers.
- Integration tests for a refresh cycle and the provider contract.
- A spacing rhythm and semantic type roles in `theme`, and shared row blocks
  used by the watchlist, the drag preview and search results.

### Changed

- Windows ships one artifact: the Inno Setup installer. It is also the in-app
  update payload, so the separate portable exe/zip is gone and `updates.json`
  points at the installer.
- The Windows release build uses the GUI subsystem, so launching it from Explorer
  no longer flashes a console window; debug builds keep the console for logs.
- `scripts/release.sh` was removed: releases go through `scripts/bump.sh` and the
  tag-triggered workflow, so there is one path instead of two.
- Window chrome (frameless adoption, rounded backdrop, title bar) lives in
  `window_shell` instead of three copies.
- The row drag state lives in `drag::DragState`.
- Switching density restores the width last used in that profile instead of the
  preset, so a custom width survives the round trip.

## [0.1.3] - 2026-12-03

### Fixed

- Windows: dropped the removed `winresource` version API.

## [0.1.2] - 2026-12-03

### Added

- Compact watchlist profile and safer window interactions.
- Pointer events share the native monitor; one `begin_move` entry point.
- Watchlist reordering from the context menu.

### Fixed

- Native dragging on macOS again; the search field clears when the page opens.

## [0.1.1] - 2026-12-03

### Changed

- Version bump for the first in-app upgrade test.

## [0.1.0] - 2026-12-03

### Added

- Floating A-share watchlist window (GPUI + GPUI Kit), always-on-top, opacity,
  click-through, drag lock and a global shortcut.
- Detail window with intraday and daily K charts, crosshair, pan and zoom.
- Settings panel, menu-bar/tray entry, launch at login.
- Eastmoney and Sina quote providers behind the `MarketData` contract.
- SQLite persistence and the signed update channel.
