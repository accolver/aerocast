#!/usr/bin/env bash
set -euo pipefail

echo "Building AeroCast macOS prototype (aerocast-daemon + aerocast CLI)..."
cargo build --release -p cast-daemon -p cast-cli

echo ""
echo "Launching aerocast-daemon..."
echo "  - Hotkey: Alt+Space (customizable in ~/.aerocast.toml)"
echo "  - CLI:    ./target/release/aerocast toggle | status | doctor | plugin list"
echo "  - Keys:   Type to search, Up/Down or Ctrl+N/P, Enter Run, Cmd+K Actions, Esc Back/Hide"
echo ""
exec ./target/release/aerocast-daemon
