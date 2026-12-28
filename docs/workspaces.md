# Workspaces

Open **Workspaces** (`builtin.workspaces:search`) to filter saved desktops or create one.

- Type a new name such as `Writing` and choose **Capture Current Desktop**. This saves the focused desktop and supported window layouts. It also saves apps that match the installed app catalog.
- Enter `Writing | Firefox | https://example.org/` to save a launch set without desktop access. Use the secondary **Capture Current Desktop** action to include the layout too. Separate any number of app names, installed IDs and web URLs with `|`. Use an ID for ambiguous names.
- Select a snapshot to **Restore Desktop**, or choose **Switch Desktop Only** to skip launches and placement. **Open Apps and URLs Only** works independently of the snapshot's window manager.

Restore switches first, skips apps already recognized on that desktop, opens explicit URLs, then requests layouts for matched windows. It matches surviving IDs **and** app identities first, then replacement windows from the same app on the same desktop. Multiple windows of one app can trade places. It waits briefly for new windows; slow starts, apps that reopen elsewhere and windows on other desktops can remain unmatched. The reported count is layout requests accepted, not verified final positions. Errors or cancellation can leave earlier actions applied.

## Desktop adapters

- **AeroGrid on Unix:** Install the sibling project's `aerospace` CLI on AeroCast's `PATH` and run its daemon. The CLI handles IPC discovery and session tokens. `[aerogrid] socket-path` sets `AEROSPACE_SOCKET` for the client. The plugin uses `list-workspaces` and `list-windows` with explicit JSON fields, `workspace -- NAME` and `layout --window-id ID MODE`. It restores floating, horizontal/vertical tiles and accordion modes. Container changes can affect neighboring windows. This interface does not restore the split tree, weights, floating pixel bounds or native macOS Spaces.
- **Linux X11:** With `[aerogrid] enabled = "auto"` and no responding AeroGrid workspace list, capture falls back to `wmctrl` on an EWMH desktop. `"off"` skips AeroGrid; `"always"` disables fallback. X11 saves the desktop index, window class and pixel rectangles. The desktop must still exist; decoration offsets, maximization and tiling policies can affect placement. Sticky windows are skipped.
- **Other sessions:** Without AeroGrid there is no Wayland or macOS desktop adapter here. Windows has no desktop adapter. Launch sets depend on the active platform backend's app discovery, launch and URL support. Saved layouts always use their original adapter.

## Local files

Each name corresponds to a JSON file under the OS configuration directory's `aerocast/workspaces/` (`$XDG_CONFIG_HOME` or `~/.config` on Linux, `~/Library/Application Support` on macOS). Rename, edit or remove files there, then reopen Workspaces. Saving never overwrites an existing file. For a launch-only file such as `Research.json`:

```json
{
  "apps": ["Firefox"],
  "urls": ["https://example.org/"]
}
```

Names allow letters, digits, spaces, underscores and hyphens up to 80 UTF-8 bytes. Limit each file to 128 KiB, 32 windows and 32 combined app and URL entries. URLs must be HTTP(S), allowed by AeroCast's scheme settings and free of embedded credentials. Files store explicit URLs in plain text. Capture does not save window titles, tab URLs, documents or application state.
