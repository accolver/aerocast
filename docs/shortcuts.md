# Aliases and command hotkeys

Open **Manage Aliases & Hotkeys** in AeroCast. Type one of these searches, select
the intended command by title or stable key, and press Enter:

- `alias ff files` makes `ff` an exact root-search match for the selected command.
- `hotkey mod-shift-f files` assigns a shortcut to its primary action.
- `unalias files` or `unbind files` removes that alias or hotkey.
- `list` shows existing bindings, including unavailable commands. `list files`
  searches the catalog. Enter copies the stable key.

Edits save and reload the config. Existing overrides for this OS are edited in
place; otherwise the editor updates the shared table. For manual edits, use
`~/.aerocast.toml` (or `AEROCAST_CONFIG`) and run `aerocast reload-config`:

```toml
[aliases]
"builtin.files:search" = "ff"

[hotkeys]
"builtin.files:search" = "mod-shift-f"
"builtin.clipboard:history" = "" # remove the default mod-shift-v

[os.macos.hotkeys]
"builtin.files:search" = "cmd+option+f"
```

Use one or more modifiers (`mod`/`cmd`/`super`, `ctrl`, `alt`/`option`, `shift`)
and one letter A–Z, digit, Space, Return/Enter or Tab. Order, case and `+` vs
`-` do not distinguish chords. Duplicate aliases (ASCII case-insensitive),
duplicate hotkeys and conflicts with the launcher toggle are rejected. Changing
Changing `general.hotkey` requires a restart on macOS. Linux requests the updated binding on reload.

Modifier-only double taps cannot be registered by Carbon, the desktop portal,
or the X11 chord handler. Use a chord with a non-modifier key instead.

**macOS:** Carbon registers shortcuts for active catalog commands at startup and
on reload. `mod` is Command; letter and digit positions use US physical key
codes. If another app owns the combination, check daemon logs or the warning
in the open launcher and choose another chord.

**Linux:** AeroCast requests shortcuts through the desktop portal on Wayland
and registers passive key grabs on X11. Check `aerocast doctor` for registration
status. If your desktop declines registration, bind the desired combination to
`aerocast run hotkey:mod-shift-f` (use an absolute binary path if needed).
The desktop owns the key grab. Reassigning the same chord in AeroCast updates
the command immediately; changing the chord also requires changing the desktop
shortcut. Use `aerocast toggle` for the launcher itself.

`aerocast run builtin.files:search` directly opens Search Files. Both forms
activate the current primary action, retaining confirmations and session-lock
checks. They require an active catalog entry. Transient search results and
`--arg` values are unsupported. `aerocast doctor` reports configured
`command_hotkeys`, not OS registration status.
