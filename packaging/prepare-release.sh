#!/bin/sh
# Run offline in a fresh directory with all four trusted archives.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
key=$(sed -n '2p' "${1:?expected minisign public key file}")
case "$key" in
  RW*) ;;
  *) echo 'invalid minisign public key' >&2; exit 1 ;;
esac
case "$key" in *[!A-Za-z0-9+/=]*) exit 1 ;; esac
test "${#key}" = 56 || { echo 'invalid key length' >&2; exit 1; }
set -C
set -- devcode-aarch64-apple-darwin.tar.gz devcode-x86_64-apple-darwin.tar.gz \
  devcode-aarch64-unknown-linux-gnu.tar.gz devcode-x86_64-unknown-linux-gnu.tar.gz
for archive do test -f "$archive" || { echo "missing $archive" >&2; exit 1; }; done
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$@" > SHA256SUMS
else
  shasum -a 256 "$@" > SHA256SUMS
fi
sed "s|@MINISIGN_PUBLIC_KEY@|$key|" "$root/install.sh" > install.sh
