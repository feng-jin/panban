#!/usr/bin/env bash
# Structural guards: the layering rules from AGENTS.md, made executable.
#
# Every check here looks at *direct* dependencies (cargo tree --depth 1). That
# is the edge that decides whether a layer can reach a crate at all: panban-ui
# still gets SQLite transitively through panban-state, but it has no path to
# `Store::open` from its own code, and that is the constraint that matters.
#
# The check runs for the host target only, so it works offline and matches the
# target the tests run on. A target-gated dependency that breaks a rule is
# still visible in the manifest at review time.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

failures=0
pass() { printf '  ok   %s\n' "$1"; }
fail() { printf '  FAIL %s\n' "$1"; failures=$((failures + 1)); }

# Direct normal dependencies of a package, one package name per line.
direct_deps() {
    cargo tree -p "$1" --depth 1 -e normal --prefix none \
        | awk '{print $1}' | tail -n +2 | sort -u
}

expect_absent() {
    local package="$1" label="$2" deps name
    shift 2
    if ! deps="$(direct_deps "$package")"; then
        fail "$package: cargo tree failed (run it by hand to see why)"
        return
    fi
    for name in "$@"; do
        if grep -qx "$name" <<<"$deps"; then
            fail "$label ($package depends on $name)"
            return
        fi
    done
    pass "$label"
}

echo "Naming: crates/<x> is panban-<x>"
for dir in crates/*/; do
    dir="${dir%/}"
    expected="panban-${dir#crates/}"
    declared="$(grep -m1 '^name' "$dir/Cargo.toml" | cut -d'"' -f2)"
    if [ "$declared" = "$expected" ]; then
        pass "$dir"
    else
        fail "$dir declares $declared, expected $expected"
    fi
done

echo
echo "Layering (direct dependencies only)"
expect_absent panban-core     "core stays transport-free"  reqwest tokio panban-http panban-eastmoney panban-sina
expect_absent panban-platform "platform stays GPUI-free"   gpui-kit gpui gpui_platform gpui-base gpui-component panban-state panban-ui
expect_absent panban-ui       "ui stays free of I/O"       rusqlite reqwest panban-storage panban-updater
expect_absent panban-state    "state stays transport-free" reqwest panban-http panban-eastmoney panban-sina
expect_absent panban-state    "state leaves shared SQLite to the daemon" panban-storage rusqlite
expect_absent panban-protocol "protocol stays transport-free" tokio gpui-kit gpui panban-storage
expect_absent panban-ipc      "ipc stays free of business and GPUI" gpui-kit gpui panban-service panban-daemon panban-storage
expect_absent panban-client   "client stays free of GPUI and direct storage" gpui-kit gpui panban-storage panban-daemon
expect_absent panban-service  "service stays UI-free" gpui-kit gpui clap
expect_absent panban-service  "service stays independent of IPC" panban-ipc panban-client
expect_absent panban-daemon   "daemon stays UI-free" gpui-kit gpui clap
expect_absent panban-cli      "cli stays a daemon client" gpui-kit gpui panban-daemon panban-storage panban-eastmoney panban-sina
expect_absent panban          "desktop leaves provider construction to terminal" panban-eastmoney panban-sina
expect_absent panban          "desktop leaves shared SQLite to the daemon" panban-storage rusqlite

echo
echo "Terminal has no transitive GPUI dependency"
terminal_deps="$(cargo tree -p panban-terminal -e normal --prefix none | awk '{print $1}' | sort -u)"
if grep -qE '^(gpui|gpui-kit|gpui_platform|gpui-base|gpui-component)$' <<<"$terminal_deps"; then
    fail "terminal transitively depends on GPUI"
else
    pass "terminal stays GPUI-free"
fi

echo
echo "Desktop has no transitive shared SQLite dependency"
desktop_deps="$(cargo tree -p panban -e normal --prefix none | awk '{print $1}' | sort -u)"
if grep -qE '^(panban-storage|rusqlite|libsqlite3-sys)$' <<<"$desktop_deps"; then
    fail "desktop transitively depends on shared SQLite"
else
    pass "desktop uses only the daemon for shared data"
fi

echo
echo "Views do not apply native window attributes"
if grep -rn 'WindowController' crates/ui/src >/dev/null 2>&1; then
    fail "crates/ui/src applies native window attributes outside state::shell"
else
    pass "state::shell owns native window attributes"
fi

echo
echo "Views stay platform-neutral"
if grep -rn 'cfg(target_os' crates/ui/src >/dev/null 2>&1; then
    fail "crates/ui/src contains cfg(target_os = ...)"
else
    pass "crates/ui/src has no target_os branches"
fi

echo
if [ "$failures" -ne 0 ]; then
    printf '%d architecture check(s) failed\n' "$failures"
    exit 1
fi
printf 'architecture checks passed\n'
