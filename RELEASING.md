# Releasing PanBan

One path: conventional commits → `scripts/bump.sh` → a tag → the `release`
workflow. There is no local "build and upload by hand" step.

## Versioning

- SemVer `MAJOR.MINOR.PATCH`. The single source of truth is
  `[workspace.package].version` in `Cargo.toml`; the tag is `vX.Y.Z`.
- App Version, Protocol Version (`panban_protocol::PROTOCOL_VERSION`) and
  Schema Version (`panban_storage::CURRENT_SCHEMA_VERSION`) evolve
  independently. Bump the protocol only for an incompatible IPC change, and the
  schema only with a new immutable migration. See
  [docs/versioning.md](docs/versioning.md) for the compatibility and migration
  rules.
- The workflow fails if the tag and `Cargo.toml` disagree, so a release cannot
  be built from a half-bumped tree.
- Only stable releases are supported. Tags with a pre-release or build suffix
  are rejected; the updater and the release workflow use the same three-part
  numeric version format.

## Commit convention

Release notes are generated from commit subjects, so they have to be
conventional: `type(scope): summary`, where type is one of
`feat fix perf refactor docs test build ci chore revert style`.

`git-cliff` groups `feat` under *Added*, `fix` under *Fixed*, and so on, and
drops `build`/`ci`/`test`/`chore` from the notes. A subject that matches no type
at all is dropped silently, so the convention is on you: there is no CI gate for
it (the repository is maintained by one person pushing to `main`).

## Cut a release

```bash
git checkout main && git pull
# wait for CI on main to be green
./scripts/bump.sh 0.2.0
```

That script:

1. refuses to run on a dirty tree, off `main`, or with an existing tag;
2. refuses to tag a commit whose `CI` run on `main` is not green
   (`PANBAN_SKIP_CI_CHECK=1` overrides). The release workflow itself does not run
   the tests — that would compile the workspace twice — so this preflight is what
   keeps an untested commit from being tagged;
3. bumps `Cargo.toml` and refreshes `Cargo.lock`;
4. regenerates `CHANGELOG.md` with `git-cliff` (skipped with a warning if the
   tool is not installed);
5. commits `chore(release): v0.2.0`, tags `v0.2.0`, pushes both.

Pushing the tag starts `.github/workflows/release.yml`.

## What the release workflow does

0. Validates the tag/version, that a non-dry-run source ref resolves to the tag,
   and that the configured update/release keys match the keys in the repository.
   It then waits for the CI run on the tagged commit and stops unless it passed.
   The tag is pushed seconds after the version commit, so its CI run is usually
   still queued; the workflow waits for it instead of racing it, and refuses a
   tag on a red commit or one that never triggered CI. The build jobs declare
   `needs: [metadata, verify]`, so no artifact is produced before both pass.
1. Builds Desktop for macOS arm64 (cross-built on an Intel runner), macOS x64
   and Windows, plus terminal packages for macOS arm64/x64 and Windows x64. The
   Desktop bundles include the `panban` daemon helper.
2. Opens each artifact and checks it: the `.app` contains both executables, its
   architecture matches, `LSMinimumSystemVersion` is still 13.0 and its signature
   verifies; the installer carries the version resource. A build that exits 0 can
   still produce the wrong thing. The Windows artifact then runs a signed install,
   reinstall, installed-daemon and tamper-rejection smoke before publishing.
3. Generates the release body from the commits between the previous tag and this
   one; if `git-cliff` cannot be installed it falls back to a commit list rather
   than publishing an empty body.
4. Writes `updates.json` (using the real release notes, not the release commit
   subject) and its Ed25519 signature for Desktop, plus a complete `SHA256SUMS`
   and `SHA256SUMS.sshsig` covering Desktop, terminal packages and installers.
   The manifest refuses to generate unless all three platform assets are present.
   It executes `install.sh` against the local release assets before publishing,
   proving OpenSSH verification and the installed CLI.
5. Creates a **draft** release, uploads every asset, attests build provenance,
   and only then publishes. A failed upload therefore never leaves a partial
   release behind. Published releases are immutable; draft retries may replace
   assets, but a published release is never clobbered.

A tag build always compiles from an empty cache: GitHub scopes caches per ref, so
a tag cannot restore the cache the `main` build saved (measured — an exact key
match and a prefix fallback both miss). The platform builds therefore run
in parallel and the release takes roughly as long as the slowest one.

Re-running without a new tag: **Actions → release → Run workflow** with the tag.
Draft retries are idempotent (`gh release upload --clobber`). Once published,
the release is immutable and a rerun refuses to replace it. Two optional inputs:

- `dry_run` — build and smoke-test the assets, then stop before `publish`.
  `source_ref` can name an untagged branch or commit, so a version commit can be
  rehearsed before its tag exists. This is how workflow changes are tested
  without shipping a version.
- `skip_ci_check` — emergency only: publish without waiting for CI. Needed for a
  tag whose CI run has already been pruned (runs are kept 90 days); ordinary
  releases must never use it.

Before publishing, **Actions → release-preflight** verifies the configured
`PANBAN_RELEASE_SSH_KEY` against `packaging/release-public.key` without creating a
release. Its native Windows job also builds the terminal, performs signed install
and reinstall, rejects a tampered package and an overwrite of a Desktop-managed
CLI, and exercises the installed daemon. This is still a manual precondition for
the extra Desktop-managed CLI conflict check; `release.yml` itself now gates
publishing on its own Windows signed install/reinstall/tamper smoke.

For a local install/relaunch rehearsal, debug builds accept
`PANBAN_UPDATE_MANIFEST_URL` and a compile-time `PANBAN_UPDATE_PUBLIC_KEY_HEX`.
The preflight's optional `update_test_public_key` input builds a Windows fixture
at the next patch version; its short-lived artifact is never published. Release
builds ignore both settings, covered by an updater test. Keep the disposable
private key outside the local HTTP server's directory.

## Dependencies

Version updates are manual: `cargo update`, then CI verifies the result.
GitHub Actions are pinned by commit SHA with the version in a trailing comment;
bumping one means replacing its SHA (resolve it with
`gh api repos/<owner>/<repo>/commits/<tag> --jq .sha`).
Dependabot is deliberately not configured — its version-update PRs were noise
for a single maintainer. Vulnerable dependencies are still caught, because the
`audit` job runs `cargo audit` on every push; keep repository security alerts
enabled as well.

## Required secrets

- `PANBAN_UPDATE_KEY`: base64 of the Ed25519 private key whose public half is
  `UPDATE_PUBLIC_KEY_HEX` in `crates/updater/src/lib.rs`.
  Missing → the publish job fails by design: an unsigned manifest is not
  installable by the app.
- `PANBAN_RELEASE_SSH_KEY`: an OpenSSH Ed25519 private key for
  `SHA256SUMS.sshsig`. Its public half is committed as
  `packaging/release-public.key` and embedded into the installers. Raw OpenSSH and
  base64-wrapped private keys are accepted. Missing → the publish job refuses to
  publish unsigned terminal packages.
- `GITHUB_TOKEN` is provided by Actions; the workflow asks for
  `contents: write`, `id-token: write`, `attestations: write`.

Enable GitHub **Immutable Releases** before the first daemon/CLI release. The
workflow still limits replacement to draft assets so its behavior is safe even
before that repository setting is enabled.

## What is not automated yet

Code signing needs credentials the repository does not hold:

- macOS: Developer ID certificate + notarisation. Today the bundle is ad-hoc
  signed, so Gatekeeper blocks the first download.
- Windows: Authenticode for the installer, otherwise SmartScreen warns.

Both are documented in the README. Once a certificate exists, sign in the bundle
/ installer step and keep the same tag flow; nothing else changes.

## Verify a published release

```bash
# From the release assets
sha256sum -c SHA256SUMS          # macOS: shasum -a 256 -c SHA256SUMS
python3 scripts/verify_manifest.py updates.json updates.json.sig
gh attestation verify PanBan-macos-arm64.zip -R feng-jin/panban
# Signed terminal installation (the release asset carries the release public key):
curl -fsSL https://github.com/feng-jin/panban/releases/latest/download/install.sh | sh
```

## Rollback

- To stop additional clients installing a bad release:
  `gh release edit v0.2.0 --prerelease`. `releases/latest` then serves the
  previous stable release. Clients already on the bad version do not downgrade;
  publish a fixed patch version for them.
- To withdraw a build entirely: delete the release and the tag, fix, and cut a
  new patch version. Do not reuse a tag — clients compare versions, not tags.

## Changelog

`CHANGELOG.md` is generated. Do not hand-edit it: the next `bump.sh` rewrites it
from the same commit range, and the release body is the matching section.
