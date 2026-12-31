# AeroCast on Windows

Use the [Windows installer or MSVC build instructions](install.md). Start
**AeroCast** from the Start menu. Launching it again brings up the resident
launcher. You can enable **Open at Login** and the tray icon in Settings.
The configuration file is `$HOME\.aerocast.toml` in PowerShell.

## First run

1. Press **Alt+Space** to show and hide the launcher. If Windows or another
   app has that shortcut, use `aerocast toggle`, open **Settings → General**
   and choose a different launcher hotkey. Run `aerocast doctor` to see the
   active shortcut and any conflicts. [Global shortcuts](shortcuts.md) use
   `mod` for the Windows key; inside the launcher use **Ctrl+K** for actions.
2. Try a Start Menu shortcut and a packaged app such as Calculator.
   **Search Files** accepts `~\Documents\` or `C:\`. The [search index and
   fallback](FILE_SEARCH.md) cover different files; browse directly when
   a folder isn't indexed. **Uninstall Applications** opens Installed Apps.
3. To use [clipboard history](CLIPBOARD.md), opt in under Settings. Copy a
   test phrase in Notepad, open `cb`, and press Enter on the phrase. If the
   previous window cannot be verified, paste manually. Lock the PC and
   unlock it to verify that the private view was dismissed.
4. Open two ordinary windows and save a [workspace](workspaces.md). Move
   them, then restore it. Window matching and placement work on the **current**
   virtual desktop. Use Task View to switch desktops. Elevated windows may
   refuse focus or movement.

## Optional features

- To search browser tabs, bookmarks or history, [connect a browser profile](browser.md).
  The installer includes the host executable. Registration and access to
  each source are opt-in.
- [Capture, OCR and Camera](screenshots.md#windows) depend on locally
  installed tools and applications. Capture targets the primary display.
- [Now Playing](calendar.md) uses the current Windows media session. Enable
  the widget and use a player that publishes track metadata.
- In the [offline Store](store.md#windows-store), review and install a
  Python command, such as **Generate a UUID v4**. Launching
  [Script Commands](SCRIPT_COMMANDS.md#windows-script-commands) requires
  confirmation. [Extension approval](extensions.md#review-approve-and-test-a-package)
  is separate: only approve trusted Node packages for unsandboxed execution.
  A store review alone cannot run code.
- OS-specific services differ: there is no macOS EventKit or menu-bar
  integration on Windows. Use local or subscribed calendars. Windows
  settings shortcuts open the relevant pane for controls such as Bluetooth,
  display and audio devices.

## Troubleshooting

Run `aerocast status --json` and `aerocast doctor` as the same user and in
the same interactive desktop session as the launcher. For a source build
use `.\target\release\aerocast.exe` instead of `aerocast`. If a problem
persists, [report the steps and Windows version](https://github.com/accolver/aerocast/issues/new/choose).
Remove personal information from any diagnostics you share.
