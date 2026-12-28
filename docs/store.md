# Extension Store

Search for **Extension Store** (`builtin.store:browse`) on macOS or Linux to browse,
inspect, install, update, and remove both **Script Commands** and full **Extension Packages**
(`cast-ext-host`). The bundled catalog includes [two example Script Commands](../examples/store/catalog.json)
that work offline.

## Review & Install Workflow

1. Open **Extension Store** and select a Script Command or Extension Package, then press **Enter**.
   - **Script Commands**: displays full source code, interpreter, ID, version, and BLAKE3 digest.
   - **Extension Packages**: displays the manifest (`Plugin ID`, `Name`, `Version`, `Runtime`, `Description`), declared commands, **Requested Capabilities** (default-deny summary), file list, and the full source of every file.
2. Press **Esc** to return to the store, type `install <id>`, and press **Enter** on **Confirm install `<id>`**. Reviews expire after 5 minutes (300 s) or when you review another package.
3. Installation atomically stages files, writes an integrity stamp, and reloads AeroCast automatically. It **never** executes code during install or auto-grants capabilities (external extensions requesting capabilities still require `aerocast plugin grant <id>`).

For updates, review the newer version and enter `update <id>`. To manage or remove
installed packages offline, type `installed` (or `installed <filter>`), review the
package, and enter `remove <id>`. Modified or unmanaged files/directories are left
untouched so you can inspect them manually.

## Configure Your Own Catalog

Point `builtin.store` at a private local JSON file or a pinned HTTPS URL in `~/.aerocast.toml`:

```toml
[plugins."builtin.store".preferences]
catalog = "~/.config/aerocast/catalog.json"
# Optional for local files; required for HTTPS URLs:
# blake3 = "<lowercase 64-hex BLAKE3 digest of catalog.json>"
```

- **Local files**: must be an absolute or `~/` path to a regular (non-symlink) file, ≤512 KiB.
- **HTTPS URLs**: fetched on demand via `curl` (5 s timeout, no redirects, credentials, query, or fragment, ≤512 KiB), verified against `blake3`, and cached until reload. Compute the pin with `b3sum catalog.json`.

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

Installed as `aerocast-store-<id>` (mode `0700`) in the first `[scripts].directories`
entry (default `~/.config/aerocast/scripts`) with a trailing `# AeroCast Store <id> <version> <blake3>` stamp.

### Extension Package (`"kind": "extension"`)

- `files`: JSON object mapping 1–32 relative file paths to UTF-8 text contents (total ≤256 KiB, max nesting depth 8, no hidden/leading-`-` segments, no symlinks or path traversal). Must include a valid `plugin.toml` or Raycast `package.json` passing external manifest validation.
- `blake3`: domain-separated BLAKE3 over `"aerocast-store-extension-v1\0"`, file count (`u64` LE), and each sorted entry's `(path_len u64 LE, path, content_len u64 LE, content)`.

Installed atomically into `<first [extensions].directories>/<id>` (default
`~/.config/aerocast/plugins/<id>`) with an `.aerocast-store.json` integrity stamp
recording `id`, `version`, `blake3`, and the exact managed file list.
