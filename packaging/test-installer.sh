#!/bin/sh
# Local signing fixture only. Never use this disposable key for releases.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
cd "$temp"
minisign -G -W -p test.pub -s test.key >/dev/null
printf '#!/bin/sh\ntest "$1" = --version || exit 1\necho smoke > "$DEVCODE_INSTALL_DIR.smoke"\necho devcode 1.0.0\n' > devcode
chmod 755 devcode
for target in aarch64-apple-darwin x86_64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  tar -czf "devcode-$target.tar.gz" devcode
done
sh "$root/packaging/prepare-release.sh" test.pub
minisign -S -s test.key -m SHA256SUMS
export DEVCODE_INSTALL_DIR="$temp/bin" DEVCODE_BASE_URL="file://$temp"
sh install.sh --version v1.0.0 --no-modify-path
test -f "$temp/bin.smoke"
cmp devcode bin/devcode
printf 'keep me\n' > bin/devcode
reject() {
  if sh install.sh "$@"; then echo "unexpected install" >&2; exit 1; fi
  test "$(cat bin/devcode)" = "keep me"
}
reject --version v2.0.0
cp SHA256SUMS original
echo altered >> SHA256SUMS
reject
cp original SHA256SUMS
cat original >> SHA256SUMS
minisign -S -s test.key -m SHA256SUMS
reject
cp original SHA256SUMS
minisign -S -s test.key -m SHA256SUMS
for file in *.tar.gz; do echo altered >> "$file"; done
reject
rm SHA256SUMS.minisig
reject
