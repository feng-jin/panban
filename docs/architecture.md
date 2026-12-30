# Architecture

> Reader: anyone changing code under `apps/` or `crates/`.
> Read it before: adding a crate, a capability, or a module boundary.
> Last verified: 2026-12-30.

PanBan has two user interfaces over one user-local daemon. CLI and Desktop
consume the same operations; no client writes the shared SQLite database or
calls a market provider directly.

## Processes and layers

```text
apps/terminal          panban: CLI + daemon entry
  |
  +--> panban-cli      Clap, human/JSON/JSONL output, exit codes
  +--> panban-client   connect/auto-start, handshake, timeout, reconnect
  +--> panban-daemon   profile lock, IPC server, drain, process lifecycle

apps/desktop           panban-desktop: GPUI bootstrap, updater, bundled helper
  |
  +--> panban-ui       GPUI views
  +--> panban-state    Desktop interaction state and desktop.json
  +--> panban-client   the same daemon client

panban-protocol        typed requests, responses, events and IPC protocol version
panban-ipc             local UDS / Windows named pipe, bounded frames
panban-service         Service (one-shot operations) + Session (subscriptions)
  |
  +--> panban-core     Quote, FeedHealth, MarketData, provider capabilities, clock
  +--> panban-chart    IntradayData / KlineData + normalisation
  +--> panban-watchlist Symbol / Market / Board, ordering rules
  +--> panban-storage  current SQLite schema, revisions, scoped caches

panban-eastmoney --+
panban-sina      --+--> panban-http   one throttled, retrying client
```

`crates/<x>` is `panban-<x>`; the arch guard fails when it is not. It checks
complete direct-dependency allowlists for every crate and verifies that the
terminal has no transitive GPUI dependency. A new direct dependency fails until
its layer edge is explicitly approved in `scripts/arch-guard.sh`.

## Daemon ownership and lifecycle

- One daemon exists per user profile. `Profile::acquire_lock` is held for the
  entire process and is acquired before schema initialization, storage or IPC binding.
- Clients first connect, then optionally spawn the helper and wait for readiness.
  Windows uses `CreateProcessW` with handle inheritance disabled so the daemon
  cannot inherit a caller's captured pipe handles. The daemon writes a
  size-rotated `daemon.log` in the profile, and a failed startup (for example an
  incompatible schema) is recorded in `daemon.error` so the client can show the
  real reason instead of a generic connection failure. `daemon status` and
  `daemon stop` never start it; a manual stop marker prevents automatic restart.
  An explicit Desktop launch clears that marker.
- IPC uses a Unix domain socket on macOS/Linux and a named pipe on Windows. The
  profile runtime directory and endpoint are restricted to the current user.
  A connection has 30 seconds to send its first request, concurrent clients are
  capped, and a subscription write that cannot complete in five seconds is
  dropped and unsubscribed so a stalled reader cannot block updates.
- Requests carry `protocol_version`, `request_id` and typed operations. Writes
  use idempotent business keys; `base_revision` protects reorder based on an old
  snapshot. A write whose response is lost after the request was sent (a
  timeout or a dropped connection) is reported as `OutcomeUnknown`: the client
  does not know whether it landed, and the caller must re-read the state before
  retrying. Before the request is written, a connection failure keeps its own
  code (`Unavailable`, or `Timeout` while waiting for readiness) and a write
  cannot have committed; an explicit daemon error also stays that error.
- Business revisions persist. Event `sequence`, `subscription_id` and daemon
  `instance_id` belong to the runtime. Startup and subscription establishment
  return one atomic `DaemonSnapshot`; reconnect resets through a fresh complete
  snapshot rather than replaying an event log. Runtime provider capabilities are
  part of that snapshot, so Desktop does not duplicate source-specific rules.
- `Service` handles one-shot work. `Session` merges quote subscriptions by symbol
  and uses the shortest allowed interval. All clients see the same QuoteBook and
  FeedHealth. A one-shot query may reuse data satisfying its freshness policy.
  Each source is initialized at most once and retained by `Service`, so search,
  temporary queries and source switches share HTTP throttling and provider caches.
  Search defaults to the selected quote source unless a request overrides it.
  A weekday closure is inferred when the freshest provider timestamp still
  belongs to an earlier trading day during continuous trading; the session loop
  then reports the market closed and only probes occasionally instead of
  polling at the quote cadence. Only subscription polling may set that
  day-scoped inference (a one-shot query cannot), and the wait after each
  fetch is recomputed from the new session/failure state before sleeping.
- Desktop quote updates arrive only through daemon snapshots and subscription
  events. Polling, failure backoff and feed health belong to `Session`; Desktop
  only supplies its visibility-dependent subscription cadence.
- Shutdown rejects new work and drains accepted work with a five-second bound.
  Client lifecycle does not own the daemon. Both platforms stage an update
  without changing the running app. Before applying it, Desktop drops its own
  subscription, writes the stop marker to block a concurrent auto-start, and the
  daemon atomically refuses to stop while another subscription remains. A
  `Busy` refusal keeps the staged package and returns a retryable state; a
  failed installer handoff restores the previous daemon state and Desktop
  subscription. macOS swaps its bundle only after this handoff begins; a marker
  written by that replacement authorises the new build to remove the old bundle
  and staging directory, and only after a daemon with the new app version has
  returned its first snapshot. Without the marker a user-created `.app.old` is
  left alone, and a failed migration or first launch still has the previous
  app. Windows copies the previous executables into the update staging
  `previous` directory before running the installer and restores them if the
  installer fails.
- Compatibility is decided by IPC protocol, not app version. A client probes
  `Status` before an auto-starting request and replaces an idle daemon only when
  the daemon speaks an older protocol. A newer-protocol daemon is never stopped;
  an older client gets an explicit "upgrade this client" error. A same-protocol
  daemon from another app release keeps serving. The check is re-probed on every
  request and recorded against the daemon's `instance_id`. A daemon with active
  subscriptions is never stopped; the caller gets the same busy error as the
  update handoff. `Status` and `Ping` are the frozen probe answered for any
  protocol version. Lifecycle operations require `client_version`, so released
  `v0.10.2` clients cannot stop a newer daemon even when the protocol matches.
  A probe without `client_version` reports `daemon_version: "0.10.2"` so the
  released same-protocol client keeps using the daemon instead of replacing it;
  new clients send `client_version` and get the real version. See
  [versioning](versioning.md).

## CLI registration

Desktop can explicitly register the bundled CLI without copying it. macOS uses a
`~/.local/bin/panban` symlink to the app helper; Windows manages the current user's
PATH and broadcasts the environment change. Existing CLI installations are shown
as conflicts, replacement is explicit, and removal only touches this Desktop's
entry. Desktop updates keep the same helper version and registration path.

## Data ownership

| Data | Owner | Persistence |
| ---- | ----- | ----------- |
| Watchlist, shared source, refresh cadence | daemon | `panban.sqlite3` with domain revisions |
| Quote/chart caches | daemon | source/symbol/adjustment/trade-date-scoped tables |
| Desktop window geometry and native visual settings | `panban-state` | `desktop.json`, atomic temporary-file replacement |
| IPC endpoint, daemon lock and stop marker | daemon/client | profile `run/` and lifecycle files |

Shared writes use idempotent add/remove, revision-CAS reorder and field-level
settings updates. Desktop's six-second undo uses the idempotent
`watchlist.restore` operation to restore the item at its original position in one
daemon transaction; it is a Desktop interaction primitive, so the CLI exposes
add/remove/move instead. Cache writes reject older data and narrower history.
The service rejects an adjustment the provider does not support. Desktop has no
adjustment choice: its detail state falls back to the first adjustment the
source capabilities offer before requesting K-line data, and the view labels the
returned series with the adjustment actually used.
Chart responses carry source, fetch time, cache/stale state and an optional warning,
so a provider failure served from cache is visible to CLI and Desktop.
Chart background refreshes are session-gated and single-flight per series; a
selection does not fetch while no detail window exists. Each response is tied
to its generation, source and request token, so an older reply cannot land over
newer data.
Mock data is explicit and never silently replaces a provider failure in normal CLI use.

Desktop groups daemon source/capabilities, connection bookkeeping and quote data
into separate internal state values; views use read-only selectors. Runtime SQLite
operations execute on Tokio's blocking pool, while the existing Service lock
preserves business revision ordering. Cache retention is also applied by a
periodic maintenance task, not only at startup.

The current schema is installed once under `BEGIN IMMEDIATE`. `user_version` is
checked before WAL or any other write PRAGMA and checked again inside that
transaction. Existing databases follow the contiguous chain in
`crates/storage/src/migrations`: schema 3 is the baseline, and each published
step is immutable and writes its own target version. A multi-step upgrade takes
one `VACUUM INTO` backup next to the database, then runs every step in one
transaction. A newer schema is refused with an upgrade instruction; an
unsupported older or unreadable schema is preserved with recovery guidance,
never a reset suggestion. A failed migration rolls back and reports the backup
path. Protocol mismatches are refused at handshake except for the frozen
`Status`/`Ping` probe; non-probe operations require an exact protocol match.

An explicit reset writes the stop marker, stops and drains the daemon, then waits
for the profile lock. `Profile::reset_local_data` removes the SQLite main file and
sidecars, schema-migration backups, `desktop.json` and the startup error file
without opening the old schema. The client clears the stop marker after success;
the next open initializes an empty current database. Desktop disables its own
persistence before quitting so shutdown cannot recreate `desktop.json`. Reset
requires confirmation and never runs as an error fallback.

## GPUI view invariants

| Invariant | Enforced by |
| --------- | ----------- |
| Views have no direct SQLite, HTTP or updater dependency | complete `panban-ui` direct-dependency allowlist (`state` links the updater) |
| `core` never sees a transport | providers implement `MarketData` from outside |
| `platform` never sees GPUI | it depends on `raw-window-handle`, not GPUI |
| A view has no platform branches | no `#[cfg(target_os)]` in `crates/ui` |
| Every adopted window has one owner | `shell::AdoptedWindow` holds native handle, GPUI handle and id |
| The state cannot open a window | window-level actions are `UiRequest`s |
| A user-driven close cannot kill the process | close is deferred out of the AppKit display cycle |
| Touch Bar teardown remains safe | `patches/accesskit_macos` carries the upstream 0.27.2 fix |
| A slow or older refresh cannot erase good quotes | `QuoteBook::apply` merges partial responses and checks `updated_at` |
| Stale async responses are dropped | instance/sequence/revision checks plus generation, source and per-request chart tokens |
| A failed persistent read is not empty data | Desktop refuses writes; daemon startup fails instead of substituting defaults |
| Window checkpoints are durable | they advance only after the atomic Desktop write succeeds |

The `Enforced by` column names the mechanism that usually catches a regression,
not a proof. `scripts/arch-guard.sh` uses complete direct-dependency allowlists
and restricts native window handling in views to `window_shell.rs`. That module
only adopts the handle and applies common chrome before handing it to `state`;
runtime attributes remain in `state::shell`.

## UI capability ownership

GPUI Kit owns menus, tabs, focus, standard keyboard navigation, dismissal and
shared virtualization. PanBan owns stock-search selection, watchlist drag/drop
and financial charts. Search results use a fixed-height uniform list so lazy
row measurement cannot change the scroll geometry during wheel input.

Theme colors, spacing, typography and radii have one home in
`crates/ui/src/theme.rs`. Desktop views use `cx.theme()` and the rem scale; CLI
human/JSON/JSONL output does not import GPUI theme code.

## Adding a shared capability

1. Add or extend the typed operation in `protocol`.
2. Implement it once in `service`, including persistence and error semantics.
3. Add the `client` method and reconnect behavior where applicable.
4. Expose the capability in CLI and Desktop, or record why it is
   platform-specific. Add the command guidance to `skills/panban/SKILL.md`.
5. Test the real path `client -> IPC -> daemon -> service`, then run the existing
   Desktop and provider suites.

## Deliberate first-version boundaries

- Local IPC only; no TCP or remote access.
- No Redis, external message queue, event persistence or replay.
- No launchd/systemd/Windows-service requirement; daemon starts on demand.
- No direct-to-SQLite fallback when the daemon is unavailable.
- No MCP adapter yet; agents use the documented CLI and `skills/panban`.
- One workspace version and one `vX.Y.Z` tag produce all client artifacts.

## Verification

Run the workspace checks in `AGENTS.md`, the real terminal integration tests, the
macOS bundle and the signed-install smoke test. Windows installer/helper updates
must also pass `docs/windows-validation.md` on real hardware before release.

- [AGENTS.md](../AGENTS.md) — engineering constraints and commands.
- [windows-validation.md](windows-validation.md) — real-hardware Windows gates.
- [RELEASING.md](../RELEASING.md) — tag, signed artifacts and publication.
