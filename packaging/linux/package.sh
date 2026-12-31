#!/usr/bin/env bash
set -euo pipefail
: "${VERSION:?Set VERSION to the workspace version}"
bin=${1:-target/release}
out=target/dist
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$out" "$root/DEBIAN" "$root/usr/bin"
chmod 755 "$root" "$root/DEBIAN"
install -m755 "$bin/aerocast" "$bin/aerocast-daemon" "$root/usr/bin/"
strip --strip-unneeded "$root"/usr/bin/*
install -Dm755 packaging/linux/launch "$root/usr/lib/aerocast/launch"
install -Dm644 docs/assets/aerocast.svg \
  "$root/usr/share/icons/hicolor/scalable/apps/io.aerocast.AeroCast.svg"
desktop="$root/usr/share/applications/io.aerocast.AeroCast.desktop"
install -Dm644 packaging/linux/io.aerocast.AeroCast.desktop "$desktop"
desktop-file-validate "$desktop"

# Ubuntu 24.04 baseline; include dynamically loaded libraries as well as ELF imports.
# '~' sorts a Debian prerelease before the corresponding final version.
arch=$(dpkg --print-architecture)
cat > "$root/DEBIAN/control" <<EOF
Package: aerocast
Version: ${VERSION/-/\~}
Architecture: $arch
Maintainer: AeroCast contributors <accolver@users.noreply.github.com>
Homepage: https://github.com/accolver/aerocast
Section: utils
Priority: optional
Depends: libc6 (>= 2.39), libgcc-s1, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libwayland-client0, libvulkan1
Recommends: xdg-utils, xdg-desktop-portal, fonts-dejavu-core
Description: Keyboard-driven desktop launcher and command palette
 Includes the native AeroCast overlay and its command-line controller.
EOF
dpkg-deb --root-owner-group --build "$root" "$out/aerocast_${VERSION}_${arch}.deb"
