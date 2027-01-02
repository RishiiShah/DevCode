#!/bin/sh
# Installer checks with a fixture binary. Uses no network.
set -eu
root=$(CDPATH='' cd -- "$(dirname "$0")/.." && pwd)
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
cd "$temp"
pack() {
  for target in aarch64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
    tar -czf "devcode-$target.tar.gz" devcode devcode-THIRD-PARTY-NOTICES.txt
  done
  cp devcode devcode.exe
  tar -czf devcode-x86_64-pc-windows-msvc.tar.gz devcode.exe devcode-THIRD-PARTY-NOTICES.txt
}
printf '#!/bin/sh\ntest "$1" = --version || exit 1\necho smoke > "$DEVCODE_INSTALL_DIR.smoke"\necho devcode 0.1.0-beta.7\n' > devcode
chmod 755 devcode
echo 'Fixture notices' > devcode-THIRD-PARTY-NOTICES.txt
pack
if sh "$root/packaging/prepare-release.sh" v0.1.0; then exit 1; fi
sh "$root/packaging/prepare-release.sh" v0.1.0-beta.7
export DEVCODE_INSTALL_DIR="$temp/bin" DEVCODE_BASE_URL="file://$temp"
# The fixture executable is a portable shell script. Simulate the beta CPU only.
mkdir "$temp/platform"
printf '#!/bin/sh\nif [ "$1" = -m ]; then echo arm64; else exec /usr/bin/uname "$@"; fi\n' > "$temp/platform/uname"
chmod 755 "$temp/platform/uname"
export PATH="$temp/platform:$PATH"
sh < install.sh
test -f "$temp/bin.smoke"
cmp devcode bin/devcode
cmp devcode-THIRD-PARTY-NOTICES.txt bin/devcode.NOTICES
printf 'keep me\n' > bin/devcode
reject() {
  if sh install.sh "$@"; then echo "unexpected install" >&2; exit 1; fi
  test "$(cat bin/devcode)" = "keep me"
}
if PATH="$temp/missing-tools" /bin/sh install.sh 2> "$temp/dependency-error"; then exit 1; fi
grep -q 'curl is required' "$temp/dependency-error"
reject --version v0.1.0-beta.8
mkdir backup
for file in *.tar.gz; do cp "$file" backup/; echo altered >> "$file"; done
reject
rm ./*.tar.gz
reject
mv backup/*.tar.gz .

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

# x86_64 Linux and Git Bash on Windows each get their own archive.
printf '#!/bin/sh\necho "glibc 2.39"\n' > "$stubs/getconf"
PATH="$stubs:$PATH" sh install.sh | grep -q 'downloading devcode-x86_64-unknown-linux-gnu.tar.gz'
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo MINGW64_NT-10.0-26100; else echo x86_64; fi\n' > "$stubs/uname"
PATH="$stubs:$PATH" sh install.sh
test -f bin/devcode.exe
PATH="$stubs:$PATH" sh install.sh --uninstall
test ! -e bin/devcode.exe
# A release without a binary for this platform says so.
cp install.sh pinned
sed "s/^  sha256_x86_64_pc_windows_msvc='.*'/  sha256_x86_64_pc_windows_msvc=''/" pinned > install.sh
expect_fail_msg "no binary for x86_64-pc-windows-msvc"
mv pinned install.sh

# Unsupported OS refused.
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo FreeBSD; else echo x86_64; fi\n' > "$stubs/uname"
chmod 755 "$stubs/uname"
expect_fail_msg "unsupported"

# macOS under Rosetta selects aarch64-apple-darwin.
printf '#!/bin/sh\nif [ "$1" = -s ]; then echo Darwin; else echo x86_64; fi\n' > "$stubs/uname"
printf '#!/bin/sh\nif [ "$1" = -n ] && [ "$2" = sysctl.proc_translated ]; then echo 1; else exit 1; fi\n' > "$stubs/sysctl"
chmod 755 "$stubs/uname" "$stubs/sysctl"
rm -f "$temp/bin/devcode"
PATH="$stubs:$PATH" sh install.sh --no-modify-path
test -f "$temp/bin/devcode"

# Upgrade, rollback and uninstall affect only the two binary paths.
mkdir -p "$temp/bin-data"
echo settings > "$temp/bin-data/settings"
sed 's/devcode 0.1.0-beta.7/devcode 0.1.0-beta.8/' devcode > next
mv next devcode
chmod 755 devcode
echo 'Fixture notices v2' > devcode-THIRD-PARTY-NOTICES.txt
pack
rm install.sh
sh "$root/packaging/prepare-release.sh" v0.1.0-beta.7
# An installer refuses a binary that reports another version.
if sh install.sh; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.7'
# Simulate the installer of the next release.
sed "s/VERSION='v0.1.0-beta.7'/VERSION='v0.1.0-beta.8'/" install.sh > next-install
mv next-install install.sh
sh install.sh
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.8'
test "$(cat bin/devcode.NOTICES)" = 'Fixture notices v2'
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.7'
# Reinstalling the current version keeps the rollback copy of the version before it.
sh install.sh
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.7'
test "$(cat bin/devcode.previous.NOTICES)" = 'Fixture notices'
# A broken installed binary does not replace the rollback copy either.
printf '#!/bin/sh\nexit 1\n' > bin/devcode
sh install.sh
test "$(bin/devcode.previous --version)" = 'devcode 0.1.0-beta.7'
# Rollback refuses a previous binary that cannot run.
cp -p bin/devcode.previous bin/saved
printf '#!/bin/sh\nexit 1\n' > bin/devcode.previous
if sh install.sh --rollback; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.8'
mv bin/saved bin/devcode.previous
sh install.sh --rollback
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.7'
test "$(cat bin/devcode.NOTICES)" = 'Fixture notices'

# Failure before replacement preserves the installed binary.
printf '#!/bin/sh\nexit 1\n' > "$stubs/install"
chmod 755 "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.7'
test ! -e bin/.devcode-install-lock
printf '#!/bin/sh\nprintf "#!/bin/sh\\nexit 1\\n" > "$4"\nchmod 755 "$4"\n' > "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.7'
test ! -e bin/.devcode-install-lock
printf '#!/bin/sh\nkill -TERM "$PPID"\nexit 1\n' > "$stubs/install"
if PATH="$stubs:$PATH" sh install.sh; then exit 1; fi
test "$(bin/devcode --version)" = 'devcode 0.1.0-beta.7'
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
