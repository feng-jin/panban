# Architecture

> Reader: anyone changing code under `crates/`.
> Read it before: adding a crate, a capability, or a module boundary.
> Last verified: 2026-12-04.

A map of the crates, the invariants that hold them together, and where each one
is enforced.

## Layers

```
apps/desktop          entry: logging, single instance, provider factory, run()
  |
panban-ui            GPUI views. No storage, no transport, no updater.
  |                  3 windows + one shared shell (window_shell.rs) + drag policy
panban-state          the only mutable state, split by domain:
  |                    quotes    poll loop, feed health, data-source switch
  |                    watchlist rows, ordering, selection, search
  |                    detail    selected symbol, tab, the two loaded series
  |                    settings  what the user can change, what survives restart
  |                    shell     adopted windows, frame, UiRequest queue
  |                    update    the update channel's application side
  |
  +--> panban-core       Quote, FeedHealth, MarketData, trading clock
  +--> panban-chart      IntradayData / KlineData + normalisation
  +--> panban-watchlist  Symbol / Market / Board, ordering rules
  +--> panban-storage    SQLite (watchlist, settings, window, caches)
  +--> panban-updater    manifest, signature, installer
  +--> panban-platform   tray, hotkey, window attributes, single instance

panban-eastmoney --+
panban-sina      --+--> panban-http   one throttled, retrying client
```

`crates/<x>` is `panban-<x>`; the arch guard fails when it is not.

## Invariants, and where they are enforced

| Invariant | Enforced by |
| --------- | ----------- |
| A view cannot reach SQLite, HTTP or the updater | `panban-ui` has no such dependency, so it does not compile |
| `core` never sees a transport | `panban-core` has no HTTP dependency; providers implement `MarketData` from outside |
| `platform` never sees GPUI | `panban-platform` depends on `raw-window-handle`, not `gpui-kit` |
| A view has no platform branches | no `#[cfg(target_os)]` in `crates/ui`; the guard greps for it |
| The adopted window has one owner | `shell::MainWindow` holds the native handle, the GPUI handle and the id; there is no state where one exists without the others |
| The state cannot open a window | `Shell` has no `open`; window-level actions are `UiRequest`s the view performs |
| A slow refresh cannot erase good quotes | `QuoteBook::apply` merges and keeps rows a refresh did not return |
| Stale async responses are dropped | a `generation` counter per search and per detail load |

`scripts/arch-guard.sh` checks the structural rows; it runs in CI and reads
*direct* dependencies only, because that is the edge that decides whether a
lower layer can be called at all.

## Adding something

- **A quote field or a rule** — `panban-core` (model and rules), then the UI.
- **A data provider** — a new crate implementing `MarketData`, one arm in the
  factory in `apps/desktop/src/main.rs`, one variant in `DataSource`. Nothing
  else changes; the UI and the state never see a transport.
- **A window capability GPUI lacks** — a method on `WindowController` plus a
  macOS and a Windows implementation. A capability a platform cannot honour
  returns `Ok(())` and does nothing; the view must not branch.
- **A new user setting** — `AppSettings` + `StoredSettings` + a setter in
  `state/settings.rs` that applies, persists and republishes the tray menu.
- **A screen element** — a module under `crates/ui`; read state, emit
  `UiRequest` for anything window-level.

## Things this design deliberately does not do

- No second UI toolkit, WebView, Node or Python runtime.
- No provider abstraction beyond `MarketData`: the two providers differ in
  units, adjustment and encoding, and hiding that would hide a product fact.
- No `cargo`-level split of `state` into sibling types. The domains are modules
  on one entity because they share the same `Context`, and the fields stay
  private to the crate root so a child module can reach them.
- No native drag/resize loop. GPUI owns geometry; `platform` only adds
  always-on-top, opacity, click-through, chrome and the tray.

## Where the rest of the documentation lives

- [AGENTS.md](../AGENTS.md) — the rules, in the form a contributor (or an agent)
  must follow.
- [eastmoney-api.md](eastmoney-api.md) — what the Eastmoney endpoints actually
  returned.
- [windows-validation.md](windows-validation.md) — the checklist that decides
  when Windows may be called supported.
- [RELEASING.md](../RELEASING.md) — the one path from a commit to a published
  build.
