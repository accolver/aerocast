#!/usr/bin/env bash
set -euo pipefail

# Build & launch the AeroCast Linux / Bazzite prototype natively on Wayland or X11.
# On immutable Fedora Atomic / Bazzite hosts lacking `-devel` headers, this script
# can compile inside a Fedora Distrobox container (`aerocast-build`) and run the
# resulting native binaries directly on the host desktop session.

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

BUILD_ONLY=0
FORCE_DISTROBOX=0
START_HIDDEN=0
DISTROBOX_NAME="${AEROCAST_BUILD_BOX:-aerocast-build}"
DISTROBOX_IMAGE="${AEROCAST_BUILD_IMAGE:-registry.fedoraproject.org/fedora-toolbox:42}"

for arg in "$@"; do
  case "$arg" in
    --build-only) BUILD_ONLY=1 ;;
    --distrobox) FORCE_DISTROBOX=1 ;;
    --hidden) START_HIDDEN=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/run-linux-prototype.sh [OPTIONS]

Options:
  --build-only   Compile release binaries without launching aerocast-daemon
  --distrobox    Force building inside a Fedora Distrobox container (ideal on Bazzite)
  --hidden       Start aerocast-daemon hidden in the background (toggle via `aerocast toggle`)
  -h, --help     Show this help message
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

has_native_build_deps() {
  command -v cargo >/dev/null 2>&1 \
    && command -v pkg-config >/dev/null 2>&1 \
    && pkg-config --exists xkbcommon xkbcommon-x11 2>/dev/null
}

build_native() {
  echo "Building AeroCast Linux prototype natively (Wayland LayerShell + GNOME xdg_toplevel + X11)..."
  RUST_FONTCONFIG_DLOPEN=1 cargo build --release -p cast-daemon -p cast-cli
}

build_in_distrobox() {
  if ! command -v distrobox >/dev/null 2>&1; then
    echo "ERROR: Missing native build headers (libxkbcommon-devel / libxkbcommon-x11-devel) and 'distrobox' was not found." >&2
    echo "Install build headers on Fedora: sudo dnf install cargo rust gcc pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel fontconfig-devel wayland-devel libxcb-devel vulkan-loader-devel" >&2
    echo "Or on Debian/Ubuntu: sudo apt install cargo rustc build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libfontconfig1-dev libwayland-dev libxcb1-dev libvulkan-dev" >&2
    exit 1
  fi

  if ! distrobox list --no-color 2>/dev/null | awk -F'|' '{gsub(/^[ \t]+|[ \t]+$/, "", $2); print $2}' | grep -Fxq "$DISTROBOX_NAME"; then
    echo "Creating Fedora build Distrobox '$DISTROBOX_NAME' ($DISTROBOX_IMAGE)..."
    distrobox create --yes --name "$DISTROBOX_NAME" --image "$DISTROBOX_IMAGE"
  fi

  echo "Ensuring Rust + Linux GPUI build dependencies inside Distrobox '$DISTROBOX_NAME'..."
  distrobox enter "$DISTROBOX_NAME" -- bash -euo pipefail -c '
    if ! command -v cargo >/dev/null 2>&1 || ! pkg-config --exists xkbcommon xkbcommon-x11 2>/dev/null; then
      sudo dnf install -y \
        cargo rust gcc gcc-c++ pkgconf-pkg-config \
        libxkbcommon-devel libxkbcommon-x11-devel \
        fontconfig-devel wayland-devel libxcb-devel vulkan-loader-devel
    fi
    cd "'"$REPO_ROOT"'"
    RUST_FONTCONFIG_DLOPEN=1 cargo build --release -p cast-daemon -p cast-cli
  '
}

if [[ "$FORCE_DISTROBOX" -eq 1 ]]; then
  build_in_distrobox
elif has_native_build_deps; then
  build_native
elif [[ -e /run/ostree-booted ]] || grep -qi "bazzite" /etc/os-release 2>/dev/null; then
  echo "Detected immutable Fedora Atomic / Bazzite host without host -devel headers; building in Distrobox '$DISTROBOX_NAME'..."
  build_in_distrobox
else
  echo "Missing xkbcommon build headers on host; attempting Distrobox build (or install -devel packages directly)..."
  build_in_distrobox
fi

if [[ "$BUILD_ONLY" -eq 1 ]]; then
  echo ""
  echo "Build complete:"
  echo "  Daemon: $REPO_ROOT/target/release/aerocast-daemon"
  echo "  CLI:    $REPO_ROOT/target/release/aerocast"
  exit 0
fi

echo ""
echo "Launching aerocast-daemon on host desktop..."
echo "  - Desktop: ${XDG_CURRENT_DESKTOP:-unknown} (session: ${XDG_SESSION_TYPE:-unknown}, WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-unset})"
echo "  - CLI:     ./target/release/aerocast toggle | status | doctor | plugin list"
echo "  - Keys:    Type to search, Up/Down or Ctrl+N/P, Enter Run, Ctrl+Enter Secondary, Ctrl+K Actions, Esc Back/Hide"
echo "  - Tip:     Bind a KDE/GNOME keyboard shortcut to '$REPO_ROOT/target/release/aerocast toggle'"
echo ""

if [[ "$START_HIDDEN" -eq 1 ]]; then
  exec ./target/release/aerocast-daemon --hidden
else
  exec ./target/release/aerocast-daemon
fi
