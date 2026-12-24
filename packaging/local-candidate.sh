#!/bin/sh
# Disposable-key, native-platform candidate only. Never publish its artifacts.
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
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
minisign -G -E -W -p "$tmp/key.pub" -s "$tmp/key" >/dev/null 2>&1 ||
  minisign -G -W -p "$tmp/key.pub" -s "$tmp/key" >/dev/null
key=$(sed -n '2p' "$tmp/key.pub")
case "$key" in RW*) ;; *) echo 'expected Ed25519 public key' >&2; exit 1 ;; esac
mkdir "$out"
archive="devcode-$target.tar.gz"
COPYFILE_DISABLE=1 tar --no-xattrs -czf "$out/$archive" -C "$(dirname "$binary")" devcode -C "$root" devcode-THIRD-PARTY-NOTICES.txt
(
  cd "$out"
  printf '# devcode-release v%s\n' "$version" > SHA256SUMS
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$archive" >> SHA256SUMS
  else shasum -a 256 "$archive" >> SHA256SUMS; fi
  minisign -S -s "$tmp/key" -m SHA256SUMS >/dev/null
  minisign -V -p "$tmp/key.pub" -m SHA256SUMS -q
)
sed -e "s|@MINISIGN_PUBLIC_KEY@|$key|" -e "s|@DEVCODE_RELEASE_VERSION@|v$version|" "$root/install.sh" > "$out/install.sh"
{ echo 'untrusted comment: DevCode disposable key; never publish'; sed -n '2p' "$tmp/key.pub"; } > "$out/disposable.pub"
printf 'Disposable local candidate. Never publish.\n' > "$out/DO-NOT-PUBLISH.txt"
(cd "$root"; sh packaging/license-inventory.sh) > "$out/licenses.tsv"
