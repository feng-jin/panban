# Changelog

All notable changes to PanBan. Generated from conventional commits by
[git-cliff](https://git-cliff.org); the release notes for a tag are the same
section, trimmed.
## [0.11.3] - 2026-12-31

### Fixed

- **desktop**: Harden state, charts, settings and menus

## [0.11.2] - 2026-12-30

### Added

- **versioning**: Decouple protocol compatibility from app version

### Documentation

- **readme**: Clarify preview limits and data boundaries

### Fixed

- Correct quote data and harden daemon lifecycle
- **deps**: Update zbus and zvariant for RustSec advisories
- **ipc**: Retry Windows reset deletion while the daemon exits

## [0.10.2] - 2026-12-28

### Added

- **storage**: Migrate schema 3 databases to schema 4

### Fixed

- **ui**: Color flat candles by previous close
- **client**: Replace a stale daemon on version mismatch

## [0.10.1] - 2026-12-27

### Added

- **reset**: Add explicit local data reset

## [0.10.0] - 2026-12-27

### Added

- **search**: Reuse Eastmoney suggestions for stocks and indices

### Changed

- Unify data flows and simplify application state

### Documentation

- **windows**: Record transactional update validation
- **readme**: Simplify user guide and add screenshots

### Fixed

- **ci**: Stabilize cross-platform validation

## [0.9.1] - 2026-12-27

### Fixed

- **updater**: Make updates transactional across platforms
- **updater**: Validate windows setup with powershell file

## [0.9.0] - 2026-12-26

### Added

- **desktop**: Polish adaptive windows and chart interactions

## [0.8.0] - 2026-12-24

### Added

- **desktop**: Add compact quote layouts and grouped settings

### Fixed

- Harden agent CLI contract and state lifecycle
- **quotes**: Keep cached prices out of live poll results

## [0.7.1] - 2026-12-21

### Fixed

- **storage**: Retry busy database initialization

## [0.7.0] - 2026-12-20

### Added

- Upgrade GPUI Kit to 1.0 and put the view layer on the framework's terms
- Add daemon-backed CLI and TUI clients
- Let desktop manage the cli
- Refine desktop watchlist and settings interactions

### Changed

- Unify desktop around daemon snapshots

### Documentation

- Record verified Eastmoney chart responses
- Record Windows daemon validation
- Record Windows 0.6.0 data preservation
- Record desktop cli and update validation

### Fixed

- Harden release preflight and dry-runs
- Restrict release key ACL on Windows
- Make Windows installer diagnostics actionable
- Create valid Windows terminal ZIPs
- Keep Windows pipe listener alive across cancellation
- Align Linux terminal asset names
- Detach Windows daemon from captured stdio
- Honor PANBAN_PROFILE in terminal clients
- Refresh new symbols outside trading hours
- Satisfy Windows lint for daemon launch
- Apply kline limits to cached responses
- Allow migration dry-run beside daemon
- Launch Windows daemon without inherited handles
- Always release daemon subscriptions
- Make JSON output encoding-independent
- Preserve custom profile across updates
- Generate release notes before tagging
- Remember resized main window across rebuilds
- Coordinate helper updates with active clients
- Make helper update draining atomic
- Handle terminal key releases and initial quotes
- Expose settings and restore terminal snapshots
- Keep desktop cli controls accessible
- Document cli commands and agent contracts

## [0.5.1] - 2026-12-08

### Added

- **chart**: Show the session in progress on the daily chart

### Fixed

- **deps**: Serde_json 1.0.157 for RUSTSEC-2026-0649 and RUSTSEC-2026-0650

## [0.5.0] - 2026-12-05

### Added

- **updater**: Align in-app updates on macOS and Windows

## [0.4.0] - 2026-12-05

### Added

- **ui**: Refine desktop interactions, persistence and charts

## [0.3.2] - 2026-12-04

### Added

- **ui**: The window is a list, and nothing else
- **ui**: Reach add-stock from the tray
- **ui**: Adding a stock starts where the pointer already is
- **ui**: Two menus, one owner each
- **ui**: Put remove back on the row, and keep the search results after adding
- **ui**: Make the add-a-stock palette look like a trading app's search
- **ui**: One palette that matches the app, with + and − on every row
- **ui**: The palette is a list of actions, not a quote board
- **ui**: One header for every dialog, and Escape everywhere

### Changed

- **ui**: Name the strip, and build every choice row the same way
- **ui**: The list has two gestures, and adding has its own window

### Fixed

- **ui**: Keep the chrome out of the way, and fix why it kept vanishing
- **ui**: Stop the hover chrome from moving the list
- **ui**: Remember where the detail window sits
- **state**: The new test clones a Copy value
- **ui**: Line the search field up with the rows under it
- **ui**: An empty field says nothing in the results area

## [0.3.1] - 2026-12-04

### Added

- **ui**: Strip the header down to a drag handle
- **ui**: Three display styles instead of one palette

### Fixed

- **ci**: Gate a release commit on the commit that actually ran CI

## [0.3.0] - 2026-12-04

### Added

- **core**: Name the opening and closing call auctions
- **core**: Call out the after-hours fixed-price session

### Changed

- Split state into modules and guard the crate layering
- **ui**: Split the floating window into its surfaces
- **state**: Poll only while the market is open

### Documentation

- Point the README at the released version
- Add an architecture map
- Record the Windows validation
- Trim the README to intro, install and features
- Give each document a reader and a way in

### Fixed

- **chart**: Keep a lunch-break sample on the 11:30 slot
- **state**: Pace the quote loop by the trading session
- **logging**: Rotate the log while it runs, not only at startup

## [0.2.1] - 2026-12-04

### Documentation

- **release**: Note why a tag build is always cold

### Fixed

- **ci**: A real audit job, a patched signature crate, and artifact isolation
- **ui**: Keep the dragged window height through watchlist changes
- **window**: Raise the settings panel above the frontmost app

### Reverted

- **ci**: A shared cache cannot reach a tag build

## [0.2.0] - 2026-12-03

### Added

- **ui**: New icon set plus a redesigned tray menu and settings panel
- **app**: File logging, a panic hook and a single-instance guard

### Changed

- One HTTP stack for both quote providers
- **ui**: One window shell, and the drag state in its own module
- Application state leaves the view crate
- **ui**: Shared row blocks and a spacing/type scale

### Documentation

- **changelog**: Record the state/http split, row blocks and width memory

### Fixed

- **chart**: Keep the newest sample when a provider repeats a timestamp
- **eastmoney**: Keep partial batch quotes instead of failing the refresh
- **chart**: Map the intraday axis through the visible session window
- **quote**: A symbol with no trade shows -- instead of -100%
- **ui**: Honest update affordance, throttled sliders, validated frames

## [0.1.3] - 2026-12-03

### Fixed

- **windows**: Drop removed winresource version API

## [0.1.2] - 2026-12-03

### Added

- Search as a full page and a per-user Windows installer
- **search**: Dismiss the page from the input's Escape action
- **platform**: One keyboard source, routed by the application
- **watchlist**: Reorder rows from the context menu
- **chart**: Intraday always spans the full trading session
- **platform**: Pointer events join the same native monitor
- Compact watchlist and safer window interactions

### Changed

- **platform**: One begin_move entry point for all windows
- **platform**: Keep only the input the app truly needs

### Fixed

- **platform**: Drag windows manually on Windows
- **search**: Clear the field whenever the search page opens
- **window**: Use the native drag on macOS again

### wip

- **search**: Give the search overlay an id and opaque background

## [0.1.0] - 2026-12-02

### Added

- **platform**: Phase 1 window foundation with native macOS controls
- **ui**: Watchlist, search, stock detail charts and settings
- **quotes**: Eastmoney provider, SQLite persistence and app packaging
- **quotes**: Switchable Eastmoney/Sina data source in settings
- **ui**: Compact widget window and inline stock detail
- **ui**: List and chart share one fixed window
- **ui**: Collapsible chart pane and tighter 272pt layout
- **ui**: Resizable list with a chart docked to its bottom edge
- **ui**: List-only main window with a small detail popup
- **ui**: Two-row scrolling watchlist viewport
- **ui**: Wheel scrolling for the watchlist
- **detail**: Two-row footer with previous close, average and amplitude
- **detail**: Separate data strips for intraday and daily K
- **ui**: Allow a much smaller list window
- **settings**: Independent opacity for the detail window
- **updater**: Manifest and version comparison for the update channel
- **updater**: Verify manifest signatures and asset checksums
- **updater**: Fetch, verify and download an update
- **settings**: Check for updates from the settings window
- **release**: One script builds, manifests and signs a release
- **updater**: Installer abstraction with a macOS implementation
- **settings**: Download and install an update from the popup

### Changed

- **ui**: Drop the dead chart state and centralise layout metrics
- **ui**: Whole-row list offsets instead of pixel scrolling
- **ui**: Native scrollable list between fixed header and footer

### Documentation

- Note the SQLite location

### Fixed

- **ui**: Fit settings content, default to Sina, honest passthrough state
- **ui**: Keep the watchlist fixed when the chart expands
- **platform**: Keep the top-left corner when the window grows
- **ui**: Selection, adaptive height and a smaller footprint
- **ui**: Account for splitter gap and body padding in window height
- **ui**: Detail window could never shrink; list scrolls again
- **ui**: List fills the window and the row menu flips near the bottom
- **ui**: Volume bars follow tick direction, footer reads as a footer
- **ui**: Pin the footer to the bottom of the window
- **ui**: Adding or deleting no longer resets the window size
- **detail**: Popup follows always-on-top and its tooltip stops covering the plot
- **detail**: Drop the floating hover card
- **detail**: Crosshair now sits under the cursor
- **detail**: Header shows day-to-date volume, not the last bar's
- **detail**: Drop the constant amplitude and the empty K amount

<!-- generated by git-cliff -->
