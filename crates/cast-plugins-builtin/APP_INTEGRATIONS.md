# Installed-app commands

`AppsPlugin` asks the platform which operations each discovered app supports.
One supported operation produces an action on the app's ⌘K panel and a searchable
command with the same ID. Open Application remains the app's default.

On supported apps, ⌘↵ (Ctrl+Enter outside macOS) invokes the command marked
`alternate`, and adding Shift copies the app path. Choose at most one alternate
per app. Other commands remain available via the panel and Home. AeroCast
checks installed apps about once a minute, confirms changes with a second
scan, and updates the catalog while the launcher is hidden.

## Connectors

| Applications | Action IDs | Target |
| --- | --- | --- |
| Obsidian | `create_note`, `create_named_note`, `search_vault`, `daily_note` | Blank note, named note form, Search and today's daily note |
| VS Code, Insiders, Cursor, VSCodium, Zed | `editor_settings`, `editor_keybindings` | Existing default user `settings.json` and `keybindings.json` (`keymap.json` for Zed) |
| Chrome, Brave, Firefox, Edge and selected derivatives | `browse_extensions` | Browser's extension marketplace, explicitly opened in the selected browser |
| Spotify | `liked_songs` | `spotify:collection:tracks` |
| Discord | `open_friends`, `account_settings` | `discord://-/channels/@me/` and `discord://-/settings/account` |
| Thunderbird; Mail, Outlook and Spark on macOS; Evolution and Geary on Linux | `compose_email` | Empty draft via `mailto:` or Thunderbird `-compose` |
| Finder, Explorer, Nautilus, Dolphin, Thunar, Nemo, PCManFM, PCManFM-Qt, Caja | `open_home`, `open_downloads`, `open_desktop`, `open_documents`, `open_pictures`, `open_music`, `open_videos` | User folders (Movies for videos on macOS) |
| Finder | `open_applications`, `open_library`, `open_utilities` | Applications, user Library, system Utilities |

[Obsidian URI](https://help.obsidian.md/uri) handles vault selection for
blank notes, search and daily notes. Daily notes requires the core plugin and
can create today's note. **Create Named Note** requires both Vault and Title.
The form is bound to the `create_named_note` mirror and initiating action.
Submission rechecks the installation and accepts only two leaf names (up to
240 UTF-8 bytes each). `NamedNote` builds `obsidian://new?vault=…&name=…`
with independently percent-encoded values. No file path, content, overwrite,
append or prepend option is supplied. Obsidian chooses the destination folder.

macOS rechecks the bundle ID and uses `/usr/bin/open -a` with the bundle path.
Windows requires a recognized Start Menu shortcut with the exact standard
executable target, including the per-user Spotify and Discord installations.
Linux checks native desktop entries and selected Flatpak exports; custom
wrappers, Snap and sandbox-specific editor configurations are not inferred.
Editors use the [VS Code user settings](https://code.visualstudio.com/docs/configure/settings#_settings-file-locations)
or [Zed configuration](https://zed.dev/docs/configuring-zed) layout. Missing
files suppress their actions. Browser stores use HTTPS because browsers can
reject internal URLs on the command line. Spotify and Discord use desktop
client deep links; navigation depends on client version and sign-in.
Unsupported installations retain normal application actions.

## Adding a connector

1. Reuse an existing `cast_platform::AppCommand` if possible. Implement
   `supports_app_command` and `run_app_command` on the relevant backend.
   Discovery should be cheap and side-effect free. Verify the installed app
   identity and target at dispatch, bind the operation to that app, and return
   an error if unavailable. Never use a display-name match or a default handler.
   For `NewNote`, request a blank draft without a filename, content or overwrite flag.
2. For a new operation, add one descriptor to `COMMANDS` in `src/app_commands/catalog.rs`.
   Use a permanent, unique snake_case ID distinct from `open`, `copy_path`,
   `copy_name` and `reveal`. Choose a short verb phrase and useful search aliases.
   The platform decides which apps support it; no app-specific branch is needed
   in the plugin.
3. Cover both entry points in `src/app_commands/tests.rs` and test the platform's
   target selection, including rejected identities and unavailable targets.

The mirror key is `builtin.apps:<app_id>#<action_id>`. It backs shortcuts and
favorites. Real application keys take precedence: a collision suppresses both
command surfaces. Mirror payloads carry `app_id` for app exclusions,
`app_command` for the action ID and `app_name` for search. Both execution paths
resolve the current installation by ID and recheck support before dispatch.
