#!/bin/sh
# Run from the repository root with locked dependencies already cached.
set -eu
temp=$(mktemp)
trap 'rm -f "$temp"' EXIT
printf 'target\tpackage\tlicense\n'
for target in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
  cargo tree --locked --offline --target "$target" --edges normal,build,dev --prefix none --format '{p}|{l}' > "$temp"
  awk -F '|' -v target="$target" '
    NR > 1 {
      sub(/ \(\*\)$/, "", $2)
      if ($2 == "") $2 = "UNDECLARED"
      print target "\t" $1 "\t" $2
    }
  ' "$temp" | LC_ALL=C sort -u
done
