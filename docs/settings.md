# AeroCast Settings

On Linux, set `[general] start-at-login = true` to create a managed XDG
autostart entry for the hidden launcher. This is off by default. Set
`show-tray-icon = false` to hide the tray icon. Run `aerocast doctor` to
check whether the desktop provides a StatusNotifier host.

Search for **AeroCast Settings** in the launcher and press **Enter**. The list
shows current values. Type part of a name or a TOML key to filter it. Each
setting shows what **Enter** will do. Use **Mod+K** to see the other actions.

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
