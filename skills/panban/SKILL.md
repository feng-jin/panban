---
name: panban
description: Query and manage the user's PanBan A-share watchlist through its local daemon. Use for Chinese stock quotes, symbol search, intraday/K-line data, watchlist edits, data-source selection, and feed health.
---

# PanBan CLI

Use `panban` directly. The first command starts the user-local daemon when needed. Commands never require an MCP server or a running Desktop window.

## Discover

```bash
panban capabilities --json
panban version --json
panban daemon status --json
```

`capabilities` lists the shared daemon operations. `watchlist.restore` is the Desktop undo primitive and restores both the item and its original position; scripts normally use `add`, `remove`, and `move`. `daemon status` and `daemon stop` never start a stopped daemon.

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

Every JSON response has `output_version`. Quote responses also carry `source`, `as_of`, `fetched_at`, `cached`, `stale`, and `mock`. Treat `stale: true` as stale input for any time-sensitive conclusion. A normal invocation never falls back to mock data; `mock: true` requires explicit mock configuration.

Intraday and K-line responses wrap their series in `data` and carry `source`, `fetched_at`, `cached`, `stale`, and optional `warning`. A cached response with `stale: true` means the live provider request failed; report the warning and do not describe the series as freshly retrieved.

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

Do not assume a write failed when the daemon connection closes. An error code of `outcome_unknown` means the write may have committed. Query the latest watchlist or settings before any retry.

## Continuous output

```bash
panban quote 600519 --watch --jsonl
```

Each line is a complete JSON snapshot. A restarted daemon produces a fresh full snapshot; replace local state rather than replaying events.

## Isolation and troubleshooting

Use `--profile /absolute/path` for a separate watchlist, daemon, and database. This is recommended for tests and UI development. `PANBAN_MOCK=1` explicitly selects deterministic mock data.

Use `panban daemon start` after a manual stop, and `panban daemon restart` for a coordinated restart. Use `panban migrate --dry-run --json` to validate migration on a copy; migration never needs to run while another daemon holds the profile lock. Do not repeatedly restart the daemon to work around a provider error; inspect the structured error and `panban health --json` first.
