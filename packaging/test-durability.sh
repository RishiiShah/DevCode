#!/bin/sh
# Run only against a disposable, capacity-limited filesystem.
set -eu
temp=$(mktemp -d)
mount="$temp/mount"
mkdir "$mount"
mounted=0
cleanup() {
  if [ "$mounted" = 1 ]; then
    case "$(uname -s)" in
      Darwin) hdiutil detach "$mount" >/dev/null || { echo "Unmount failed; retained $temp" >&2; return 1; } ;;
      Linux) sudo umount "$mount" || { echo "Unmount failed; retained $temp" >&2; return 1; } ;;
    esac
  fi
  rm -rf "$temp"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
case "$(uname -s)" in
  Darwin)
    hdiutil create -size 64m -fs HFS+ -volname DevCodeH13 "$temp/capacity.dmg"
    hdiutil attach -nobrowse -noautoopen -mountpoint "$mount" "$temp/capacity.dmg"
    mounted=1 ;;
  Linux)
    sudo mount -t tmpfs -o "size=64m,mode=0700,uid=$(id -u),gid=$(id -g)" tmpfs "$mount"
    mounted=1 ;;
  *) echo 'Unsupported capacity test platform' >&2; exit 1 ;;
esac
DEVCODE_H13_CAPACITY_ROOT="$mount" DEVCODE_STATE_DIR="$mount/state" DEVCODE_CREDENTIALS_STORE=file \
  cargo test --locked --test h13_durability enospc_preserves_recovery -- --ignored --exact
