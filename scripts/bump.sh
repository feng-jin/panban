#!/usr/bin/env bash
# Bumps the workspace version, commits, tags and pushes — which starts the
# release workflow. Usage: scripts/bump.sh 0.1.2
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="${1:?usage: scripts/bump.sh <version>}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a semver: $VERSION" >&2; exit 1; }
[[ -z "$(git status --porcelain)" ]] || { echo "working tree is dirty" >&2; exit 1; }
[[ "$(git branch --show-current)" == "main" ]] || { echo "not on main" >&2; exit 1; }

git tag -l "v$VERSION" | grep -q . && { echo "tag v$VERSION already exists" >&2; exit 1; }

python3 - "$VERSION" <<'PY'
import re, sys
version = sys.argv[1]
path = "Cargo.toml"
text = open(path).read()
text, count = re.subn(r'^version = "[^"]+"', f'version = "{version}"', text, count=1, flags=re.M)
assert count == 1, "workspace version not found"
open(path, "w").write(text)
PY

# The release workflow builds but does not run tests (that would compile the
# workspace twice). Refuse to tag a commit whose CI never passed; skip with
# PANBAN_SKIP_CI_CHECK=1 for an emergency.
if [ "${PANBAN_SKIP_CI_CHECK:-0}" != "1" ]; then
    if command -v gh >/dev/null 2>&1; then
        HEAD_SHA="$(git rev-parse HEAD)"
        conclusion="$(gh run list --workflow=ci --branch main --limit 30 \
            --json headSha,conclusion,event \
            --jq "[.[] | select(.headSha == \"$HEAD_SHA\" and .event == \"push\")][0].conclusion" 2>/dev/null || true)"
        if [ "$conclusion" != "success" ]; then
            echo "build on $HEAD_SHA is ${conclusion:-not found}; push main, wait for a green run, or set PANBAN_SKIP_CI_CHECK=1" >&2
            exit 1
        fi
        echo "preflight: build on $HEAD_SHA is green"
    else
        echo "gh is required to verify the CI preflight; install it or set PANBAN_SKIP_CI_CHECK=1" >&2
        exit 1
    fi
fi

if ! cargo update -p panban --offline >/dev/null; then
    echo "failed to refresh Cargo.lock for the new version; run cargo update -p panban and retry" >&2
    exit 1
fi

# The release body is generated from the commits between tags; regenerating the
# file here keeps CHANGELOG.md and the release notes identical.
if command -v git-cliff >/dev/null 2>&1; then
    git-cliff --config cliff.toml --tag "v$VERSION" -o CHANGELOG.md
    git add CHANGELOG.md
else
    echo "note: git-cliff is not installed; CHANGELOG.md was not regenerated" >&2
fi

git add Cargo.toml Cargo.lock
git commit -q -m "chore(release): v$VERSION"
git push origin main
git tag -a "v$VERSION" -m "PanBan $VERSION"
git push origin "v$VERSION"

echo "pushed v$VERSION — release workflow started"
echo "watch with: gh run watch"
