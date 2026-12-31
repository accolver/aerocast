# Installed-app commands

`AppsPlugin` asks the platform which operations each discovered app supports.
One supported operation produces an action on the app's ⌘K panel and a searchable
command with the same ID. Open Application remains the app's default.

On supported apps, ⌘↵ (Ctrl+Enter outside macOS) invokes the command marked
`alternate`, and adding Shift copies the app path. Choose at most one alternate
per app. Other commands remain available via the panel and Home. After changing
installed apps, reload the catalog or restart AeroCast.

The initial adapters target Obsidian, Apple Mail (macOS), Thunderbird (Linux
and Windows), Finder, Explorer and supported Linux file managers. The blank
note request leaves vault selection to Obsidian. No file contents or names
are supplied. Windows requires a recognized Start Menu shortcut pointing to
a standard installation; Linux recognizes native desktop entries and selected
Flatpak exports. Unsupported installations retain normal application actions.

| Action ID | Platform operation | Example |
| --- | --- | --- |
| `create_note` | `NewNote` | Start a blank note in Obsidian |
| `compose_email` | `ComposeEmail` | Open a draft in Mail |
| `open_downloads` | `OpenDownloads` | Show Downloads in Finder |
| `open_home` | `OpenHome` | Show the home folder in Finder |

## Adding a connector

1. Reuse an existing `cast_platform::AppCommand` if possible. Implement
   `supports_app_command` and `run_app_command` on the relevant backend.
   Discovery should be cheap and side-effect free. Verify the installed app
   identity and target at dispatch, bind the operation to that app, and return
   an error if unavailable. Never use a display-name match or a default handler.
   For `NewNote`, request a blank draft without a filename, content or overwrite flag.
2. For a new operation, add one descriptor to `COMMANDS` in `src/app_commands.rs`.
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
