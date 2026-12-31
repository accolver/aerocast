# System Commands (FR-9)

Search the launcher for any `builtin.system` command title. Disabling `builtin.system`
also disables worker dispatch. No system action accepts a shell command, PID, or signal
from the search bar—all native actions are resolved from a closed table in the daemon.

## Available Commands

Use `builtin.system:<id>` for bindings, for example `builtin.system:volume-25`.
Commands stay listed across profiles. An **Unavailable** subtitle flags incompatible
platforms; missing helpers or denied permissions are reported when you run the command.

### Session, Power & Desktop

- **Lock Screen** — locks the current desktop session and triggers lock-epoch state purge.
- **Sleep** *(destructive confirmation)* — suspends the machine.
- **Sleep Display** — turns off / sleeps the display without suspending the machine.
- **Restart Computer** (`restart-computer`), **Shut Down** (`shut-down`) and **Log Out** (`log-out`, macOS) require confirmation. Restart Computer is separate from Restart AeroCast.
- **Show Desktop** (`show-desktop`) — on macOS, sends the default ⌘F11 shortcut; run again to restore. On Linux X11, use **Restore Windows** (`restore-windows`) to exit desktop mode.
- **Hide All Apps** (`hide-all-apps`), **Unhide All Apps** (`unhide-all-apps`) and **Quit All Apps** (`quit-all-apps`) target regular macOS apps except Finder and AeroCast. Quit requires confirmation and asks apps to exit normally; an app may prompt to save or decline.
- **Toggle Dock Auto-Hide** (`toggle-dock`, macOS) and **Toggle Notification Banners** (`toggle-notifications`, GNOME) switch desktop preferences.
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

- **Switch Audio Input** / **Switch Audio Output** — choose a default microphone or speakers/headphones from a searchable list on Linux and macOS. On Windows, these commands open **Sound** settings.
- **Volume Control** — sets default output volume (`0–100%`).
- **Set Volume to N%** (`volume-N`) — direct presets at 0, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90 and 100 percent.
- **Toggle Mute** (`toggle-mute`) switches output mute independently of volume. **Toggle Microphone Mute** (`toggle-microphone`, Linux and Windows) switches the default input.
- **Play Media**, **Pause Media**, **Play/Pause Media**, **Next Track** and **Previous Track** (`media-play`, `media-pause`, `media-play-pause`, `media-next`, `media-previous`) control the current player.
- **Process Killer** (`processes`) — search by name or PID. Choose **Quit** or **Force Quit** on Windows, or `SIGTERM` or `SIGKILL` on Linux and macOS. Each choice requires confirmation. The list refreshes every 2 seconds and closes if the selected process disappears or its PID is reused.

### AeroCast Management & Settings

- **AeroCast Doctor** — displays platform profile, capabilities, and IPC socket diagnostics.
- **Installed Plugins** — inspects loaded Tier 0–3 plugins and capabilities.
- **Reload Config** — validates and applies `~/.aerocast.toml`, including launcher and command shortcuts.
- **Open Config in $EDITOR** — launches `$EDITOR` with the absolute config path as one argument.
- **Restart AeroCast** *(destructive confirmation)* — replaces the daemon. On Windows the replacement waits for the old process to release its session lock.
- **Export Diagnostics** — creates a new `~/aerocast-doctor-<random>.json` (mode `0600` on Unix, inherited profile permissions on Windows).
- **System Settings Panes** — directly open common pages on macOS and Windows.

*(Destructive confirmations open Cancel-first with a 500 ms dwell before **Enter** is accepted; **Esc** cancels.)*

## Native Requirements

### Windows

- **Desktop:** Show Desktop minimizes application windows. Restore Windows
  reverses that operation. Empty Trash asks Windows to empty the Recycle Bin.
- **Power:** Battery Status, Lock Screen, Sleep, Sleep Display, Log Out,
  Restart Computer and Shut Down depend on hardware and local policy.
- **Sound:** Adjust output volume, mute the default output or microphone and
  control media playback. Windows handles default device selection in **Sound** settings.
- **Process Killer:** Only non-elevated apps with visible windows on your current
  desktop are eligible. AeroCast rechecks the user, session, process start time
  and windows after confirmation. **Quit** asks the app to close its windows on
  this desktop. It may prompt to save, decline or keep running in the background.
  **Force Quit** ends the selected process, which can discard unsaved work in
  all its windows. It never runs automatically. Use Task Manager for apps
  AeroCast cannot verify or control.

### Linux

- **Playback, desktop and power**: `playerctl` with an MPRIS player, `wmctrl` with an X11 window manager supporting Show Desktop, GNOME `gsettings` (`org.gnome.desktop.notifications show-banners`), and `systemctl reboot` / `poweroff`.

- **Session & Power**: `loginctl lock-session <watched-session-id>`, `systemctl suspend`, `xset dpms force off` (X11) or `busctl --user` `org.gnome.Mutter.DisplayConfig` `PowerSaveMode` (GNOME Wayland).
- **Desktop & Trash**: `gio trash --empty`; GNOME `gsettings` (`org.gnome.desktop.interface color-scheme`, `org.gtk.Settings.FileChooser show-hidden`, `org.gnome.desktop.background show-desktop-icons`); KDE Plasma 6 `kreadconfig6` + `plasma-apply-colorscheme` (Breeze schemes).
- **Disks & Battery**: `lsblk -rn -o NAME,RM,MOUNTPOINT`, `udisksctl unmount -b <disk>` (fallback `gio mount -e <disk>`), `/sys/class/power_supply`.
- **Connectivity & Audio**: `bluetoothctl`, `nmcli radio wifi`, `pactl` (PulseAudio or PipeWire).
- **Processes**: `/proc` + Linux `pidfd` verification (no numeric-PID fallback).

### macOS

- **Playback and apps**: `nowplaying-cli` on `PATH` for media controls; `osascript` with AppKit for visibility and normal quit requests. Desktop and session shortcuts use System Events.

- **Session, Desktop & Trash**: `/usr/bin/osascript` (Automation / Accessibility permissions may be required), `/usr/bin/pmset` (`sleepnow`, `displaysleepnow`, `-g batt`), `/usr/bin/defaults` (`com.apple.finder` `AppleShowAllFiles` / `CreateDesktop`) + `/usr/bin/killall Finder`.
- **Disks & Connectivity**: `/usr/sbin/diskutil` (`list -plist external physical`, `eject`), `blueutil --power` (Bluetooth), `/usr/sbin/networksetup` (`en0` Wi-Fi).
- **Audio & Processes**: `SwitchAudioSource` on `PATH` for device switching, `osascript` for volume, `ps` + `proc_pidinfo` + `kill(2)` with re-verified PID and microsecond start time.

## Ordering & Cancellation

- Config reloads capture session epoch and catalog revision before staging; lock/unlock cycles or newer reloads invalidate stale snapshots.
- Picker activations carry panel revision and bound target IDs so reordered or replaced lists reject stale **Enter** intents.
- Lock Screen waits up to 3 s for positive session-watcher transition evidence rather than trusting helper exit status alone.
- Native helpers run with cancellation checks, bounded nonblocking stdout (4 MiB), and a 10 s timeout.
