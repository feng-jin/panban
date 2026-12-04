# Releasing PanBan

One path: conventional commits → `scripts/bump.sh` → a tag → the `release`
workflow. There is no local "build and upload by hand" step.

## Versioning

- SemVer `MAJOR.MINOR.PATCH`. The single source of truth is
  `[workspace.package].version` in `Cargo.toml`; the tag is `vX.Y.Z`.
- The workflow fails if the tag and `Cargo.toml` disagree, so a release cannot
  be built from a half-bumped tree.
- Pre-release: `vX.Y.Z-rc.1`. Tags containing `-` are published as pre-releases,
  and `releases/latest` (what the in-app updater reads) keeps pointing at the
  last stable version.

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
scripts/bump.sh 0.2.0
```

That script:

1. refuses to run on a dirty tree, off `main`, or with an existing tag;
2. refuses to tag a commit whose `CI` run on `main` is not green
   (`PANBAN_SKIP_CI_CHECK=1` overrides). The release workflow itself does not run
   the tests — that would compile the workspace twice — so this preflight is what
   keeps an untested commit from being tagged;
2. bumps `Cargo.toml` and refreshes `Cargo.lock`;
3. regenerates `CHANGELOG.md` with `git-cliff` (skipped with a warning if the
   tool is not installed);
4. commits `chore(release): v0.2.0`, tags `v0.2.0`, pushes both.

Pushing the tag starts `.github/workflows/release.yml`.

## What the release workflow does

0. Waits for the CI run on the tagged commit and stops unless it passed. The tag
   is pushed seconds after the version commit, so its CI run is usually still
   queued; the workflow waits for it instead of racing it, and refuses a tag on a
   red commit or one that never triggered CI. The build jobs declare
   `needs: verify`, so no artifact is produced before that.
1. Builds three artifacts: macOS arm64 (cross-built on an Intel runner), macOS
   x64, and the Windows Inno Setup installer.
2. Opens each artifact and checks it: the `.app` has an executable, its
   architecture matches, `LSMinimumSystemVersion` is still 13.0 and its signature
   verifies; the installer exists, has a plausible size and carries the version
   resource. A build that exits 0 can still produce the wrong thing.
3. Generates the release body from the commits between the previous tag and this
   one; if `git-cliff` cannot be installed it falls back to a commit list rather
   than publishing an empty body.
4. Writes `SHA256SUMS`, `updates.json` and its Ed25519 signature, then verifies
   that signature against the public key compiled into `crates/updater` — the
   exact check the app performs.
5. Creates a **draft** release, uploads every asset, attests build provenance,
   and only then publishes. A failed upload therefore never leaves a partial
   release behind.

A tag build always compiles from an empty cache: GitHub scopes caches per ref, so
a tag cannot restore the cache the `main` build saved (measured — an exact key
match and a prefix fallback both miss). The three platform builds therefore run
in parallel and the release takes roughly as long as the slowest one.

Re-running without a new tag: **Actions → release → Run workflow** with the tag.
The job is idempotent (`gh release upload --clobber`), so retrying after a
transient failure is safe. Two optional inputs:

- `dry_run` — build and smoke-test the assets, then stop before `publish`. This
  is how a change to the workflow itself is tested without shipping a version.
- `skip_ci_check` — emergency only: publish without waiting for CI. Needed for a
  tag whose CI run has already been pruned (runs are kept 90 days); ordinary
  releases must never use it.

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
- `GITHUB_TOKEN` is provided by Actions; the workflow asks for
  `contents: write`, `id-token: write`, `attestations: write`.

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
```

## Rollback

- To make clients see the previous version again:
  `gh release edit v0.2.0 --prerelease`. `releases/latest` then serves the
  previous stable release, which is what the updater reads.
- To withdraw a build entirely: delete the release and the tag, fix, and cut a
  new patch version. Do not reuse a tag — clients compare versions, not tags.

## Changelog

`CHANGELOG.md` is generated. Do not hand-edit it: the next `bump.sh` rewrites it
from the same commit range, and the release body is the matching section.
