#!/bin/sh
# Install a prebuilt nikyu binary for Linux or macOS and verify its SHA-256 checksum.
#
# Usage:
#   sh install.sh [--version VERSION] [--dir INSTALL_DIR] [--target TRIPLE]
#
# Environment variables:
#   NIKYU_VERSION           Release version (e.g. 0.1.1 or v0.1.1). Defaults to latest release.
#   NIKYU_INSTALL_DIR       Destination directory. Defaults to "$HOME/.local/bin".
#   NIKYU_TARGET            Override target triple (e.g. x86_64-unknown-linux-musl).
#   NIKYU_RELEASE_BASE_URL  Override release download base URL (for mirrors or local testing).

set -eu

REPO="Foreseas/Nikyu"
VERSION="${NIKYU_VERSION:-}"
INSTALL_DIR="${NIKYU_INSTALL_DIR:-$HOME/.local/bin}"
TARGET="${NIKYU_TARGET:-}"
BASE_URL="${NIKYU_RELEASE_BASE_URL:-}"

usage() {
    cat <<'EOF'
Install a prebuilt nikyu binary and verify its SHA-256 checksum against SHA256SUMS.

Usage:
  install.sh [OPTIONS]

Options:
  -v, --version VERSION  Release version (e.g. 0.1.1 or v0.1.1; default: latest)
  -d, --dir DIR          Install directory (default: ~/.local/bin)
  -t, --target TRIPLE    Target triple override
  -h, --help             Show this help message

Environment:
  NIKYU_VERSION, NIKYU_INSTALL_DIR, NIKYU_TARGET, NIKYU_RELEASE_BASE_URL
EOF
}

die() {
    printf 'nikyu install: %s\n' "$*" >&2
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        -v|--version)
            [ "$#" -ge 2 ] || die "missing value for $1"
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#--version=}"
            shift
            ;;
        -d|--dir)
            [ "$#" -ge 2 ] || die "missing value for $1"
            INSTALL_DIR="$2"
            shift 2
            ;;
        --dir=*)
            INSTALL_DIR="${1#--dir=}"
            shift
            ;;
        -t|--target)
            [ "$#" -ge 2 ] || die "missing value for $1"
            TARGET="$2"
            shift 2
            ;;
        --target=*)
            TARGET="${1#--target=}"
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown argument: $1 (use --help)"
            ;;
    esac
done

detect_target() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Linux)
            case "$arch" in
                x86_64|amd64)
                    if command -v ldd >/dev/null 2>&1 && ldd --version 2>&1 | grep -qi musl; then
                        printf 'x86_64-unknown-linux-musl\n'
                    else
                        printf 'x86_64-unknown-linux-gnu\n'
                    fi
                    ;;
                aarch64|arm64)
                    printf 'aarch64-unknown-linux-gnu\n'
                    ;;
                *)
                    die "unsupported Linux architecture: $arch (install from source with cargo install --git https://github.com/$REPO --locked nikyu)"
                    ;;
            esac
            ;;
        Darwin)
            case "$arch" in
                arm64|aarch64) printf 'aarch64-apple-darwin\n' ;;
                x86_64)        printf 'x86_64-apple-darwin\n' ;;
                *)
                    die "unsupported macOS architecture: $arch"
                    ;;
            esac
            ;;
        *)
            die "unsupported OS: $os (for Windows use scripts/install.ps1)"
            ;;
    esac
}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "neither sha256sum nor shasum found; cannot verify download"
    fi
}

need_cmd curl
need_cmd tar
need_cmd awk
need_cmd sed

if [ -z "$TARGET" ]; then
    TARGET=$(detect_target)
fi

if [ -z "$VERSION" ]; then
    if [ -n "$BASE_URL" ]; then
        die "NIKYU_VERSION / --version is required when NIKYU_RELEASE_BASE_URL is set"
    fi
    VERSION=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest"         | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p'         | head -n 1)
    [ -n "$VERSION" ] || die "could not determine latest release version from GitHub"
fi
VERSION="${VERSION#v}"

if [ -z "$BASE_URL" ]; then
    BASE_URL="https://github.com/$REPO/releases/download/v$VERSION"
fi
BASE_URL="${BASE_URL%/}"

ARCHIVE="nikyu-$VERSION-$TARGET.tar.gz"
TMPDIR_WORK=$(mktemp -d)
trap 'rm -rf "$TMPDIR_WORK"' EXIT INT TERM

printf 'Downloading %s ...\n' "$ARCHIVE"
curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMPDIR_WORK/$ARCHIVE"
curl -fsSL "$BASE_URL/SHA256SUMS" -o "$TMPDIR_WORK/SHA256SUMS"

EXPECTED=$(awk -v file="$ARCHIVE" '$2 == file || $2 == ("*" file) { print $1; exit }' "$TMPDIR_WORK/SHA256SUMS")
[ -n "$EXPECTED" ] || die "no SHA-256 entry for $ARCHIVE in SHA256SUMS"

ACTUAL=$(sha256_file "$TMPDIR_WORK/$ARCHIVE")
if [ "$ACTUAL" != "$EXPECTED" ]; then
    die "SHA-256 mismatch for $ARCHIVE: expected $EXPECTED, got $ACTUAL"
fi
printf 'Verified SHA-256 (%s)\n' "$ACTUAL"

tar -xzf "$TMPDIR_WORK/$ARCHIVE" -C "$TMPDIR_WORK"
BIN_SRC="$TMPDIR_WORK/nikyu-$VERSION-$TARGET/nikyu"
[ -f "$BIN_SRC" ] || die "archive did not contain expected binary: nikyu-$VERSION-$TARGET/nikyu"

mkdir -p "$INSTALL_DIR"
TMP_BIN="$INSTALL_DIR/.nikyu.tmp.$$"
cp "$BIN_SRC" "$TMP_BIN"
chmod 755 "$TMP_BIN"
mv -f "$TMP_BIN" "$INSTALL_DIR/nikyu"

printf 'Installed %s\n' "$("$INSTALL_DIR/nikyu" --version)"

case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        printf '\n%s is not on your PATH. Add it with:\n' "$INSTALL_DIR"
        printf '  export PATH="%s:$PATH"\n' "$INSTALL_DIR"
        ;;
esac
