#!/bin/sh
# Installs a DevCode release binary. Usage: sh install.sh [--version VERSION] [--no-modify-path]
# Env: DEVCODE_INSTALL_DIR (default: $HOME/.local/bin), DEVCODE_REPO (default: RishiiShah/DevCode),
#      DEVCODE_BASE_URL (download directory URL, overrides the GitHub release location)
main() {
  set -eu
  public_key='@MINISIGN_PUBLIC_KEY@'
  case "$public_key" in
    RW*) ;;
    *) echo "unprepared installer: pin a minisign public key with packaging/prepare-release.sh" >&2; exit 1 ;;
  esac
  command -v minisign >/dev/null 2>&1 || { echo 'minisign is required' >&2; exit 1; }

  REPO="${DEVCODE_REPO:-RishiiShah/DevCode}"
  DEST="${DEVCODE_INSTALL_DIR:-$HOME/.local/bin}"
  VERSION=latest
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --version) shift; VERSION=${1:?missing version} ;;
      --no-modify-path) ;; # This installer never edits shell startup files.
      -*) echo "unknown option: $1" >&2; exit 1 ;;
      *) VERSION=$1 ;;
    esac
    shift
  done
  case "$VERSION" in ""|*[!a-zA-Z0-9._-]*) echo "invalid version" >&2; exit 1 ;; esac

  os=$(uname -s)
  arch=$(uname -m)
  if [ "$os" = Darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    arch=arm64
  fi
  if [ "$os" = Linux ] && ! getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
    echo "Linux binaries require glibc and getconf; see README for source installation" >&2
    exit 1
  fi
  case "$os-$arch" in
    Darwin-arm64) target="aarch64-apple-darwin" ;;
    Darwin-x86_64) target="x86_64-apple-darwin" ;;
    Linux-x86_64) target="x86_64-unknown-linux-gnu" ;;
    Linux-aarch64 | Linux-arm64) target="aarch64-unknown-linux-gnu" ;;
    *) echo "unsupported platform: $os $arch" >&2; exit 1 ;;
  esac

  if [ -n "${DEVCODE_BASE_URL:-}" ]; then
    base="$DEVCODE_BASE_URL"
  elif [ "$VERSION" = "latest" ]; then
    base="https://github.com/$REPO/releases/latest/download"
  else
    base="https://github.com/$REPO/releases/download/$VERSION"
  fi
  archive="devcode-$target.tar.gz"

  tmp=$(mktemp -d)
  stage=
  trap 'rm -rf "$tmp"; if [ -n "$stage" ]; then rm -rf "$stage"; fi' EXIT
  curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"
  curl -fsSL "$base/SHA256SUMS.minisig" -o "$tmp/SHA256SUMS.minisig"
  minisign -V -q -P "$public_key" -m "$tmp/SHA256SUMS"
  expected=$(awk -v archive="$archive" '
    NF == 2 && $2 == archive { count++; hash = $1 }
    END { if (count != 1 || length(hash) != 64 || hash ~ /[^0-9a-f]/) exit 1; print hash }
  ' "$tmp/SHA256SUMS") || { echo "missing or invalid checksum for $archive" >&2; exit 1; }
  echo "downloading $archive"
  curl -fsSL "$base/$archive" -o "$tmp/$archive"
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$archive" | cut -d ' ' -f 1)
  else
    actual=$(shasum -a 256 "$tmp/$archive" | cut -d ' ' -f 1)
  fi
  if [ "$expected" != "$actual" ]; then
    echo "checksum mismatch for $archive; not installing" >&2
    exit 1
  fi

  tar -xzf "$tmp/$archive" -C "$tmp" devcode
  test -f "$tmp/devcode" && test ! -L "$tmp/devcode" || exit 1
  mkdir -p "$DEST"
  stage=$(mktemp -d "$DEST/.devcode.XXXXXXXX")
  install -m 755 "$tmp/devcode" "$stage/devcode"
  reported=$("$stage/devcode" --version)
  if [ "$VERSION" != latest ] && [ "$reported" != "devcode ${VERSION#v}" ]; then
    echo "expected $VERSION, received $reported" >&2
    exit 1
  fi
  test ! -d "$DEST/devcode" || { echo "destination is a directory" >&2; exit 1; }
  mv -f "$stage/devcode" "$DEST/devcode"
  echo "$reported"
  echo "installed $DEST/devcode"
  case ":$PATH:" in
    *":$DEST:"*) ;;
    *) echo "add $DEST to PATH, for example: export PATH=\"$DEST:\$PATH\"" ;;
  esac
}
main "$@"
