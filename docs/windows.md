# Search Windows

Run **Search Windows** (`builtin.windows:search`) to list open windows. Type
words from the window title or application name in any order. Press **Enter**
to focus the selected window, even when another window belongs to the same app.
The list refreshes when you change the query. If a window closes or moves,
change the query or reopen the command to refresh.

The command lists up to 50 matches per query. It reads windows on demand;
titles are not indexed in root search. Filtering happens locally.

## Desktop support

- **Windows 10 and 11:** Lists visible, titled application windows on the
  current virtual desktop, including minimized windows. Search by title or
  executable name (for example, `Code`). AeroCast skips its own windows,
  tools, owned pop-ups, cloaked windows and processes it cannot inspect.
  It checks the window handle, process and current desktop again before
  requesting focus, restoring a minimized window if necessary. Windows may
  deny activation, especially across privilege levels. Switch virtual
  desktops in Task View and reopen the command to search another desktop.
- **macOS:** Uses `/usr/bin/osascript` and System Events. Allow Accessibility
  and Automation control of System Events for the requesting app in System
  Settings → Privacy & Security. Only windows exposed by System Events are
  available. The command checks the process, window position in the list and
  a title fingerprint before raising the window. Identically titled windows
  in the same app can be indistinguishable if the app reorders them.
- **Linux X11:** Install `wmctrl` and use an EWMH-compatible window manager.
  The app name comes from the X11 window class.
- **Sway:** Requires `swaymsg` and `SWAYSOCK`. Includes floating windows.
- **Hyprland:** Requires `hyprctl` and `HYPRLAND_INSTANCE_SIGNATURE`.

Linux tools must be on the AeroCast daemon's `PATH`, and the daemon must
run in the desktop session. Other Wayland compositors, including GNOME
Wayland, and other platforms report window search as unsupported.

## Windows desktop settings

Under `[general]`, `show-tray-icon` controls the notification-area icon.
Click it to toggle the launcher. `start-at-login` registers the current
daemon executable under the current user's `Software\Microsoft\Windows\CurrentVersion\Run`
key as `AeroCast`. Turning it off removes that installation's entry. Check
the desktop section of diagnostics for registration errors. Windows Startup
Apps settings and organization policies can also prevent automatic startup.

The system commands support lock, sleep, display sleep, restart, shutdown,
log out, Show Desktop and Restore Windows, Empty Trash (Recycle Bin), battery
status, volume, speaker and microphone mute, and media controls. Power
requests depend on account permissions and hardware. Media controls depend
on the active app and Windows media handling. [Process Killer](system-commands.md#windows)
offers Quit and Force Quit for eligible apps on this desktop. The audio device
commands open Windows Sound settings.
