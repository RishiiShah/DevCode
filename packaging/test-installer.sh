#!/bin/sh
# Local signing fixture only. Never use this disposable key for releases.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
cd "$temp"
minisign -G -W -p test.pub -s test.key >/dev/null
# Minisign 2 defaults to a different key format. The installer pins Ed25519 keys.
if [ "$(sed -n '2s/^\(..\).*/\1/p' test.pub)" != RW ]; then
  minisign -G -E -f -W -p test.pub -s test.key >/dev/null
fi
key=$(sed -n '2p' test.pub)
if command -v sha256sum >/dev/null 2>&1; then
  DEVCODE_RELEASE_KEY_SHA256=$(printf '%s' "$key" | sha256sum | cut -d ' ' -f 1)
else
  DEVCODE_RELEASE_KEY_SHA256=$(printf '%s' "$key" | shasum -a 256 | cut -d ' ' -f 1)
fi
export DEVCODE_RELEASE_KEY_SHA256
{ echo 'untrusted comment: DevCode disposable key; never publish'; sed -n '2p' test.pub; } > dev.pub
if sh "$root/packaging/prepare-release.sh" dev.pub v0.1.0-beta.5; then exit 1; fi
if DEVCODE_RELEASE_KEY_SHA256=invalid sh "$root/packaging/prepare-release.sh" test.pub v0.1.0-beta.5; then exit 1; fi
printf '#!/bin/sh\ntest "$1" = --version || exit 1\necho smoke > "$DEVCODE_INSTALL_DIR.smoke"\necho devcode 0.1.0-beta.5\n' > devcode
chmod 755 devcode
echo 'Fixture notices' > devcode-THIRD-PARTY-NOTICES.txt
for target in aarch64-apple-darwin aarch64-unknown-linux-gnu; do
  tar -czf "devcode-$target.tar.gz" devcode devcode-THIRD-PARTY-NOTICES.txt
done
sh "$root/packaging/prepare-release.sh" test.pub v0.1.0-beta.5
minisign -S -s test.key -m SHA256SUMS
export DEVCODE_INSTALL_DIR="$temp/bin" DEVCODE_BASE_URL="file://$temp"
# The fixture executable is a portable shell script. Simulate the beta CPU only.
mkdir "$temp/platform"
printf '#!/bin/sh\nif [ "$1" = -m ]; then echo arm64; else exec /usr/bin/uname "$@"; fi\n' > "$temp/platform/uname"
chmod 755 "$temp/platform/uname"
export PATH="$temp/platform:$PATH"
sh install.sh --version v0.1.0-beta.5 --no-modify-path
test -f "$temp/bin.smoke"
cmp devcode bin/devcode
cmp devcode-THIRD-PARTY-NOTICES.txt bin/devcode.NOTICES
printf 'keep me\n' > bin/devcode
reject() {
  if sh install.sh "$@"; then echo "unexpected install" >&2; exit 1; fi
  test "$(cat bin/devcode)" = "keep me"
}
cp SHA256SUMS.minisig valid.sig
echo invalid > SHA256SUMS.minisig
reject
mv valid.sig SHA256SUMS.minisig
if PATH="$temp/missing-tools" /bin/sh install.sh 2> "$temp/dependency-error"; then exit 1; fi
grep -q 'minisign is required' "$temp/dependency-error"
reject --version v0.1.0-beta.6
cp SHA256SUMS original
echo altered >> SHA256SUMS
reject
cp original SHA256SUMS
cat original >> SHA256SUMS
minisign -S -s test.key -m SHA256SUMS
reject
cp original SHA256SUMS
minisign -S -s test.key -m SHA256SUMS
mkdir backup
for file in *.tar.gz; do cp "$file" backup/; echo altered >> "$file"; done
reject
for file in backup/*.tar.gz; do mv "$file" .; done
rm SHA256SUMS.minisig
reject

# F3: platform guard checks with stubbed uname/getconf/sysctl.
stubs="$temp/stubs"
mkdir -p "$stubs"
expect_fail_msg() {
  want="$1"
  shift
  if out=$(PATH="$stubs:$PATH" sh install.sh --no-modify-path 2>&1); then
    echo "expected installer refusal for '$want'" >&2
    exit 1
  fi
  printf '%s\n' "$out" | grep -qi "$want" || {
    echo "expected '$want' in installer output, got: $out" >&2
    exit 1
  }
}

# Non-glibc Linux refused.
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo Linux; else echo x86_64; fi\n' > "$stubs/uname"
printf '#!/bin/sh\nexit 1\n' > "$stubs/getconf"
chmod 755 "$stubs/uname" "$stubs/getconf"
expect_fail_msg "glibc"

# A real x86_64 Linux installation must still be refused.
printf '#!/bin/sh\necho "glibc 2.39"\n' > "$stubs/getconf"
expect_fail_msg "unsupported platform: Linux x86_64"

# Unsupported OS refused.
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo FreeBSD; else echo x86_64; fi\n' > "$stubs/uname"
chmod 755 "$stubs/uname"
expect_fail_msg "unsupported"

# macOS under Rosetta selects aarch64-apple-darwin.
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo Darwin; else echo x86_64; fi\n' > "$stubs/uname"
printf '#!/bin/sh\nif [ "$1" = -n ] && [ "$2" = sysctl.proc_translated ]; then echo 1; else exit 1; fi\n' > "$stubs/sysctl"
chmod 755 "$stubs/uname" "$stubs/sysctl"
cp original SHA256SUMS
minisign -S -s test.key -m SHA256SUMS >/dev/null
rm -f "$temp/bin/devcode"
PATH="$stubs:$PATH" sh install.sh --version v0.1.0-beta.5 --no-modify-path
test -f "$temp/bin/devcode"

# Upgrade, rollback and uninstall affect only the two binary paths.
mkdir -p "$temp/bin-data"
echo settings > "$temp/bin-data/settings"
sed 's/devcode 0.1.0-beta.5/devcode 0.1.0-beta.6/' devcode > next
mv next devcode
chmod 755 devcode
echo 'Fixture notices v2' > devcode-THIRD-PARTY-NOTICES.txt
for target in aarch64-apple-darwin aarch64-unknown-linux-gnu; do
  tar -czf "devcode-$target.tar.gz" devcode devcode-THIRD-PARTY-NOTICES.txt
done
rm SHA256SUMS SHA256SUMS.minisig install.sh
sh "$root/packaging/prepare-release.sh" test.pub v0.1.0-beta.5
# Simulate a separately approved next release with the same disposable key.
sed 's/v0.1.0-beta.5/v0.1.0-beta.6/' SHA256SUMS > next-sums
mv next-sums SHA256SUMS
minisign -S -s test.key -m SHA256SUMS >/dev/null
sh install.sh --version v0.1.0-beta.6
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.6'
test "$(cat bin/devcode.NOTICES)" = 'Fixture notices v2'
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.5'
# Reinstalling the current version keeps the rollback copy of the version before it.
sh install.sh --version v0.1.0-beta.6
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.5'
test "$(cat bin/devcode.previous.NOTICES)" = 'Fixture notices'
# A broken installed binary does not replace the rollback copy either.
printf '#!/bin/sh\nexit 1\n' > bin/devcode
sh install.sh --version v0.1.0-beta.6
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.5'
# Rollback refuses a previous binary that cannot run.
cp -p bin/devcode.previous bin/saved
printf '#!/bin/sh\nexit 1\n' > bin/devcode.previous
if sh install.sh --rollback; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.6'
mv bin/saved bin/devcode.previous
sh install.sh --rollback
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.5'
test "$(cat bin/devcode.NOTICES)" = 'Fixture notices'

# Failure before replacement preserves the installed binary.
printf '#!/bin/sh\nexit 1\n' > "$stubs/install"
chmod 755 "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh --version v0.1.0-beta.6; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.5'
test ! -e bin/.devcode-install-lock
printf '#!/bin/sh\nprintf "#!/bin/sh\\nexit 1\\n" > "$4"\nchmod 755 "$4"\n' > "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh --version v0.1.0-beta.6; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.5'
test ! -e bin/.devcode-install-lock
printf '#!/bin/sh\nkill -TERM "$PPID"\nexit 1\n' > "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh --version v0.1.0-beta.6; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.5'
test ! -e bin/.devcode-install-lock
mv bin/devcode.previous bin/saved
ln -s "$temp/bin-data/settings" bin/devcode.previous
if sh install.sh --rollback; then exit 1; fi
test "$(cat "$temp/bin-data/settings")" = settings
rm bin/devcode.previous
mv bin/saved bin/devcode.previous
sh install.sh --uninstall
test ! -e bin/devcode && test ! -e bin/devcode.previous
test ! -e bin/devcode.NOTICES && test ! -e bin/devcode.previous.NOTICES
test "$(cat "$temp/bin-data/settings")" = settings
