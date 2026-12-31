#!/usr/bin/env bash
# Render one source of artwork for Inno Setup and macOS iconutil.
set -euo pipefail
icons=target/icons/AeroCast.iconset
mkdir -p "$icons"
for size in 16 32 128 256 512; do
  rsvg-convert -w "$size" -o "$icons/icon_${size}x${size}.png" docs/assets/aerocast.svg
  rsvg-convert -w "$((size * 2))" -o "$icons/icon_${size}x${size}@2x.png" docs/assets/aerocast.svg
done
convert "$icons/icon_512x512.png" -define icon:auto-resize=256,64,48,32,16 target/icons/AeroCast.ico
