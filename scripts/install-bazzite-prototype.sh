#!/usr/bin/env bash
set -euo pipefail

# Installs the compiled AeroCast Linux/Bazzite prototype into user-writable XDG paths
# (~/.local/bin, ~/.local/share/applications, ~/.config/systemd/user) without touching
# the immutable Bazzite root filesystem.

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_THEME_DIR="${HOME}/.local/share/icons/hicolor"
ICON_DIR="${ICON_THEME_DIR}/scalable/apps"
SYSTEMD_DIR="${HOME}/.config/systemd/user"

if [[ ! -x "$REPO_ROOT/target/release/aerocast-daemon" || ! -x "$REPO_ROOT/target/release/aerocast" ]]; then
  echo "Release binaries not found; building first..."
  "$SCRIPT_DIR/run-linux-prototype.sh" --build-only
fi

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR" "$SYSTEMD_DIR"

install -m 0755 "$REPO_ROOT/target/release/aerocast-daemon" "$BIN_DIR/aerocast-daemon"
install -m 0755 "$REPO_ROOT/target/release/aerocast" "$BIN_DIR/aerocast"
install -m 0644 "$REPO_ROOT/docs/assets/aerocast.svg" "$ICON_DIR/io.aerocast.AeroCast.svg"

cat > "$APP_DIR/io.aerocast.AeroCast.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=AeroCast
GenericName=Command Palette & Launcher
Comment=Fast keyboard-driven command palette and launcher
Exec=${BIN_DIR}/aerocast toggle
Icon=io.aerocast.AeroCast
Terminal=false
Categories=Utility;
StartupNotify=false
StartupWMClass=io.aerocast.AeroCast
EOF

cat > "$SYSTEMD_DIR/aerocast.service" <<'EOF'
[Unit]
Description=AeroCast Command Palette & Launcher Daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart=%h/.local/bin/aerocast-daemon --hidden
Restart=on-failure
RestartSec=1
Environment=RUST_LOG=info

[Install]
WantedBy=graphical-session.target
EOF

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$ICON_THEME_DIR" >/dev/null 2>&1 || true
elif command -v gtk4-update-icon-cache >/dev/null 2>&1; then
  gtk4-update-icon-cache -f -t "$ICON_THEME_DIR" >/dev/null 2>&1 || true
fi
touch "$ICON_THEME_DIR" 2>/dev/null || true

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload || true
fi

DESKTOP_LOWER="$(printf '%s' "${XDG_CURRENT_DESKTOP:-}" | tr '[:upper:]' '[:lower:]')"

cat <<EOF

AeroCast Linux/Bazzite prototype installed to user directories:
  - Binaries: ${BIN_DIR}/aerocast-daemon, ${BIN_DIR}/aerocast
  - Desktop:  ${APP_DIR}/io.aerocast.AeroCast.desktop
  - Icon:     ${ICON_DIR}/io.aerocast.AeroCast.svg
  - Service:  ${SYSTEMD_DIR}/aerocast.service

Next steps:
  1. Start the background daemon now (and autostart on login):
       systemctl --user enable --now aerocast.service
     Or run interactively in a terminal:
       ${BIN_DIR}/aerocast-daemon

  2. Verify health & discovered apps:
       ${BIN_DIR}/aerocast doctor

  3. Bind a global keyboard shortcut to toggle AeroCast:
EOF

if [[ "$DESKTOP_LOWER" == *kde* || "$DESKTOP_LOWER" == *plasma* ]]; then
  cat <<EOF
     [Bazzite KDE Plasma 6 detected]
       System Settings -> Keyboard -> Shortcuts -> Add New -> Command
       Command: ${BIN_DIR}/aerocast toggle
       Shortcut: Meta+Space (or unbind KRunner's Alt+Space first, then bind Alt+Space)
EOF
elif [[ "$DESKTOP_LOWER" == *gnome* ]]; then
  cat <<EOF
     [Bazzite GNOME detected]
       Settings -> Keyboard -> View and Customize Shortcuts -> Custom Shortcuts -> +
       Command: ${BIN_DIR}/aerocast toggle
       Shortcut: Alt+Space (or Super+Space)
EOF
else
  cat <<EOF
     - KDE Plasma 6: System Settings -> Keyboard -> Shortcuts -> Add New -> Command:
         ${BIN_DIR}/aerocast toggle
       (Note: KDE binds Alt+Space to KRunner by default; unbind it or use Meta+Space.)
     - GNOME: Settings -> Keyboard -> View and Customize Shortcuts -> Custom Shortcuts:
         ${BIN_DIR}/aerocast toggle
     - Hyprland / Sway / Niri: bind your preferred key to \`${BIN_DIR}/aerocast toggle\`
EOF
fi
