#!/bin/sh
# Run in the directory that holds both verified archives. Writes install.sh, which pins their checksums.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
version=${1:?expected release tag, such as v0.1.0}
package_version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -1)
test "$version" = "v$package_version" || { echo 'release tag differs from Cargo.toml' >&2; exit 1; }
test ! -e install.sh || { echo 'install.sh already exists' >&2; exit 1; }
checksum() {
  test -f "$1" || { echo "missing $1" >&2; exit 1; }
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}
darwin=$(checksum devcode-aarch64-apple-darwin.tar.gz)
linux=$(checksum devcode-aarch64-unknown-linux-gnu.tar.gz)
sed -e "s|^  VERSION='.*'|  VERSION='$version'|" \
  -e "s|^  sha256_aarch64_apple_darwin='.*'|  sha256_aarch64_apple_darwin='$darwin'|" \
  -e "s|^  sha256_aarch64_unknown_linux_gnu='.*'|  sha256_aarch64_unknown_linux_gnu='$linux'|" \
  "$root/install.sh" > install.sh
