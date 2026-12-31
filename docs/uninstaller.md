# Uninstall Applications

Inspect installed applications and safely move an application along with its
user-owned configuration, cache, and support leftovers to the OS Trash using
`builtin.uninstaller`.

## Usage

On Windows, **Uninstall Applications** opens **Settings → Installed apps**.
Choose the app and confirm removal there. Start Menu shortcuts are not
application bundles and are never sent to the Recycle Bin by this command.

On macOS and Linux:

1. Run **Uninstall Applications** (`builtin.uninstaller:search`).
2. Filter installed applications by name, bundle/app ID, path, or keywords.
3. Choose an action:
   - **Inspect Files & Size** (`Enter`) — opens a formatted detail view listing the application path, every discovered user leftover path, per-path sizes, and total size (bounded traversal up to 4,096 filesystem entries). From this screen you can **Move to Trash** (`Enter`), **Move App Only to Trash** (`Mod+Enter` when leftovers are found), or **Copy Details** via the Actions menu (`Mod+K`).
   - **Move App & Leftovers to Trash** (`Mod+Enter`, destructive) — moves the application and discovered leftovers to the OS Trash directly from the list.

## Discovered User Leftover Paths

AeroCast checks explicit per-user locations matching the validated `app_id` (skipping any symlinks):

- **macOS**:
  - `~/Library/Application Support/<app_id>`
  - `~/Library/Caches/<app_id>`
  - `~/Library/Preferences/<app_id>.plist`
  - `~/Library/Saved Application State/<app_id>.savedState`
  - `~/Library/Logs/<app_id>`
  - `~/Library/Containers/<app_id>`
- **Linux**:
  - `~/.config/<app_id>`
  - `~/.cache/<app_id>`
  - `~/.local/share/<app_id>`

## Safety & Platform Behavior

- Files are **moved to Trash**, never permanently deleted (`rm -rf` is never used):
  - **macOS**: Finder Trash via static AppleScript (`osascript`, paths passed via `argv`).
  - **Linux**: `gio trash`, falling back to XDG Trash (`~/.local/share/Trash`).
- Before acting, AeroCast re-verifies the target against the live discovered applications list.
- Refuses symlinks, malformed app IDs, `$HOME`, `/`, and protected system directories (`/Applications`, `/System`, `/Library`, `/Users`, `/home`, `/usr`, `/bin`, `/sbin`, `/etc`, `/var`, `/lib`, `/opt`).
- Fails closed whenever the desktop session is locked. Disable with `[plugins."builtin.uninstaller"] enabled = false`.
