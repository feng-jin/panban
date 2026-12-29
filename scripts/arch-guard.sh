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

expect_allowed() {
    local package="$1" label="$2" deps dep
    shift 2
    if ! deps="$(direct_deps "$package")"; then
        fail "$package: cargo tree failed (run it by hand to see why)"
        return
    fi
    for dep in $deps; do
        case " $* " in
            *" $dep "*) ;;
            *)
                fail "$label ($package has unapproved direct dependency $dep)"
                return
                ;;
        esac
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
echo "Layering (complete direct-dependency allowlists)"
expect_allowed panban-watchlist "watchlist stays domain-only" serde thiserror
expect_allowed panban-chart "chart stays domain-only" panban-watchlist serde thiserror
expect_allowed panban-core "core stays transport-free" panban-watchlist panban-chart chrono serde thiserror
expect_allowed panban-http "HTTP stays provider-neutral" reqwest tokio serde_json thiserror
expect_allowed panban-eastmoney "Eastmoney uses only the shared provider stack" panban-core panban-chart panban-watchlist panban-http serde_json thiserror tracing chrono tokio
expect_allowed panban-sina "Sina uses only the shared provider stack" panban-core panban-chart panban-watchlist panban-http encoding_rs serde_json thiserror tracing chrono
expect_allowed panban-protocol "protocol stays transport-free" panban-core panban-watchlist panban-chart serde
expect_allowed panban-ipc "ipc stays free of business and GPUI" panban-protocol bytes futures-util serde serde_json tokio tokio-util thiserror
expect_allowed panban-storage "storage stays daemon-independent" panban-watchlist panban-chart panban-core rusqlite serde_json tempfile thiserror
expect_allowed panban-service "service owns domain orchestration" panban-core panban-watchlist panban-chart panban-storage panban-protocol tokio tracing uuid
expect_allowed panban-daemon "daemon owns process and IPC lifecycle" panban-watchlist panban-ipc panban-protocol panban-service panban-storage futures-util serde_json tokio tracing
expect_allowed panban-client "client stays free of GPUI and direct storage" panban-core panban-watchlist panban-chart panban-ipc panban-protocol serde_json tokio uuid
expect_allowed panban-cli "cli stays a daemon client" panban-client panban-ipc panban-core panban-watchlist panban-chart panban-protocol clap clap_complete clap_mangen serde serde_json
expect_allowed panban-updater "updater stays independent of market state" serde serde_json thiserror ed25519-dalek sha2 base64 hex tracing reqwest
expect_allowed panban-platform "platform stays GPUI-free" raw-window-handle thiserror tracing objc2 objc2-foundation objc2-app-kit
expect_allowed panban-state "state owns Desktop interaction only" gpui-kit panban-platform panban-client panban-protocol panban-core panban-chart panban-watchlist panban-updater serde serde_json tempfile thiserror tracing
expect_allowed panban-ui "ui stays free of I/O" gpui-kit panban-platform panban-state panban-core panban-chart panban-watchlist chrono tracing
expect_allowed panban "desktop composes only Desktop layers" gpui-kit panban-ui panban-state panban-client panban-ipc panban-platform tokio tracing tracing-subscriber
expect_allowed panban-terminal "terminal owns CLI, daemon and provider construction" panban-cli panban-client panban-daemon panban-service panban-core panban-protocol panban-eastmoney panban-sina clap serde_json tokio tracing tracing-subscriber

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
echo "Views keep native window handling in window_shell"
if grep -rnE 'NativeWindow|make_frameless|native\.set_(always_on_top|opacity|mouse_passthrough)|\.native\.(show|hide)' crates/ui/src \
    | grep -v 'crates/ui/src/window_shell.rs' >/dev/null 2>&1; then
    fail "native window handling leaked outside crates/ui/src/window_shell.rs"
else
    pass "window_shell adopts chrome; state::shell owns runtime attributes"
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
