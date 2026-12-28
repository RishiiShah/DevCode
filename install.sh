#!/bin/sh
# Installs a DevCode release binary. Usage: sh install.sh [--version VERSION | --rollback | --uninstall]
# Env: DEVCODE_INSTALL_DIR (default: $HOME/.local/bin), DEVCODE_REPO (default: RishiiShah/DevCode),
#      DEVCODE_BASE_URL (download directory URL, overrides the GitHub release location)
main() {
  set -eu
  public_key='@MINISIGN_PUBLIC_KEY@'
  case "$public_key" in
    RW*) ;;
    *) echo "unprepared installer: pin a minisign public key with packaging/prepare-release.sh" >&2; exit 1 ;;
  esac
  REPO="${DEVCODE_REPO:-RishiiShah/DevCode}"
  DEST="${DEVCODE_INSTALL_DIR:-$HOME/.local/bin}"
  VERSION='@DEVCODE_RELEASE_VERSION@'
  action=install
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --version) shift; VERSION=${1:?missing version} ;;
      --rollback|--uninstall)
        test "$action" = install || { echo 'choose one lifecycle action' >&2; exit 1; }
        action=${1#--} ;;
      --no-modify-path) ;; # This installer never edits shell startup files.
      -*) echo "unknown option: $1" >&2; exit 1 ;;
      *) VERSION=$1 ;;
    esac
    shift
  done
  case "$VERSION" in ""|*[!a-zA-Z0-9._+-]*) echo "invalid version" >&2; exit 1 ;; esac

  tmp=
  stage=
  lock=
  cleanup() {
    if [ -n "$tmp" ]; then rm -rf "$tmp"; fi
    if [ -n "$stage" ]; then rm -rf "$stage"; fi
    if [ -n "$lock" ]; then rmdir "$lock"; fi
  }
  trap cleanup EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
  lock_destination() {
    candidate="$DEST/.devcode-install-lock"
    mkdir "$candidate" 2>/dev/null || { echo "installation busy; inspect $candidate" >&2; exit 1; }
    lock=$candidate
    stage=$(mktemp -d "$DEST/.devcode.XXXXXXXX")
    for file in "$DEST/devcode" "$DEST/devcode.previous" "$DEST/devcode.NOTICES" "$DEST/devcode.previous.NOTICES"; do
      if [ -L "$file" ] || { [ -e "$file" ] && [ ! -f "$file" ]; }; then
        echo "unsafe destination: $file" >&2
        exit 1
      fi
    done
  }
  if [ "$action" != install ]; then
    test -d "$DEST" || { echo "installation directory missing" >&2; exit 1; }
    lock_destination
    if [ "$action" = rollback ]; then
      test -f "$DEST/devcode.previous" || { echo "previous version missing" >&2; exit 1; }
      cp -p "$DEST/devcode.previous" "$stage/devcode"
      "$stage/devcode" --version >/dev/null || {
        echo "previous version cannot run; $DEST/devcode is unchanged" >&2; exit 1;
      }
      if [ -f "$DEST/devcode.previous.NOTICES" ]; then
        cp -p "$DEST/devcode.previous.NOTICES" "$stage/NOTICES"
        mv -f "$stage/NOTICES" "$DEST/devcode.NOTICES"
      fi
      mv -f "$stage/devcode" "$DEST/devcode"
      echo "restored $DEST/devcode"
    else
      rm -f "$DEST/devcode" "$DEST/devcode.previous" "$DEST/devcode.NOTICES" "$DEST/devcode.previous.NOTICES"
      echo "removed DevCode binaries from $DEST; user data preserved"
    fi
    exit 0
  fi
  for dependency in minisign curl tar awk install mktemp; do
    command -v "$dependency" >/dev/null 2>&1 || {
      echo "$dependency is required; install it and retry" >&2; exit 1;
    }
  done
  command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 || {
    echo 'sha256sum or shasum is required' >&2; exit 1;
  }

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
  curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"
  curl -fsSL "$base/SHA256SUMS.minisig" -o "$tmp/SHA256SUMS.minisig"
  minisign -V -q -P "$public_key" -m "$tmp/SHA256SUMS"
  signed_version=$(awk '
    $1 == "#" && $2 == "devcode-release" { count++; version = $3; if (NF != 3) exit 1 }
    END { if (count != 1 || version !~ /^v[0-9]+\.[0-9]+\.[0-9]+([-+][A-Za-z0-9.+-]+)?$/) exit 1; print version }
  ' "$tmp/SHA256SUMS") || { echo 'invalid signed release version' >&2; exit 1; }
  if [ "$VERSION" != latest ] && [ "${VERSION#v}" != "${signed_version#v}" ]; then
    echo "requested $VERSION, signed release is $signed_version" >&2
    exit 1
  fi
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

  tar -xzf "$tmp/$archive" -C "$tmp" devcode devcode-THIRD-PARTY-NOTICES.txt
  test -f "$tmp/devcode" && test ! -L "$tmp/devcode" || exit 1
  test -s "$tmp/devcode-THIRD-PARTY-NOTICES.txt" && test ! -L "$tmp/devcode-THIRD-PARTY-NOTICES.txt" || exit 1
  mkdir -p "$DEST"
  lock_destination
  install -m 755 "$tmp/devcode" "$stage/devcode"
  install -m 644 "$tmp/devcode-THIRD-PARTY-NOTICES.txt" "$stage/NOTICES"
  if ! reported=$("$stage/devcode" --version); then
    echo 'candidate cannot run; check platform compatibility and Linux glibc/libdbus-1.so.3' >&2
    exit 1
  fi
  if [ "$reported" != "devcode ${signed_version#v}" ]; then
    echo "expected $signed_version, received $reported" >&2
    exit 1
  fi
  # The same version or a broken binary must not replace the only copy of the version before it.
  if [ -f "$DEST/devcode" ] && installed=$("$DEST/devcode" --version 2>/dev/null) &&
    [ "$installed" != "$reported" ]; then
    cp -p "$DEST/devcode" "$stage/previous"
    if [ -f "$DEST/devcode.NOTICES" ]; then
      cp -p "$DEST/devcode.NOTICES" "$stage/previous-notices"
      mv -f "$stage/previous-notices" "$DEST/devcode.previous.NOTICES"
    else
      rm -f "$DEST/devcode.previous.NOTICES"
    fi
    mv -f "$stage/previous" "$DEST/devcode.previous"
  fi
  mv -f "$stage/NOTICES" "$DEST/devcode.NOTICES"
  mv -f "$stage/devcode" "$DEST/devcode"
  echo "$reported"
  echo "installed $DEST/devcode"
  case ":$PATH:" in
    *":$DEST:"*) ;;
    *) echo "add $DEST to PATH, for example: export PATH=\"$DEST:\$PATH\"" ;;
  esac
}
main "$@"
