#!/bin/sh
# Run offline in a fresh directory with both verified beta archives.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
key=$(sed -n '2p' "${1:?expected minisign public key file}")
version=${2:?expected release tag, such as v0.1.0}
test ! -e DO-NOT-PUBLISH.txt && test ! -e disposable.pub || {
  echo 'disposable candidate cannot be prepared for release' >&2; exit 1;
}
if grep -q '^untrusted comment: DevCode disposable key' "$1"; then
  echo 'disposable signing key rejected' >&2; exit 1
fi
printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([-+][A-Za-z0-9.+-]+)?$' || {
  echo 'invalid release tag' >&2; exit 1;
}
package_version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -1)
test "$version" = "v$package_version" || { echo 'release tag differs from Cargo.toml' >&2; exit 1; }
case "$key" in
  RW*) ;;
  *) echo 'invalid minisign public key' >&2; exit 1 ;;
esac
case "$key" in *[!A-Za-z0-9+/=]*) exit 1 ;; esac
test "${#key}" = 56 || { echo 'invalid key length' >&2; exit 1; }
pin=${DEVCODE_RELEASE_KEY_SHA256:?set the independently approved release key fingerprint}
if command -v sha256sum >/dev/null 2>&1; then
  fingerprint=$(printf '%s' "$key" | sha256sum | cut -d ' ' -f 1)
else
  fingerprint=$(printf '%s' "$key" | shasum -a 256 | cut -d ' ' -f 1)
fi
test "$fingerprint" = "$pin" || { echo 'release key fingerprint mismatch' >&2; exit 1; }
set -C
test ! -e SHA256SUMS && test ! -e install.sh || { echo 'output already exists' >&2; exit 1; }
set -- devcode-aarch64-apple-darwin.tar.gz devcode-aarch64-unknown-linux-gnu.tar.gz
for archive do test -f "$archive" || { echo "missing $archive" >&2; exit 1; }; done
{
  printf '# devcode-release %s\n' "$version"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$@"
  else
    shasum -a 256 "$@"
  fi
} > SHA256SUMS
sed -e "s|@MINISIGN_PUBLIC_KEY@|$key|" -e "s|@DEVCODE_RELEASE_VERSION@|$version|" "$root/install.sh" > install.sh
