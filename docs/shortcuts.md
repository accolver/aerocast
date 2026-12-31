# Shortcuts and aliases

Open **Settings → Shortcuts** or search for **Manage Aliases & Hotkeys**.
Browse or type a command, action, alias, chord or stable key. A command key
also finds its secondary actions. Press **Enter** on a row, press the new
shortcut, then press **Enter** again to save. **Esc** cancels. **Backspace**
or **Clear** stages removal. Conflicts identify the existing binding; remove
that binding or record a different chord.

**Actions → Reset Shortcut to Inherited Value** removes the active override.
An OS-specific shortcut falls back to the shared one; a shared shortcut falls
back to the built-in default. **Remove Shortcut** instead leaves it unbound.

**Assigned** means configured, not necessarily registered with your desktop.
**Unavailable** entries belong to missing or disabled commands. You can
still remove their shortcuts and aliases from the Actions panel. To edit an
alias, choose the command's primary action and open **Actions → Edit Alias**.
Aliases are one-word names for commands in root search.

## Assign from the current selection

Open **Actions** with **⌘K** on macOS or **Ctrl+K** on Linux
(**Ctrl+Shift+K** in Vim or Both). Highlight any
action, then click **Assign Shortcut** or press **F2**. Catalog actions can
launch from anywhere. For actions on live results, such as copying a file
path, AeroCast records a **Contextual** shortcut. It runs on the current
selection when that action is available in the same provider. Settings
actions also remember the specific setting. They do not hold on to the
original search result. Search `context:` in the editor to revisit these
bindings.

For the launcher menu's Manual, Changelog, About or Send Feedback actions,
search for the action name in **Manage Aliases & Hotkeys**. They are also
available in the Actions panel for **AeroCast Settings**.

## Typed edits

These searches still work. Select a matching row and press **Enter**:

- `alias ff files` makes `ff` an exact root-search match for the selected command.
- `hotkey mod-shift-f files` assigns the shortcut to the chosen action.
- `unalias files` or `unbind files` removes that alias or hotkey.
- `list` shows existing bindings, including unavailable commands. `list files`
  searches the catalog. Enter copies the stable key.

## Configuration

Edits save and reload the config. Existing overrides for this OS are edited in
place; otherwise the editor updates the shared table. For manual edits, use
`~/.aerocast.toml` (or `AEROCAST_CONFIG`) and run `aerocast reload-config`:

```toml
[aliases]
"builtin.files:search" = "ff"

[hotkeys]
"builtin.files:search" = "mod-shift-f"
"builtin.clipboard:history" = "" # remove the default mod-shift-v
"context:copy" = "ctrl-shift-c" # any provider offering the copy action

[os.macos.hotkeys]
"builtin.files:search" = "cmd+option+f"
```

The primary action uses the command key unchanged. A secondary action uses
`<stable_command_key>#<action_id>`. Use **Copy Command Key** on its editor
row to get the full key. Scoped contextual keys use
`context:[provider]action_id` or `context:[provider:setting]action_id`.
When a secondary action key is also an exact command key, the command
keeps that key. The editor marks the action **Key collision · Context only**
and scopes it to the selected command (`context:[command_key]action_id`).
If the scope contains `]`, the editor writes `context:[]N:scopeaction_id`,
where `N` counts the UTF-8 bytes of the scope. For example,
`context:[]6:demo:]copy` scopes `copy` to `demo:]`. Existing keys still work.

Use one or more modifiers (`mod`/`cmd`/`super`, `ctrl`, `alt`/`option`, `shift`)
and one letter A–Z, digit, Space, Return/Enter or Tab. Order, case and `+` vs
`-` do not distinguish chords. Duplicate aliases (ASCII case-insensitive),
duplicate hotkeys and conflicts with the launcher toggle are rejected.
Changes to `general.hotkey` and command shortcuts take effect on reload.

All platforms reject modifier-only double taps such as `double-shift` or
`Double+Command` for both the launcher and commands. Use a chord with a
non-modifier key instead, such as `ctrl-space`.

**macOS:** Carbon registers the launcher and active command shortcuts together.
You can swap their chords in one reload. `mod` is Command; letter and digit
positions use US physical key codes. If another app owns a replacement shortcut,
AeroCast keeps the previous one unless you assigned it to another action.

**Windows:** `mod` is the Windows key. AeroCast uses `RegisterHotKey` for the
launcher and available commands. If Windows or another app reserves a new
launcher shortcut, AeroCast keeps the previous one unless you assigned it to
a command.

**On macOS and Windows**, check registration warnings in AeroCast or run
`aerocast status --json` or `aerocast doctor`.
`desktop.launcher_hotkey` shows the active launcher shortcut and
`desktop.hotkey_errors` lists registration failures. Choose a different
chord or free the shortcut, then run
`aerocast reload-config` to retry.

**Linux:** AeroCast requests shortcuts through the desktop portal on Wayland
and registers passive key grabs on X11. Check `aerocast doctor` for registration
status. If your desktop declines registration, bind the desired combination to
`aerocast run hotkey:mod-shift-f` (use an absolute binary path if needed).
The desktop owns the key grab. Reassigning the same chord in AeroCast updates
the command immediately; changing the chord also requires changing the desktop
shortcut. Use `aerocast toggle` for the launcher itself.

`aerocast run builtin.files:search` directly opens Search Files. Use the full
quoted action key for a secondary action. `aerocast run hotkey:mod-shift-f`
runs the binding currently assigned to that chord. Both paths retain
confirmations and session-lock checks. A contextual action needs an open
launcher and a matching selection. `--arg` values are unsupported.
