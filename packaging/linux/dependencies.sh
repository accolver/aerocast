#!/usr/bin/env bash
# Ubuntu CI runner: compiler, GPUI, software Vulkan desktop and .deb tools.
set -euo pipefail
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config libfontconfig1-dev libwayland-dev libxcb1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libvulkan-dev libssl-dev \
  mesa-vulkan-drivers fonts-dejavu-core dbus-x11 python3-dbus-next xvfb xauth x11-utils \
  dpkg-dev desktop-file-utils bubblewrap xdotool
