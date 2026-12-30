---
name: panban
description: Query and manage the user's PanBan A-share watchlist through its local daemon. Use for Chinese stock quotes, symbol search, intraday/K-line data, watchlist edits, data-source selection, and feed health.
---

# PanBan CLI

Use `panban` directly. The first command starts the user-local daemon when needed. Commands never require an MCP server or a running Desktop window.

## Discover

```bash
panban skill
panban capabilities --json
panban version --json
panban daemon status --json
panban doctor --json
```

`panban skill` prints this guide, embedded in the CLI so it works from an
installed release without the repository. `capabilities` lists the shared
daemon operations (conceptual names, not CLI command names); the commands below
are the callable surface.

`watchlist.restore` is the Desktop undo primitive and restores both the item and
its original position; scripts normally use `add`, `remove`, and `move`.
`daemon status` and `daemon stop` never start a stopped daemon.
`doctor` is read-only: it reports CLI/Desktop/daemon versions, protocol and
schema versions, compatibility, active subscriptions, CLI installation kind,
migration backups and the last daemon startup error. It never starts, upgrades,
restarts or migrates anything.

## Read data

```bash
panban list --json
panban quote 600519 300750 --json
panban quote 600519 --max-age-ms 3000 --json
panban quote 600519 --fresh --json
panban search 茅台 --json
panban intraday 600519 --json
panban kline 600519 --days 240 --adjustment forward --json
panban health --json
```

Symbols are strings. Bare six-digit A-share codes and Eastmoney secids such as `1.600519` are accepted. Preserve the market returned by search when calling other commands.

Every JSON data response is `{"output_version": 3, "data": ...}` and every
JSON error on stderr is `{"output_version": 3, "error": {"code": ..., "message": ...}}`.
The top-level `data` is always the command result:

- `list`, `add`, `remove`, `move`: `data` is a watchlist snapshot (`data.revision`, `data.items`).
- `quote`: `data` is a quote batch (`data.source`, `data.quotes`, `data.as_of`, `data.fetched_at`, `data.cached`, `data.stale`, `data.mock`).
- `search`: `data` is the array of matches.
- `intraday` / `kline`: `data` is a chart batch; the series is `data.data` (`data.data.points` / `data.data.bars`), with `data.source`, `data.fetched_at`, `data.cached`, `data.stale`, and optional `data.warning`.
- `settings get`, `health`, `daemon status`, `version`, `capabilities`: their object or array under `data`.

Treat `stale: true` as stale input for any time-sensitive conclusion. A normal invocation never falls back to mock data; `mock: true` requires explicit mock configuration.

A cached chart response with `stale: true` means the live provider request failed; report the warning and do not describe the series as freshly retrieved.

Use `--source eastmoney` or `--source sina` for a one-shot override. This does not change the persisted shared source. Sina only supports unadjusted K-line data; an unsupported adjustment is an error, not silently substituted data.

## Change shared state

```bash
panban add 000001 --name 平安银行 --json
panban remove 000001 --json
panban move 000001 0 --json
panban settings set-source eastmoney --json
panban settings set-refresh 5 --json
```

Adding an existing symbol and removing an absent symbol are idempotent. Write commands execute directly without interactive confirmation. `move` uses the current watchlist revision and can fail with `conflict`; reload with `panban list --json` before retrying.

For an Agent, "execute directly" is a property of the CLI, not permission to
change the user's watchlist or settings on your own: ask first unless the user
explicitly requested that change. Never run `panban reset` unless the user
explicitly asks to clear their local data and confirms that the watchlist,
settings, caches and migration backups will be deleted.

Do not assume a write failed when the daemon connection closes after the request was sent. An error code of `outcome_unknown` means the write may have committed; query the latest watchlist or settings before any retry. For a write, `unavailable` means it was not executed (the request never reached the daemon or the daemon refused it before writing), so it is safe to retry once the connection is restored.

## Continuous output

```bash
panban quote 600519 --watch --jsonl
```

Each line is a complete JSON envelope (`{"output_version": 3, "data": <quote batch>}`).
A restarted daemon produces a fresh full snapshot; replace local state rather
than replaying events. `--watch` cannot be combined with `--fresh`,
`--max-age-ms`, or `--source`; those flags apply only to one-shot queries.

## Isolation and troubleshooting

Use `--profile /absolute/path` for a separate watchlist, daemon, and database. This is recommended for tests and UI development. `PANBAN_MOCK=1` explicitly selects deterministic mock data for the daemon it starts; that mock daemon is shared by every client of the same profile, so pair mock mode with a dedicated `--profile` and stop it afterwards. A daemon startup failure is shown in the error message and also recorded in `daemon.error`; daemon warnings are appended to a rotated `daemon.log` in the profile root.

Use `panban daemon start` after a manual stop, and `panban daemon restart` for a coordinated restart. Do not repeatedly restart the daemon to work around a provider error; inspect the structured error and `panban health --json` first.

To permanently clear the current profile, stop other clients and run `panban reset --yes --json`. This deletes the watchlist, shared settings, chart caches, schema-migration backups, `desktop.json`, and the recorded startup error without reading the database schema; logs are retained. The next data command initializes an empty current-schema database. Reset is never automatic and `--yes` is required.

Compatibility is decided by the IPC protocol, not the app version: a daemon
from another PanBan release may still be usable. Check `panban doctor --json`
for `compatibility`, `client_protocol`, `daemon_protocol`, `schema_version` and
the daemon's capabilities. If it reports `daemon_newer`, upgrade the CLI (or
the Desktop app that bundles it); do not stop or replace the newer daemon by
hand. If it reports `daemon_older`, an idle daemon can be upgraded by a normal
request, while a `busy` result means another client is subscribed and must exit
first. A schema that is newer than the installed app requires upgrading the
app; do not delete the database to work around it.
