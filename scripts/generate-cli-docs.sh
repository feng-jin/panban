#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
mkdir -p packaging/completions packaging/man
cargo run --quiet -p panban-cli --bin panban-cli-gen -- completions bash > packaging/completions/panban.bash
cargo run --quiet -p panban-cli --bin panban-cli-gen -- completions zsh > packaging/completions/_panban
cargo run --quiet -p panban-cli --bin panban-cli-gen -- completions fish > packaging/completions/panban.fish
cargo run --quiet -p panban-cli --bin panban-cli-gen -- manpage > packaging/man/panban.1
