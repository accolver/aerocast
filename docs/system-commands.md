# System commands (FR-9)

Search the launcher for a command title. These commands belong to `builtin.system`;
disabling that plugin also disables worker dispatch. No system action accepts a
shell command, PID, or signal from the search field. Native actions are resolved
by the daemon, not by the CLI `run` placeholder or external plugin protocol.

* **Lock Screen**, **Sleep**, **Empty Trash**, **Toggle Dark Mode** use the
  current desktop. Sleep, Empty Trash and Restart AeroCast always open the
  destructive dialog. Tab or arrow to Confirm and wait at least 500 ms before
  Enter. Escape cancels. Trash deletion is permanent.
* **Switch Audio Input**, **Switch Audio Output**, **Volume Control** open
  searchable choices. Type a device name or a percentage, use arrows, then
  Enter. Volume sets the default output (0–100%). Switching changes the default;
  applications with pinned routing may keep using the old device.
* **Process Killer** lists SIGTERM and SIGKILL separately per process. Filter
  by name, PID or signal. The list refreshes every two seconds and keeps the
  selected identity and signal as CPU order changes. If the selected process
  disappears the panel closes. Both signals require confirmation. PID 0, PID 1
  and AeroCast itself are excluded. No privilege escalation.
* **Reload Config** uses the same validation and staged replacement as IPC;
  hotkey changes require **Restart AeroCast** (Unix exec with original arguments).
  **Open Config in $EDITOR** reads the daemon's environment, uses shell-style
  quoting without expansion, and appends the absolute `AEROCAST_CONFIG` or
  `~/.aerocast.toml` path as one argument. Use a GUI editor or terminal wrapper
  when the daemon has no controlling terminal.
* **Export Diagnostics** writes the actual doctor JSON to a new owner-only
  `~/aerocast-doctor-<random>.json`. Review local identifiers such as socket
  path, display, desktop and hotkey before sharing.

## Native requirements

Linux: `loginctl lock-session`, `systemctl suspend`, `gio trash --empty`,
`pactl` (PulseAudio or PipeWire's PulseAudio compatibility server).
GNOME uses `gsettings`; KDE Plasma 6 uses `kreadconfig6` and
`plasma-apply-colorscheme` for Breeze schemes only. Other desktops report
unsupported dark mode. `/proc` supplies process start ticks, lifetime-average
CPU and resident memory. Signalling requires Linux pidfd support: open a pidfd,
verify start ticks, signal the descriptor. No numeric-PID fallback.

macOS: `osascript` (Automation and Accessibility permissions may be required),
`pmset`, and `SwitchAudioSource` on the daemon's PATH for device switching.
`ps` supplies CPU and RSS without command arguments. `proc_pidinfo` supplies
the displayed name and microsecond start time. The worker re-reads PID and
start time immediately before `kill(2)`. These are separate system calls, so
there is a residual race between them. Helpers are time-limited and errors are
reported in the launcher. Windows has no native backend in this workspace.

## Verification

All tests use recorded helper arguments, fixture process data, a mock backend
or temporary files. No test locks, suspends, empties trash, changes audio or
appearance, signals a real process, starts an editor or restarts the daemon.

Initial red runs (`cargo test --offline -j 3 -p <package> --test system`):
`cast-plugins-builtin` failed `missing lock`; `cast-platform` failed E0432
(`cast_platform::system` absent); `cast-core` failed E0432/E0599 (missing
`system_choices` and `CoreEffect::System`).
The subsequent high-resolution signal test failed E0046/E0425 before
introducing `verified_signal` and moving PID checks out of the command runner.

Green (Linux worktree, heavy queue `wait` then `claim`, local target):

```sh
export CARGO_TARGET_DIR="$PWD/target" CARGO_PROFILE_DEV_DEBUG=0 RUST_FONTCONFIG_DLOPEN=1
export LIBRARY_PATH=/tmp/opencode/cast-libs/usr/lib/x86_64-linux-gnu
export LD_LIBRARY_PATH="$LIBRARY_PATH"
cargo test --offline -j 3 -p cast-platform -p cast-core -p cast-plugins-builtin -p cast-backend-linux -p cast-backend-macos -p cast-daemon -p cast-ui --no-fail-fast --message-format=short
cargo check --offline -j 3 -p cast-backend-macos --target aarch64-apple-darwin --message-format=short
```

39 passed, 0 failed, 1 ignored (pre-existing manual latency benchmark).
The Apple backend cross-check passed. Native desktop helpers, permissions,
hardware, and the graphical overlay were not exercised interactively.
