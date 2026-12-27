# Testing AeroCast on Linux (Bazzite)

This guide covers building, running, and smoke-testing the **AeroCast Linux prototype** on **Bazzite** (Fedora Atomic — KDE Plasma 6 Wayland or GNOME Wayland) and other Wayland/X11 Linux desktops.

## How It Works on Immutable Bazzite

Bazzite uses an immutable Fedora Atomic root filesystem (`ostree`/`bootc`):

- **Building:** `./scripts/run-linux-prototype.sh` automatically detects an immutable host without `-devel` headers and compiles the release binaries inside a Fedora Distrobox container (`aerocast-build`), leaving your host OS completely untouched.
- **Running:** The compiled binaries run **directly on the Bazzite host** (connecting straight to your host Wayland compositor, Vulkan GPU, Flatpak apps, Distrobox exports, and system `.desktop` entries).
- **Overlay Windowing:**
  - **Bazzite KDE Plasma 6 (and wlroots/Hyprland/Sway/Niri/COSMIC):** Uses native Wayland `zwlr_layer_shell_v1` (`Layer::Overlay`, `KeyboardInteractivity::Exclusive`) for a true centered floating overlay with no titlebar or taskbar entry.
  - **Bazzite GNOME (Mutter) & X11:** Automatically detects the absence of `zwlr_layer_shell_v1` and falls back to a clean borderless `xdg_toplevel` / X11 overlay (`app_id = io.aerocast.AeroCast`).

---

## Quick Start (One Command)

From the repository root on your Bazzite host terminal:

```bash
./scripts/run-linux-prototype.sh
```

What this does:
1. Builds `aerocast-daemon` and `aerocast` with `linux-wayland` + `linux-x11` GPUI backends (automatically using a Fedora Distrobox container if host build headers aren't installed).
2. Launches `aerocast-daemon` on your desktop session with the overlay visible immediately so you can start typing.

In a second terminal, test the `< 5 ms` CLI:

```bash
./target/release/aerocast doctor
./target/release/aerocast status
./target/release/aerocast plugin list
./target/release/aerocast toggle
```

---

## Install for Daily Testing (`~/.local/bin` + `systemd --user`)

Once you've tried the prototype, install it into user-writable paths (no `rpm-ostree` layering needed):

```bash
./scripts/install-bazzite-prototype.sh
systemctl --user enable --now aerocast.service
```

Then bind a global shortcut to toggle AeroCast (`< 5 ms` IPC round-trip):

- **Bazzite KDE Plasma 6:**
  1. Open **System Settings → Keyboard → Shortcuts → Add New → Command**.
  2. Set Command to `~/.local/bin/aerocast toggle`.
  3. Bind `Meta+Space` (or unbind KRunner's `Alt+Space` first, then bind `Alt+Space`).
- **Bazzite GNOME:**
  1. Open **Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts → +**.
  2. Set Command to `~/.local/bin/aerocast toggle`.
  3. Bind `Alt+Space` or `Super+Space`.

---

## Smoke-Test Checklist

- [ ] **Overlay & Focus:** Launches centered with immediate keyboard focus; `Esc` hides the overlay and returns focus to the previous window; `aerocast toggle` re-opens it cleanly.
- [ ] **Bazzite App Discovery (`builtin.apps`):** Finds system RPM apps (Konsole / Ptyxis / Dolphin / Files), system & user **Flatpaks** (`/var/lib/flatpak/exports/share/applications`, `~/.local/share/flatpak/exports/share/applications`), and **Distrobox** / Steam `.desktop` entries in `~/.local/share/applications`. Launching a Flatpak app (e.g. Firefox, Discover) opens it cleanly without blocking the daemon.
- [ ] **Inline Calculator (`builtin.calc`):** Typing `120 lb to kg` or `(42 * 18) + 7` shows the live `= ...` row; pressing `Enter` copies the result (via `wl-copy` if installed, or GPUI's native Wayland clipboard fallback).
- [ ] **Quicklinks (`builtin.quicklinks`):** Searching `ddg` or `gh` and pressing `Enter` opens the URL via `xdg-open`.
- [ ] **Action Panel & Navigation:** `Up`/`Down` or `Ctrl+N`/`Ctrl+P` moves selection; `Ctrl+K` opens the Action Panel; `Enter` executes; `Esc` closes Action Panel first, then clears query, then hides overlay.
- [ ] **Diagnostics (`aerocast doctor`):** Reports `is_bazzite: true`, `is_ostree: true`, detected profile (`LinuxWaylandLayerShell` on KDE or `LinuxWaylandGnome` on GNOME), discovered app count, and shortcut hint.

---

## Prototype Scope Notes (vs Full `v0.3.0`)

Included in this prototype:
- Native GPUI Vulkan + Wayland (`layer-shell` + GNOME `xdg_toplevel` fallback) & X11 overlay
- XDG + Flatpak + Distrobox `.desktop` discovery, zero-shell `Exec=` launcher, `Terminal=true` wrapping (`ptyxis`/`konsole`/`$TERMINAL`), `xdg-open`, and clipboard copy (`wl-copy` + GPUI fallback)
- All Tier-0 built-in plugins (`builtin.apps`, `builtin.calc`, `builtin.quicklinks`, `builtin.scripts`, `builtin.snippets`, `builtin.emoji`, `builtin.aerogrid`, `builtin.system`) and persisted SQLite frecency

Coming next in full `v0.3.0`:
- Supervised split `aerocast-daemon` + `aerocast-ui` process separation over private `socketpair`
- `org.freedesktop.portal.GlobalShortcuts` native Wayland hotkey registration
- Active-window attribution (`org_kde_plasma_window_management` / `zwlr_foreign_toplevel_management_v1` / optional GNOME Shell bridge) and background Wayland clipboard watcher (`ext-data-control-v1`)
