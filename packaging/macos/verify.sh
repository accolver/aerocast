#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
cleanup() {
  if [[ -d "$work/mount/AeroCast.app" ]]; then hdiutil detach "$work/mount"; fi
  rm -rf "$work"
}
trap cleanup EXIT
hdiutil verify "$1"
hdiutil attach -readonly -nobrowse -mountpoint "$work/mount" "$1"
ditto "$work/mount/AeroCast.app" "$work/AeroCast.app"
codesign --verify --deep --strict --verbose "$work/AeroCast.app"
python3 packaging/smoke.py "$work/AeroCast.app/Contents/MacOS"
