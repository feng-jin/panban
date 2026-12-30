# Versioning and compatibility

> Reader: anyone changing IPC, the daemon lifecycle, SQLite, the updater or a
> release. Read it before bumping a version or adding a migration.

PanBan keeps one Rust workspace and one release flow. The two executables,
`panban-desktop` and `panban`, are built from the same Git tag, but they are
allowed to run at different software versions as long as they speak the same
IPC protocol.

## Three independent versions

| Version | Home | Changes when |
| --- | --- | --- |
| App Version | `[workspace.package].version` in `Cargo.toml` | every release |
| Protocol Version | `panban_protocol::PROTOCOL_VERSION` | an existing IPC message or operation changes incompatibly |
| Schema Version | `panban_storage::CURRENT_SCHEMA_VERSION` | the SQLite structure changes |

Adding an optional field, a new response field with a serde default, or a new
operation is additive and does not bump the protocol version. Removing a field,
changing a field's meaning or type, or changing an existing operation's
semantics does. The schema version is owned by Storage; Desktop and CLI never
read or judge it. Storage never reads the app version.

The tag `vX.Y.Z` always matches the workspace app version. `scripts/bump.sh`
changes only that version. A protocol or schema bump is an ordinary code change
in its owning crate and ships in the next app release.

## Layers

```text
Desktop ─┐
CLI/TUI ─┼─> panban-client ─> panban-protocol ─> panban-daemon
MCP     ─┘                                      │
                                                ├─> panban-service
                                                │     ├─> panban-storage -> migrations
                                                │     └─> market session
                                                └─> IPC endpoint
```

| Layer | Owns |
| --- | --- |
| Desktop | its own update and its bundled `panban` helper |
| CLI | its own installation and version display |
| Client | daemon discovery, auto-start, compatibility, reconnect |
| Protocol | typed IPC messages and the frozen probe |
| Daemon | process lifecycle, profile lock, drain |
| Storage | database version checks and migrations |
| Updater | download, signature/checksum, install, recovery handoff |

## Daemon compatibility

The client probes `Status` before an auto-starting request. The decision uses
only the reported protocol version:

| Client protocol | Daemon protocol | Result |
| --- | --- | --- |
| same | same | use it; app versions may differ |
| newer | older | try an idle upgrade to the current helper |
| older | newer | refuse and ask the user to upgrade the client; never stop the daemon |

An older-protocol daemon is stopped only while it has no subscriptions. If
another client is subscribed, the caller gets `Busy` and the daemon keeps
serving; the user is told to exit the other client. An explicit
`panban daemon restart` uses the same coordinated stop and starts the current
helper. A daemon that is not running is started from the current installation.
Desktop updates stop the daemon before replacing the app, so the new Desktop
starts a new daemon on its first snapshot.

Optional features are discovered through capabilities rather than app versions.
`Operation::Capabilities` and `DaemonStatus::capabilities` advertise the same
names. A client that needs a newer optional feature checks for its capability;
if the daemon is protocol-compatible but lacks it, the user upgrades the daemon
(or the app that owns it) without replacing a compatible daemon on every
request.

### Frozen probe

`Status` and `Ping` are the long-term version probe. They are answered for any
request protocol version and must keep their request and response shapes
(`DaemonStatus` and `Pong`) across protocol changes. New clients send probes
with `panban_protocol::PROBE_PROTOCOL_VERSION` (currently 2) so they can still
ask an old daemon what it speaks. `Status` reports the daemon app version,
protocol version, schema version, instance id, state, subscriptions and
capabilities.

Every auto-starting request re-probes `Status`. The result is recorded against
the daemon's `instance_id`, never as a process-wide "already checked" boolean,
so a daemon replaced between requests is checked again.

### Old clients cannot downgrade a new daemon

The already-released `v0.10.2` client compared app versions and tried to replace
any daemon whose version differed. It cannot be changed after distribution, so
the daemon protects itself:

- A probe without `client_version` comes from a released pre-fix client. The
  daemon reports `daemon_version: "0.10.2"` to that probe, so a same-protocol
  `v0.10.2` client sees its own version and keeps using the daemon instead of
  trying to replace it. New clients send `client_version` and get the real
  version. This is a compatibility shim for one released client, not a
  compatibility rule: all real decisions still use the protocol version.
- Lifecycle operations (`Shutdown`, `ShutdownIfIdle`) require `client_version`
  on the request. New clients always send it; `v0.10.2` does not.
- All non-probe operations require an exact protocol match.
- A new client sends lifecycle requests with the daemon's advertised protocol
  version, so a future protocol can still coordinate an upgrade of an older
  daemon.

A same-protocol daemon from another app release remains compatible. A
different-protocol daemon is never stopped by an older client. The regression
tests in `crates/daemon` and `crates/client` include the legacy request shape.

## Database migrations

`crates/storage/src/migrations/` holds a contiguous, one-way chain. Schema 3 is
the oldest supported baseline; `v3_to_v4.rs` is the first published step. A new
database is created directly at `CURRENT_SCHEMA_VERSION`. An existing database
is backed up once with `VACUUM INTO` (for example
`panban.sqlite3.v3.bak`), then every needed step runs in one `BEGIN IMMEDIATE`
transaction. The daemon holds the profile lock before opening Storage.

Rules:

1. A published migration is immutable.
2. Every schema change adds one migration module and one registry entry.
3. A migration writes its own target `user_version`; the runner verifies it.
4. A multi-step upgrade creates one backup before the first step.
5. Downgrade is not supported.
6. An incompatible database is never presented as a reason to reset data.

| Database state | Behaviour |
| --- | --- |
| new | create the latest schema directly |
| supported older (>= 3) | back up once, migrate step by step in one transaction |
| current | open normally |
| newer than current | refuse, leave the file untouched, tell the user to upgrade |
| unsupported older | refuse, leave the file untouched, point at recovery guidance |
| unreadable/corrupt | preserve the file and backups, report the recovery path |
| migration failure | roll back the transaction, keep the original and the backup, report the backup path |

Tests cover the registry chain, a multi-step synthetic upgrade, rollback of a
failing later step, a migration that writes the wrong target version, a fresh
schema matching a migrated one, and refusal of future/unsupported files without
modifying them.

## Software update and recovery

Software rollback and database rollback are separate decisions. A successful
schema migration is not undone just because an old app is restored.

1. The updater downloads, verifies the signature and checksum, and stages the
   package without changing the running app.
2. Before applying, Desktop asks the daemon to stop while idle. A `Busy` result
   keeps the staged package and returns a retryable `Blocked` state.
3. The platform installer replaces the app; failures restore the old program
   (macOS swaps bundles and keeps `.app.old`; Windows copies the previous
   executables to the update staging `previous` directory before running the
   installer and restores them on installer failure).
4. The new Desktop starts and its daemon opens Storage, runs any migration and
   returns the initial snapshot.
5. Only after a daemon with this app version has returned that snapshot does
   Desktop remove the previous app bundle. A failed migration or daemon startup
   therefore leaves the old app, the new app and the migration backup in place.
6. The database backup is retained for manual recovery. Do not automatically
   restore it after the new app has written user data; that would discard those
   changes.

The `panban doctor` command is read-only: it reports CLI/Desktop/daemon
versions, protocol versions, schema version, compatibility, active
subscriptions, CLI installation kind, capabilities, migration backups and the
last startup error. It never starts, upgrades, restarts or migrates anything.
`panban daemon status` is also a probe and never starts a stopped daemon.

### Manual recovery resources

- **Database snapshot**: `<profile>/panban.sqlite3.v<old>.bak` (plus a numeric
  suffix if that name already exists). `panban doctor` lists these files. Stop
  PanBan and preserve the current database before restoring a snapshot; a
  snapshot predates any data written after the migration.
- **macOS app**: the previous bundle stays at `PanBan.app.old` beside the
  current one until the new daemon confirms startup. Quit PanBan and swap the
  bundles back to restore the previous app.
- **Windows app**: the updater copies the previous `PanBanDesktop.exe` and
  `panban.exe` to `%TEMP%\panban-update\previous` before running the installer.
  Quit PanBan and copy those files back into the install directory to restore
  the previous app. The installer restores them automatically if setup fails.

Software rollback and database rollback are independent: restoring the old app
does not restore the old schema, and restoring a database snapshot discards
changes made after it. Neither is performed automatically after a successful
migration.

## Required tests

The automated suite includes:

- old database upgrades to the latest schema, and a multi-schema chain;
- a newer-schema database is rejected by an old build without a write;
- a failed migration rolls back and keeps the backup;
- same protocol with different app versions communicates normally;
- an older-protocol daemon is upgraded only when idle; a newer one is left alone;
- a same-protocol `v0.10.2` client keeps working through the legacy probe shim,
  while its request shape cannot stop a newer daemon;
- one daemon per profile under concurrent starts (profile lock);
- an update with an active subscription does not stop the daemon and keeps the
  staged package retryable;
- failed installer/startup paths retain the previous program and recovery
  resources.

## Decision table

| Item | Decision |
| --- | --- |
| Software version | workspace SemVer |
| Release | one tag, one release, all platform artifacts |
| Executables | `panban-desktop`, `panban` |
| Desktop update | built-in updater |
| CLI update | follows Desktop or the standalone installer |
| Daemon distribution | bundled inside the CLI |
| Daemon lifecycle | on demand, coordinated exit |
| IPC compatibility | one protocol version + capabilities |
| Different app versions | allowed when the protocol matches |
| Database version | SQLite `user_version` |
| Migrations | hand-written, contiguous, one-way |
| Backup | one `VACUUM INTO` snapshot before migration |
| Database downgrade | unsupported |
| Update recovery | stage-aware, old app and backup retained until confirmed |
| Compatibility protection | automated contract tests |
