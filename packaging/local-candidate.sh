#!/bin/sh
# Native-platform candidate only. Never publish its artifacts.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
binary=${1:?expected release binary path}
out=${2:?expected new output directory}
test "$(basename "$binary")" = devcode || { echo 'expected a binary named devcode' >&2; exit 1; }
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) target=aarch64-apple-darwin ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Linux-aarch64) target=aarch64-unknown-linux-gnu ;;
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  *) echo 'unsupported native platform' >&2; exit 1 ;;
esac
version=$("$binary" --version)
test "$version" = "devcode $(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -1)" || {
  echo 'binary version differs from Cargo.toml' >&2; exit 1;
}
version=${version#devcode }
mkdir "$out"
archive="devcode-$target.tar.gz"
COPYFILE_DISABLE=1 tar --no-xattrs -czf "$out/$archive" -C "$(dirname "$binary")" devcode -C "$root" devcode-THIRD-PARTY-NOTICES.txt
if command -v sha256sum >/dev/null 2>&1; then sum=$(sha256sum "$out/$archive" | cut -d ' ' -f 1)
else sum=$(shasum -a 256 "$out/$archive" | cut -d ' ' -f 1); fi
name="sha256_$(printf '%s' "$target" | tr - _)"
sed -e "s|^  VERSION='.*'|  VERSION='v$version'|" -e "s|^  $name='.*'|  $name='$sum'|" "$root/install.sh" > "$out/install.sh"
printf 'Disposable local candidate. Never publish.\n' > "$out/DO-NOT-PUBLISH.txt"
(cd "$root"; sh packaging/license-inventory.sh) > "$out/licenses.tsv"
