# AeroCast Settings

On Linux, set `[general] start-at-login = true` to create a managed XDG
autostart entry for the hidden launcher. This is off by default. Set
`show-tray-icon = false` to hide the tray icon. Run `aerocast doctor` to
check whether the desktop provides a StatusNotifier host.

With the launcher open, press **⌘,** on macOS or **Ctrl+,** on Linux and
Windows. You can also run **AeroCast Settings** from the launcher.
Click a category or use **Tab** and **Shift+Tab** to switch groups. Use
**↑/↓** to select a setting and **Enter** to toggle it or choose a value.
Type a name or TOML key to search across groups. **Esc** clears the search,
then returns to the launcher.

- **Appearance**: choose a [theme](themes.md), turn on Glass, adjust opacity, or select a color to enter a six-digit hex code.

- **Dismiss on Blur**, **Show Calculator**, **Clipboard History**: press
  **Enter** to switch the selected preference on or off.
- **Default Currency**: type `currency EUR` and press **Enter** to use euros.
  The action panel on the unfiltered setting lists other supported codes.
- **Max Results**: type `max results 37` and press **Enter**. The range is
  5–200. The action panel also offers common sizes.
- **Clipboard Default Action**: switch between **Copy** and **Paste**.
- **Exchange Rate Refresh**: switch between off, manual, and daily checks.
- **Plugins**: type `plugin` and part of a name to enable or disable a provider.
  Integrations such as Quick AI still require their own connection settings.

Typing only filters the list. Choosing a setting action validates the updated
TOML, saves it atomically, then requests a config reload. If the active OS
already overrides that key (for example, `[os.linux.search]`), AeroCast edits
the override. Otherwise it edits the shared setting. Comments and unrelated
settings are preserved.

For other options, choose **Open Config File** to open `~/.aerocast.toml`
(or the path in `AEROCAST_CONFIG`) with the system file handler. After editing
the file manually, run **Reload Config** from the launcher.
