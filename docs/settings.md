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

Where available, **Actions → Reset to Inherited Value** removes the
OS-specific override first, or the shared preference if there is no local
override. This restores the shared value or AeroCast's default.

## Shortcuts

Open **Shortcuts → Manage Aliases & Hotkeys**. Search by command or action,
press Return, record a chord, then press Return to save. For a live result,
open Actions, select the operation and press F2. A contextual action uses the
currently selected item. See [shortcut scopes and conflict handling](shortcuts.md).

On macOS, first turn on Clipboard History and enable [Todoist](todoist.md)
in Plugins. The Shortcuts section offers **⌃⌥⌘C** for Clipboard History,
**⌃⌥⌘T** for Quick Add Task and **⌃⌥⌘F** for Search Files. These are optional;
release matching shortcuts in other applications before assigning them.
AeroCast must be running, but its launcher can be hidden.
With Todoist enabled, type `t` and press Return for Search Todoist. This
alias is only added when free and can be changed or removed in Shortcuts.

Under **Commands**, browse individual commands to enable or disable them.
Search `commands disabled` to bring a hidden command back. Disabling a command
removes its catalog entry, including its fallback and direct launch binding,
while retaining its saved alias and shortcut. To disable the entire provider,
use **Plugins**. Press **Actions → Browse Commands** on a provider to
filter the command list to that provider. Enabling an installed extension
doesn't grant it permissions.

## Keyboard

Choose **Keyboard Navigation**. Hold Control while pressing a letter:

| Profile | Back (Escape) | Down | Up | Toggle Actions |
| --- | --- | --- | --- | --- |
| Vim | H | J | K | L |
| Emacs | B | N | P | F |
| Both | H or B | J or N | K or P | L or F |

Default retains Control+N/P. On Windows and Linux, Vim and Both use
Control+Shift+K for Actions because Control+K moves up. Command+K still opens Actions on macOS.

On macOS, **Switch Keyboard Input Source** temporarily switches keyboard layouts
while the launcher is open. **Show Hyper** changes how shortcuts are displayed.

## General and Launcher

- **Launcher Hotkey**: press Return to record a chord, choose a preset from
  Actions, or type `launcher hotkey cmd+opt+space`. Clearing it restores the
  inherited launcher shortcut.
  Restart AeroCast on macOS after changing the launcher toggle.
- **Clear Search After Hiding**: choose how long the root query is remembered
  in seconds. Zero clears it immediately.
- **Root Search Sensitivity**: Low also matches descriptions; Medium uses
  fuzzy matching; High requires literal title or keyword matches. Exact aliases
  and dedicated pickers continue to work.
- **Include Files** and **Include Contacts** control root results independently.
  Contact matches are opt-in and use local vCards. Search Files and Search
  Contacts remain available when their root results are turned off.
- **Search History**: opt in to recall the last eligible app or command prefix
  with ↑ in an empty launcher. Use **Reset Search History** to forget it.
- **Fallback Commands**: type `fallback` and part of the command name to add
  a command. Select an existing fallback to move it up, down or remove it.
  Commands receive the query; how they use it depends on the provider.

## Other preferences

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
