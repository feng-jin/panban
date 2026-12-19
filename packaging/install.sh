#!/usr/bin/env sh
set -eu

VERSION="${PANBAN_VERSION:-__PANBAN_VERSION__}"
PUBLIC_KEY_SSH="__PANBAN_RELEASE_PUBLIC_KEY_SSH__"
case "$VERSION" in __*__|"") echo "installer version is unresolved; use a release asset" >&2; exit 2 ;; esac
case "$PUBLIC_KEY_SSH" in __*__|"") echo "installer public key is unresolved; use a release asset" >&2; exit 2 ;; esac
VERSION="${VERSION#v}"
BASE_URL="${PANBAN_RELEASE_BASE_URL:-https://github.com/feng-jin/panban/releases/download/v$VERSION}"
INSTALL_DIR="${PANBAN_INSTALL_DIR:-$HOME/.local/bin}"
CLI_PATH="$INSTALL_DIR/panban"
if [ -L "$CLI_PATH" ] && readlink "$CLI_PATH" | awk '/\/PanBan\.app\/Contents\/MacOS\/panban$/ { found=1 } END { exit !found }'; then
  printf '%s\n' 'This CLI is managed by PanBan Desktop. Update or remove it from Desktop settings.' >&2
  exit 2
fi

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS" in
  Darwin) OS=macos ;;
  Linux) echo "Linux packages are not included in this release; use macOS or Windows" >&2; exit 2 ;;
  *) echo "unsupported OS: $OS; use install.ps1 on Windows" >&2; exit 2 ;;
esac
case "$ARCH" in
  aarch64|arm64) ARCH=arm64 ;;
  x86_64|amd64) ARCH=x64 ;;
  *) echo "unsupported architecture: $ARCH" >&2; exit 2 ;;
esac
LABEL="$OS-$ARCH"
ASSET="panban-cli-$LABEL.tar.gz"
for command in curl ssh-keygen tar awk; do
  command -v "$command" >/dev/null 2>&1 || { echo "missing required command: $command" >&2; exit 2; }
done

TEMP="${TMPDIR:-/tmp}/panban-install-$$"
rm -rf "$TEMP"
mkdir -p "$TEMP"
cleanup() { rm -rf "$TEMP"; }
trap cleanup EXIT HUP INT TERM

download() {
  curl -fsSL --retry 3 --proto '=https' "$BASE_URL/$1" -o "$TEMP/$1"
}
# A file:// base is used by the release smoke test; public installs always use HTTPS.
if [ "${BASE_URL#file://}" != "$BASE_URL" ]; then
  download() { curl -fsSL --retry 3 "$BASE_URL/$1" -o "$TEMP/$1"; }
fi

download SHA256SUMS
download SHA256SUMS.sshsig
download "$ASSET"
printf 'release@panban %s\n' "$PUBLIC_KEY_SSH" > "$TEMP/allowed_signers"
ssh-keygen -Y verify -f "$TEMP/allowed_signers" -I release@panban \
  -n file -s "$TEMP/SHA256SUMS.sshsig" < "$TEMP/SHA256SUMS" \
  || { echo 'release checksum signature verification failed' >&2; exit 1; }
EXPECTED="$(awk -v name="$ASSET" '$2 == name {print $1}' "$TEMP/SHA256SUMS")"
[ -n "$EXPECTED" ] || { echo "release manifest does not contain $ASSET" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "$TEMP/$ASSET" | awk '{print $1}')"
else
  ACTUAL="$(shasum -a 256 "$TEMP/$ASSET" | awk '{print $1}')"
fi
[ "$EXPECTED" = "$ACTUAL" ] || { echo 'terminal package checksum mismatch' >&2; exit 1; }

tar -xzf "$TEMP/$ASSET" -C "$TEMP"
PACKAGE="$TEMP/panban-cli-$LABEL"
"$PACKAGE/panban" --version >/dev/null
mkdir -p "$INSTALL_DIR"
install -m 755 "$PACKAGE/panban" "$INSTALL_DIR/.panban.tmp.$$"
mv -f "$INSTALL_DIR/.panban.tmp.$$" "$INSTALL_DIR/panban"
if [ -d "$PACKAGE/completions" ]; then
  COMPLETIONS="$HOME/.local/share/panban/completions"
  mkdir -p "$COMPLETIONS"
  cp -R "$PACKAGE/completions/"* "$COMPLETIONS/"
fi
if [ -f "$PACKAGE/panban.1" ]; then
  mkdir -p "$HOME/.local/share/man/man1"
  cp "$PACKAGE/panban.1" "$HOME/.local/share/man/man1/panban.1"
fi

printf 'installed PanBan %s to %s\n' "$VERSION" "$INSTALL_DIR/panban"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) printf 'add %s to PATH, then run: panban --help\n' "$INSTALL_DIR" ;;
esac
