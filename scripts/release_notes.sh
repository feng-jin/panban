#!/usr/bin/env bash
# Prints the release notes for a tag: the conventional commits between the
# previous tag and this one, grouped by git-cliff.
#
# CI installs git-cliff and uses this output as the GitHub release body. Without
# it (a laptop, or a runner where the install step degraded) the script falls
# back to a plain commit list so the body is never empty.

set -euo pipefail

TAG="${1:?usage: scripts/release_notes.sh <tag>}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if git rev-parse --verify --quiet "${TAG}^{commit}" >/dev/null; then
    END="$TAG"
    PREV="$(git describe --tags --abbrev=0 "$TAG^" 2>/dev/null || true)"
else
    # A dry-run intentionally has no tag yet; HEAD is the future tag target.
    END="HEAD"
    PREV="$(git describe --tags --abbrev=0 HEAD 2>/dev/null || true)"
fi
RANGE="${PREV:+$PREV..}$END"

if command -v git-cliff >/dev/null 2>&1; then
    # `--tag` labels the section; `--strip header` drops the document title so
    # the output reads as a release body.
    git-cliff "$RANGE" --tag "$TAG" --config cliff.toml --strip header
    exit 0
fi

{
    echo "## ${TAG#v}"
    echo
    git log "$RANGE" --no-merges --pretty='- %s'
}
