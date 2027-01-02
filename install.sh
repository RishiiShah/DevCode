#!/bin/sh
# Installs the DevCode release binary named below. Usage: sh install.sh [--rollback | --uninstall]
# Env: DEVCODE_INSTALL_DIR (default: $HOME/.local/bin),
#      DEVCODE_BASE_URL (download directory URL, overrides the GitHub release location)
main() {
  set -eu
  # packaging/prepare-release.sh fills in these values.
  VERSION='v0.1.0-beta.7'
  sha256_aarch64_apple_darwin='1069a66183518ebc6f4a41c79c94d3e3d5288b037f8da0ece3274d6343ae5211'
  sha256_aarch64_unknown_linux_gnu='a50e4e64b4e301dfbc8d6ab54974ad7185e9fea3400608cc1dc40c3e8b798776'
  sha256_x86_64_unknown_linux_gnu='74973b28dcb707b9ba8d8a5692f12d460586997cedfd0d61ab67f48049469465'
  sha256_x86_64_pc_windows_msvc='bc9cb1571982d580f1c7e19f4d55ba62f5b1e5fd3ab6bc9cb28e0dcd27a53058'
  DEST="${DEVCODE_INSTALL_DIR:-$HOME/.local/bin}"
  # Windows runs this script in Git Bash.
  case "$(uname -s)" in MINGW*|MSYS*) exe=.exe ;; *) exe= ;; esac
  action=install
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --rollback|--uninstall)
        test "$action" = install || { echo 'choose one lifecycle action' >&2; exit 1; }
        action=${1#--} ;;
      --no-modify-path) ;; # This installer never edits shell startup files.
      *) echo "unknown option: $1" >&2; exit 1 ;;
    esac
    shift
  done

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
    for file in "$DEST/devcode$exe" "$DEST/devcode.previous" "$DEST/devcode.NOTICES" "$DEST/devcode.previous.NOTICES"; do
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
      cp -p "$DEST/devcode.previous" "$stage/devcode$exe"
      "$stage/devcode$exe" --version >/dev/null || {
        echo "previous version cannot run; $DEST/devcode$exe is unchanged" >&2; exit 1;
      }
      if [ -f "$DEST/devcode.previous.NOTICES" ]; then
        cp -p "$DEST/devcode.previous.NOTICES" "$stage/NOTICES"
        mv -f "$stage/NOTICES" "$DEST/devcode.NOTICES"
      fi
      mv -f "$stage/devcode$exe" "$DEST/devcode$exe"
      echo "restored $DEST/devcode$exe"
    else
      rm -f "$DEST/devcode$exe" "$DEST/devcode.previous" "$DEST/devcode.NOTICES" "$DEST/devcode.previous.NOTICES"
      echo "removed DevCode binaries from $DEST; user data preserved"
    fi
    exit 0
  fi
  for dependency in curl tar install mktemp; do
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
    Darwin-arm64) target=aarch64-apple-darwin expected=$sha256_aarch64_apple_darwin ;;
    Linux-aarch64 | Linux-arm64)
      target=aarch64-unknown-linux-gnu expected=$sha256_aarch64_unknown_linux_gnu ;;
    Linux-x86_64) target=x86_64-unknown-linux-gnu expected=$sha256_x86_64_unknown_linux_gnu ;;
    MINGW*-x86_64 | MSYS*-x86_64) target=x86_64-pc-windows-msvc expected=$sha256_x86_64_pc_windows_msvc ;;
    *) echo "unsupported platform: $os $arch; see README for source installation" >&2; exit 1 ;;
  esac

  test -n "$expected" || { echo "$VERSION has no binary for $target; see README for source installation" >&2; exit 1; }

  base="${DEVCODE_BASE_URL:-https://github.com/RishiiShah/DevCode/releases/download/$VERSION}"
  archive="devcode-$target.tar.gz"

  tmp=$(mktemp -d)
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

  tar -xzf "$tmp/$archive" -C "$tmp" "devcode$exe" devcode-THIRD-PARTY-NOTICES.txt
  test -f "$tmp/devcode$exe" && test ! -L "$tmp/devcode$exe" || exit 1
  test -s "$tmp/devcode-THIRD-PARTY-NOTICES.txt" && test ! -L "$tmp/devcode-THIRD-PARTY-NOTICES.txt" || exit 1
  mkdir -p "$DEST"
  lock_destination
  install -m 755 "$tmp/devcode$exe" "$stage/devcode$exe"
  install -m 644 "$tmp/devcode-THIRD-PARTY-NOTICES.txt" "$stage/NOTICES"
  if ! reported=$("$stage/devcode$exe" --version); then
    echo 'candidate cannot run; Linux needs glibc 2.39 or newer and libdbus-1.so.3' >&2
    exit 1
  fi
  if [ "$reported" != "devcode ${VERSION#v}" ]; then
    echo "expected $VERSION, received $reported" >&2
    exit 1
  fi
  # The same version or a broken binary must not replace the only copy of the version before it.
  if [ -f "$DEST/devcode$exe" ] && installed=$("$DEST/devcode$exe" --version 2>/dev/null) &&
    [ "$installed" != "$reported" ]; then
    cp -p "$DEST/devcode$exe" "$stage/previous"
    if [ -f "$DEST/devcode.NOTICES" ]; then
      cp -p "$DEST/devcode.NOTICES" "$stage/previous-notices"
      mv -f "$stage/previous-notices" "$DEST/devcode.previous.NOTICES"
    else
      rm -f "$DEST/devcode.previous.NOTICES"
    fi
    mv -f "$stage/previous" "$DEST/devcode.previous"
  fi
  mv -f "$stage/NOTICES" "$DEST/devcode.NOTICES"
  mv -f "$stage/devcode$exe" "$DEST/devcode$exe"
  echo "$reported"
  echo "installed $DEST/devcode$exe"
  case ":$PATH:" in
    *":$DEST:"*) ;;
    *) echo "add $DEST to PATH, for example: export PATH=\"$DEST:\$PATH\"" ;;
  esac
}
main "$@"
