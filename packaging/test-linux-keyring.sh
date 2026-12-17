#!/bin/sh
# Isolate the bus and keyring files even when run from a desktop session.
set -eu
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
env -i PATH="$PATH" HOME="$home" XDG_RUNTIME_DIR="$home" \
  DEVCODE_CONFIG_DIR="$home/config" DEVCODE_CREDENTIALS_STORE=auto \
  dbus-run-session -- sh -eu -s -- "${1:-target/debug/devcode}" <<'SESSION'
bin=$1
printf fixture | gnome-keyring-daemon --unlock --components=secrets >/dev/null
lookup() { secret-tool lookup service devcode username "$1"; }

printf first | "$bin" auth login nim --with-stdin
test "$(lookup slot:nim)" = first
test ! -e "$DEVCODE_CONFIG_DIR/credentials.json"
"$bin" auth logout nim
secret-tool clear service devcode username credentials-index

# Previous Linux backend wrote a default target attribute.
printf '["nim"]' | secret-tool store --label=index service devcode username credentials-index target default
printf old | secret-tool store --label=fixture service devcode username slot:nim target default
accounts=$("$bin" auth list)
printf "%s\n" "$accounts" | grep -q '^nim  stored'
printf updated | "$bin" auth login nim --with-stdin
test "$(lookup slot:nim)" = updated
printf second | "$bin" auth login gemini --with-stdin
test "$(lookup slot:gemini)" = second
"$bin" auth switch gemini
accounts=$("$bin" auth list)
printf "%s\n" "$accounts" | grep -q '^gemini  stored \*$'
"$bin" auth logout nim
if lookup slot:nim >/dev/null; then exit 1; fi
test "$(lookup slot:gemini)" = second
"$bin" auth logout gemini
if lookup slot:gemini >/dev/null; then exit 1; fi
test "$(lookup credentials-index)" = '[]'
test ! -e "$DEVCODE_CONFIG_DIR/credentials.json"
SESSION
