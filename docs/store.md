# Extension Store

Search for **Extension Store** (`builtin.store:browse`) to browse the
[offline catalog](../examples/store/README.md): seven Script Commands and
one extension with two views. macOS and Linux can manage Script Commands
and Extension Packages (`cast-ext-host`). Windows can manage the five
Python Script Commands and review other packages.

## Review & Install Workflow

1. Open **Extension Store** and select a Script Command or Extension Package, then press **Enter**.
   - **Script Commands**: displays full source code, interpreter, ID, version, and BLAKE3 digest.
   - **Extension Packages**: displays the manifest (`Plugin ID`, `Name`, `Version`, `Runtime`, `Description`), declared commands, **Requested Capabilities** (default-deny summary), file list, and the full source of every file.
2. Press **Esc** to return to the store, type `install <id>`, and press **Enter** on **Confirm install `<id>`**. Reviews expire after 5 minutes (300 s) or when you review another package.
3. Installation atomically stages files, writes an integrity stamp, and reloads AeroCast automatically. It **never** executes code during install or auto-grants capabilities (external extensions requesting capabilities still require `aerocast plugin grant <id>`).
4. For an **Extension Package**, review the installed files and approve execution
   separately using the manifest plugin ID. For example:

   ```sh
   aerocast plugin review ext.time-tools
   aerocast plugin approve ext.time-tools DIGEST
   ```

   Replace `DIGEST` with the full execution digest from the CLI after inspecting
   the installation. This pin includes the installation path and integrity
   stamp; neither the catalog digest nor a store review grants permission to run.
   For custom installations pass `--path /absolute/path/to/package` to both
   commands. The default execution policy requires Linux, Bubblewrap and Node.
   Unsupported policies fail closed. See [execution modes and testing](extensions.md#execution-modes)
   for prerequisites and limitations. **Script Commands are separate**: they
   run through their interpreters with user privileges, outside this profile.

For updates, review the newer version and enter `update <id>`. To manage or remove
installed packages offline, type `installed` (or `installed <filter>`), review the
package, and enter `remove <id>`. Modified or unmanaged files/directories are left
untouched so you can inspect them manually.
Re-review and approve each changed extension after an update. Before store
removal, run `aerocast plugin unapprove <plugin-id>` to remove its execution pin
even if identical contents are installed later. Use `aerocast plugin revoke <plugin-id>`
with a running daemon to withdraw broker grants as well.

## Windows Store

Review **Base64 Encode Text**, **Inspect IP Subnet (CIDR)**, **Convert Unix
Time to ISO 8601**, **URL Encode a Component** or **Generate a UUID v4**.
For example, review `cidr`, return to search, type `install cidr` and confirm.
Use the same review flow for `update cidr` or `remove cidr`. `installed`
works offline even if the local catalog is missing. The Store does not install
interpreters or run scripts. Launching a command requires confirmation and
a trusted `python.exe` on `PATH` (Python 3.7+).

- Bundled and local catalogs are supported. Local Script Commands must use
  the exact first line `#!/usr/bin/env -S python3 -I -B -X utf8`, plus the
  Script Command requirements below. Windows runs `python.exe -I -B -X utf8`
  directly. Other interpreters and extension packages are **review only**.
- Use the first `[scripts].directories` path, by default
  `%USERPROFILE%\.config\aerocast\scripts`. It must be below the current
  user profile on a fixed NTFS drive. AeroCast checks ownership and access
  rules from the profile down and refuses reparse points, including junctions.
  The scripts directory and files must be user-owned. Write grants to
  other users besides SYSTEM and Administrators, unknown ACL forms, alternate
  data streams and hard-linked files block changes. AeroCast never relaxes ACLs.
  For a new scripts directory and staged scripts it explicitly sets the
  signed-in process user's SID as owner and grants that user sole access,
  even when Windows would default to the Administrators group.
- Files are named `aerocast-store-<id>.py`. The Store checks the stamp and
  exact bytes before changes. It stages to an exclusive, non-script file
  and publishes by handle without replacing an existing name. Updates move
  the original to a `.bak` name before publishing; if publication fails the
  Store attempts to restore it. If a competing file blocks restoration, the
  error gives the backup path. An interrupted update can leave `.tmp` or
  `.bak` files; inspect them manually. Neither extension is indexed.
- Modified managed scripts are excluded on reload. For an editable, independent
  copy, choose **Copy Reviewed Python Source** and save under a different name
  without the reserved `aerocast-store-` prefix. Copying consumes the review.
  See [Windows Script Commands](SCRIPT_COMMANDS.md#windows-script-commands).

**If a Windows change is blocked:** Check the path and reason shown by the
Store. For an ownership or access-list error, inspect **Properties → Security
→ Advanced** on the named file or folder. If a previous elevated run left
an Administrators-owned scripts directory, close AeroCast and choose a new,
unused first scripts path under your profile (for example
`~/AppData/Local/AeroCast/store-scripts`). Start AeroCast as your usual user
and let the Store create that directory. Existing files are not migrated or
re-permissioned. For a sharing violation, close editors holding the file open;
for a link or extra stream, inspect the original separately before retrying.

## Configure Your Own Catalog

Point `builtin.store` at a private local JSON file or a pinned HTTPS URL in `~/.aerocast.toml`:

```toml
[plugins."builtin.store".preferences]
catalog = "~/.config/aerocast/catalog.json"
# Optional for local files; required for HTTPS URLs:
# blake3 = "<lowercase 64-hex BLAKE3 digest of catalog.json>"
```

- **Local files**: must be an absolute or `~/` path to a regular (non-symlink) file, ≤512 KiB.
- **HTTPS URLs** (macOS and Linux): fetched on demand via `curl` (5 s timeout, no redirects, credentials, query, or fragment, ≤512 KiB), verified against `blake3`, and cached until reload. Compute the pin with `b3sum catalog.json`.

## Catalog Format (1–128 Packages)

A catalog is a JSON array of 1–128 objects. Every object shares:

- `id`: unique, 1–40 lowercase ASCII letters, digits, or hyphens (cannot start with `-`).
- `version`: positive 32-bit integer (increment for every update).
- `kind`: `"script"` (default if omitted) or `"extension"`.
- `blake3`: lowercase hex BLAKE3 digest.

### Script Command (`"kind": "script"`)

- `source`: UTF-8 script ≤32 KiB with an absolute shebang, LF endings, final newline, `@raycast.schemaVersion 1`, title ≤128 bytes, mode `compact`, `fullOutput`, or `silent`, and `@raycast.needsConfirmation true`.
- `blake3`: BLAKE3 of the raw `source` bytes (including trailing newline).

```sh
jq -n --rawfile source my-command.sh \
  --arg hash "$(b3sum my-command.sh | cut -d ' ' -f1)" \
  '[{id:"my-command", kind:"script", version:1, source:$source, blake3:$hash}]' > catalog.json
```

Installed as `aerocast-store-<id>` (mode `0700`) on Unix or `aerocast-store-<id>.py` on Windows in the first `[scripts].directories`
entry (default `~/.config/aerocast/scripts`) with a trailing `# AeroCast Store <id> <version> <blake3>` stamp.

### Extension Package (`"kind": "extension"`)

- `files`: JSON object mapping 1–32 relative file paths to UTF-8 text contents (total ≤256 KiB, max nesting depth 8, no hidden/leading-`-` segments, no symlinks or path traversal). Must include a valid `plugin.toml` or Raycast `package.json` passing external manifest validation.
- `blake3`: domain-separated BLAKE3 over `"aerocast-store-extension-v1\0"`, file count (`u64` LE), and each sorted entry's `(path_len u64 LE, path, content_len u64 LE, content)`.

Installed atomically into `<first [extensions].directories>/<id>` (default
`~/.config/aerocast/plugins/<id>`) with an `.aerocast-store.json` integrity stamp
recording `id`, `version`, `blake3`, and the exact managed file list.
