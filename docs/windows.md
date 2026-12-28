# Search Windows

Run **Search Windows** (`builtin.windows:search`) to list open windows. Type
words from the window title or application name in any order. Press **Enter**
to focus the selected window, even when another window belongs to the same app.
The list refreshes when you change the query. If a window closes or moves,
change the query or reopen the command to refresh.

The command lists up to 50 matches per query. It reads windows on demand;
titles are not indexed in root search. Filtering happens locally.

## Desktop support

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
