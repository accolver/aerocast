# System Commands (FR-9)

Search the launcher for any `builtin.system` command title. Disabling `builtin.system`
also disables worker dispatch. No system action accepts a shell command, PID, or signal
from the search bar—all native actions are resolved from a closed table in the daemon.

## Available Commands

### Session, Power & Desktop

- **Lock Screen** — locks the current desktop session and triggers lock-epoch state purge.
- **Sleep** *(destructive confirmation)* — suspends the machine.
- **Sleep Display** — turns off / sleeps the display without suspending the machine.
- **Empty Trash** *(destructive confirmation)* — permanently empties the OS Trash.
- **Toggle Dark Mode** — switches between light and dark system appearance.
- **Toggle Hidden Files** — toggles visibility of hidden dotfiles in Finder (macOS) or GTK file chooser (GNOME).
- **Toggle Desktop Icons** — toggles desktop icons in Finder (macOS) or GNOME desktop background settings.
- **Confetti** — celebrates with an overlay confetti burst and HUD.

### Hardware, Disks & Connectivity

- **Battery Status** — displays current battery charge percentage and power state in the HUD.
- **Eject Disks** (`builtin.system:eject-disks`) — opens a searchable list of removable volumes; press **Enter** to unmount and eject the selected disk.
- **Eject All Disks** *(destructive confirmation)* — ejects all ejectable disks on macOS via Finder (on Linux, use **Eject Disks** to select a volume).
- **Toggle Bluetooth** — toggles Bluetooth power on or off.
- **Toggle Wi-Fi** — toggles the Wi-Fi radio on or off.

### Audio & Processes

- **Switch Audio Input** / **Switch Audio Output** — opens searchable device lists to set the default microphone or speakers/headphones.
- **Volume Control** — sets default output volume (`0–100%`).
- **Process Killer** — lists `SIGTERM` and `SIGKILL` separately per process, refreshed every 2 s while preserving selected process identity across CPU reordering. Both signals require confirmation. PID 0, PID 1, and AeroCast itself are excluded.

### AeroCast Management & Settings

- **AeroCast Doctor** — displays platform profile, capabilities, and IPC socket diagnostics.
- **Installed Plugins** — inspects loaded Tier 0–3 plugins and capabilities.
- **Reload Config** — validates and atomically swaps `~/.aerocast.toml` (hotkey changes require **Restart AeroCast**).
- **Open Config in $EDITOR** — launches `$EDITOR` with the absolute config path as one argument.
- **Restart AeroCast** *(destructive confirmation)* — Unix `exec` restart with original arguments.
- **Export Diagnostics** — writes doctor JSON to an owner-only `~/aerocast-doctor-<random>.json`.
- **macOS System Settings Panes** — on macOS, `builtin.system` also indexes direct System Settings panes.

*(Destructive confirmations open Cancel-first with a 500 ms dwell before **Enter** is accepted; **Esc** cancels.)*

## Native Requirements

### Linux

- **Session & Power**: `loginctl lock-session <watched-session-id>`, `systemctl suspend`, `xset dpms force off` (X11) or `busctl --user` `org.gnome.Mutter.DisplayConfig` `PowerSaveMode` (GNOME Wayland).
- **Desktop & Trash**: `gio trash --empty`; GNOME `gsettings` (`org.gnome.desktop.interface color-scheme`, `org.gtk.Settings.FileChooser show-hidden`, `org.gnome.desktop.background show-desktop-icons`); KDE Plasma 6 `kreadconfig6` + `plasma-apply-colorscheme` (Breeze schemes).
- **Disks & Battery**: `lsblk -rn -o NAME,RM,MOUNTPOINT`, `udisksctl unmount -b <disk>` (fallback `gio mount -e <disk>`), `/sys/class/power_supply`.
- **Connectivity & Audio**: `bluetoothctl`, `nmcli radio wifi`, `pactl` (PulseAudio or PipeWire).
- **Processes**: `/proc` + Linux `pidfd` verification (no numeric-PID fallback).

### macOS

- **Session, Desktop & Trash**: `/usr/bin/osascript` (Automation / Accessibility permissions may be required), `/usr/bin/pmset` (`sleepnow`, `displaysleepnow`, `-g batt`), `/usr/bin/defaults` (`com.apple.finder` `AppleShowAllFiles` / `CreateDesktop`) + `/usr/bin/killall Finder`.
- **Disks & Connectivity**: `/usr/sbin/diskutil` (`list -plist external physical`, `eject`), `blueutil --power` (Bluetooth), `/usr/sbin/networksetup` (`en0` Wi-Fi).
- **Audio & Processes**: `SwitchAudioSource` on `PATH` for device switching, `osascript` for volume, `ps` + `proc_pidinfo` + `kill(2)` with re-verified PID and microsecond start time.

## Ordering & Cancellation

- Config reloads capture session epoch and catalog revision before staging; lock/unlock cycles or newer reloads invalidate stale snapshots.
- Picker activations carry panel revision and bound target IDs so reordered or replaced lists reject stale **Enter** intents.
- Lock Screen waits up to 3 s for positive session-watcher transition evidence rather than trusting helper exit status alone.
- Native helpers run with cancellation checks, bounded nonblocking stdout (4 MiB), and a 10 s timeout.
