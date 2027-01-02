#!/bin/sh
# Run in the directory that holds the verified archives. Writes install.sh, which pins their checksums.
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
script="s|^  VERSION='.*'|  VERSION='$version'|"
for target in aarch64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
  sum=$(checksum "devcode-$target.tar.gz")
  name="sha256_$(printf '%s' "$target" | tr - _)"
  script="$script;s|^  $name='.*'|  $name='$sum'|"
done
sed -e "$script" "$root/install.sh" > install.sh
