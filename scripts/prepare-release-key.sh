#!/usr/bin/env bash
set -euo pipefail

OUTPUT="${1:?usage: prepare-release-key.sh <output-path>}"
INPUT="$(cat)"
if [[ "$INPUT" == *"-----BEGIN OPENSSH PRIVATE KEY-----"* ]]; then
    printf '%s\n' "$INPUT" | tr -d '\r' > "$OUTPUT"
else
    if ! printf '%s' "$INPUT" | tr -d '[:space:]' | base64 --decode > "$OUTPUT" 2>/dev/null; then
        echo "PANBAN_RELEASE_SSH_KEY must be an OpenSSH private key or its base64 encoding" >&2
        exit 1
    fi
    if ! grep -q -- '-----BEGIN OPENSSH PRIVATE KEY-----' "$OUTPUT"; then
        echo "PANBAN_RELEASE_SSH_KEY decoded successfully but is not an OpenSSH private key" >&2
        exit 1
    fi
fi
chmod 600 "$OUTPUT"
if command -v icacls >/dev/null 2>&1; then
    USERNAME="$(whoami)"
    icacls "$OUTPUT" /inheritance:r >/dev/null
    icacls "$OUTPUT" /grant:r "$USERNAME:F" >/dev/null
fi
ssh-keygen -y -f "$OUTPUT" >/dev/null
