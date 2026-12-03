#!/usr/bin/env python3
"""Verify `updates.json.sig` against the Ed25519 key compiled into the app.

The app only installs a manifest whose detached signature matches
`UPDATE_PUBLIC_KEY_HEX`, so a release that signs with a different key is dead on
arrival. CI runs this before publishing; it can also be run by hand.

Usage:
    verify_manifest.py <manifest.json> <signature.b64> [--key-source PATH]
                       [--key-hex HEX]

`--key-hex` exists for testing this script and is never used by CI.
"""
from __future__ import annotations

import base64
import pathlib
import re
import subprocess
import sys
import tempfile

# DER SubjectPublicKeyInfo prefix for an Ed25519 key (RFC 8410).
SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")


def embedded_key(source: pathlib.Path) -> bytes:
    text = source.read_text(encoding="utf-8")
    match = re.search(r'UPDATE_PUBLIC_KEY_HEX:\s*&str\s*=\s*"([0-9a-fA-F]{64})"', text)
    if match is None:
        raise SystemExit(f"could not find UPDATE_PUBLIC_KEY_HEX in {source}")
    return bytes.fromhex(match.group(1))


def main(argv: list[str]) -> int:
    args = list(argv[1:])
    key_hex = None
    if "--key-hex" in args:
        index = args.index("--key-hex")
        key_hex = args[index + 1]
        del args[index : index + 2]
    key_source = pathlib.Path("crates/updater/src/lib.rs")
    if "--key-source" in args:
        index = args.index("--key-source")
        key_source = pathlib.Path(args[index + 1])
        del args[index : index + 2]

    if len(args) != 2:
        raise SystemExit(__doc__)
    manifest = pathlib.Path(args[0])
    signature_file = pathlib.Path(args[1])

    key = bytes.fromhex(key_hex) if key_hex else embedded_key(key_source)
    if len(key) != 32:
        raise SystemExit(f"public key must be 32 bytes, got {len(key)}")

    signature = base64.b64decode(signature_file.read_text().strip(), validate=True)
    if len(signature) != 64:
        raise SystemExit(f"signature must be 64 bytes, got {len(signature)}")

    with tempfile.TemporaryDirectory() as directory:
        public_der = pathlib.Path(directory) / "update-key.der"
        public_der.write_bytes(SPKI_PREFIX + key)
        raw_signature = pathlib.Path(directory) / "manifest.sig"
        raw_signature.write_bytes(signature)
        result = subprocess.run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-keyform",
                "DER",
                "-inkey",
                str(public_der),
                "-rawin",
                "-in",
                str(manifest),
                "-sigfile",
                str(raw_signature),
            ],
            capture_output=True,
            text=True,
        )

    if result.returncode != 0:
        sys.stderr.write(result.stdout)
        sys.stderr.write(result.stderr)
        raise SystemExit("signature does NOT match the key compiled into the app")
    if key_hex:
        print("signature verifies against the supplied key")
    else:
        print(f"signature verifies against {key_source}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
