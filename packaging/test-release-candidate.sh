#!/bin/sh
# Smoke-test a native disposable candidate without credentials or network URLs.
set -eu
candidate=$(CDPATH='' cd -- "${1:?expected candidate directory}" && pwd)
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
mkdir "$temp/home" "$temp/project"
run() {
  env -i PATH="$PATH" HOME="$temp/home" DEVCODE_CONFIG_DIR="$temp/config" \
    DEVCODE_STATE_DIR="$temp/state" DEVCODE_CREDENTIALS_STORE=file \
    DEVCODE_INSTALL_DIR="$temp/bin" DEVCODE_BASE_URL="file://$candidate" "$@"
}
run sh "$candidate/install.sh"
cd "$temp/project"
run "$temp/bin/devcode" --version
run "$temp/bin/devcode" --help > "$temp/help"
run "$temp/bin/devcode" auth list > "$temp/accounts"
grep -q 'nim  missing' "$temp/accounts"
if run "$temp/bin/devcode" --provider invalid > "$temp/error" 2>&1; then exit 1; fi
grep -q 'unknown provider' "$temp/error"
if run "$temp/bin/devcode" --output jsonl --profile ask 'Explain the test setup' > "$temp/result"; then exit 1; fi
grep -q '"status":"failed"' "$temp/result"
grep -q 'devcode auth login nim' "$temp/result"
run sh "$candidate/install.sh" --uninstall
test ! -e "$temp/bin/devcode"
