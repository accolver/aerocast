# Extension Runtime (`@raycast/api` & `@aerocast/api`)

AeroCast runs external extensions out-of-process through `cast-ext-host`, supporting
TypeScript/React extensions written against `@raycast/api` or `@aerocast/api` as well
as native `stdio` JSON-RPC plugins.

## Supported Runtimes

- **Node.js (v20+)** — built-in zero-dependency JSX/TypeScript transpiler and ESM loader (`module.register`).
- **Bun** — native TypeScript/JSX execution via `Bun.plugin`.
- **Stdio JSON-RPC (`stdio`)** — any executable speaking newline-delimited `aerocast-plugin-v1` JSON-RPC over stdin/stdout.

Extension `console.*` output is redirected to stderr so stdout stays strictly reserved
for framed JSON-RPC messages (capped at 4 MiB per line).

## Discovery & Manifests

At startup and on config reload, AeroCast scans 1-level subdirectories across
`[extensions].directories` (up to 256 extensions) with **zero extension code execution**.
Symlinks and path-escaping directories are skipped during discovery.

Each extension directory must contain one manifest (max 512 KiB):

- **AeroCast `plugin.toml`**: declares `id` (non-`builtin.*`), `name`, `version`, `runtime` (`node-compat`, `quick-js`, or `stdio`), `commands`, `preferences`, `capabilities`, and optional `entrypoint` or `[entrypoints]`.
- **Raycast `package.json`**: automatically mapped to `ext.<name>` with command modes, arguments, preferences, and platform filters. Commands with `"mode": "menu-bar"` are skipped.

Command entrypoints are resolved strictly inside the extension root in this order:
1. Explicit `plugin.toml` `[entrypoints].<command_id>` or `entrypoint`.
2. `src/<id>.tsx`, `src/<id>.ts`, `src/<id>.jsx`, `src/<id>.js`, `dist/<id>.js`, `dist/<id>.mjs` (plus `bin/<id>` and `<id>` for `stdio`).

## Configuration

Configure the extension runtime in `~/.aerocast.toml` (supports `[os.<family>.extensions]` overrides):

```toml
[extensions]
directories = ["~/.config/aerocast/plugins"]
# Optional explicit path; otherwise `node` or `bun` is resolved from PATH
node-path = "/usr/local/bin/node"
auto-reload = false
memory-limit-mb = 128 # 16..=1024
timeout-secs = 30     # 1..=300
```

Per-extension overrides use `[plugins."ext.<id>"]` (`enabled`, `priority`, `prefix`, and non-secret `preferences`). Secret/password preferences are forbidden in plaintext `~/.aerocast.toml` and must be stored in encrypted `store.db`.

## `@raycast/api` & `@aerocast/api` Compatibility

### Declarative Views & Actions

- **`List`**: `List.Section`, `List.Item`, `List.EmptyView`, `List.Dropdown` (`Item`, `Section`), `List.Item.Detail` (`Metadata.Label`, `Link`, `TagList`, `Separator`).
- **`Grid`**: `Grid.Section`, `Grid.Item`, `Grid.EmptyView`, `Grid.Dropdown`, `Grid.Inset`, `Grid.Fit`, `Grid.AspectRatio`.
- **`Detail`**: `Detail.Metadata` (`Label`, `Link`, `TagList`, `Separator`).
- **`Form`**: `Form.TextField`, `Form.PasswordField`, `Form.TextArea`, `Form.Checkbox`, `Form.Dropdown`, `Form.DatePicker`, `Form.TagPicker`, `Form.Description`, `Form.Separator`.
- **`ActionPanel` & `Action`**: `ActionPanel.Section`, `ActionPanel.Submenu`, `Action.CopyToClipboard`, `Action.Paste`, `Action.OpenInBrowser`, `Action.Open`, `Action.OpenWith`, `Action.Push`, `Action.SubmitForm`, `Action.ShowInFinder`, `Action.Trash`, `Action.CreateQuicklink`, `Action.Style`.
- **`MenuBarExtra`**: skipped on manifest import and stubbed as a no-op (`null`) in the runtime shim.

### Hooks, Navigation & Host APIs

- **React & Navigation**: `useState`, `useReducer`, `useRef`, `useMemo`, `useCallback`, `useEffect`, `useLayoutEffect`, `useContext`, `createContext`, `Fragment`, `memo`, `forwardRef`, `useNavigation` (`push`, `pop`), `popToRoot`, `closeMainWindow`.
- **`Clipboard`**: `copy`, `paste`, `read`, `readText`, `clear` (gated by `clipboard_read` / `clipboard_write` / `clipboard_paste`).
- **`LocalStorage`**: `getItem`, `setItem`, `removeItem`, `allItems`, `clear` — persisted in SQLite `ext_local_storage`, strictly isolated per plugin ID.
- **`Cache`**: synchronous bounded key-value cache stored in the extension's private `supportPath` (default 10 MiB, max 50 MiB).
- **`OAuth.PKCEClient`**: RFC 7636 S256 PKCE flow using an ephemeral `127.0.0.1:0` loopback callback listener (and `aerocast://oauth/callback` support, 120 s default timeout). Tokens are stored encrypted under the `ext-secret-aead` subkey in `ext_local_storage` and gated by `oauth_hosts`.
- **Feedback & Prompts**: `Toast`, `showToast`, `showHUD`, `confirmAlert`.
- **System & Context**: `launchCommand` (cross-extension launches require `cross_plugin`), `getSelectedText`, `getSelectedFinderItems`, `getFrontmostApplication`, `getApplications`, `getDefaultApplication`, `open`, `showInFinder`, `trash`, `getPreferenceValues`, and `environment` (`extensionName`, `commandName`, `commandMode`, `supportPath`, `assetsPath`, `isDevelopment`, `appearance`, `launchType`, `launchContext`, `raycastVersion`, `textSize`).

## CLI Management

```sh
aerocast plugin list [--json]
aerocast plugin init <name> [--template stdio|wasm|ts|theme]
aerocast plugin inspect <id>
aerocast plugin verify <path>
aerocast plugin install <path>
aerocast plugin remove <id>
aerocast plugin grant <id>
aerocast plugin revoke <id>
aerocast plugin dev <path>
```

- **`install <path>`** validates `plugin.toml` or `package.json`, copies the directory without symlinks (max 64 MiB, max depth 32) into `~/.config/aerocast/plugins/<name>`, and reloads the daemon.
- **`remove <id>`** deletes the installed external plugin, revokes its capability grant, and reloads the daemon.
- **`grant <id>` / `revoke <id>`** approves or revokes the extension's declared capability set in `ext_grants`.
- **`dev <path>`** validates the manifest and symlinks `<path>` (on Unix; copies on non-Unix) into `~/.config/aerocast/plugins/<name>` for local iteration, then reloads the daemon.

## Deeplinks (`aerocast://` & `raycast://`)

Open deeplinks via `aerocast open <url>` (all execution intents are parsed strictly without executing code first and require confirmation):

- `aerocast://extensions/<plugin_id>/<command_id>?arguments=<json>&context=<json>&fallbackText=<text>`
- `raycast://extensions/<author>/<extension>/<command_id>?arguments=<json>&context=<json>&fallbackText=<text>` (maps to `ext.<extension>`; rejects `builtin.*` spoofing)
- `aerocast://search?q=<query>` (or `query=`)
- `aerocast://run/<stable_key>?q=<query>`
- `aerocast://oauth/callback?state=<state>&code=<code>`

`arguments` must be a flat JSON object of strings, numbers, or booleans; `context` must be valid JSON.

## Security & Lifecycle

- **Capability Pinning (`ext_grants`)**: External extensions run **default-deny**. Requested capabilities (`network_domains`, `filesystem_read`, `filesystem_write`, `clipboard_read`, `clipboard_write`, `clipboard_paste`, `exec_binaries`, `oauth_hosts`, `cross_plugin`) are canonicalized and hashed with BLAKE3 into SQLite `ext_grants`. Any capability change invalidates the prior grant until re-approved.
- **Sanitized Environment**: Workers launch with `env_clear()` and receive only `PATH`, `HOME`, a private `TMPDIR` under `supportPath/tmp`, locale variables (`LANG`, `LC_ALL`, `TZ`), and `AEROCAST_*` runtime metadata—never parent credentials or API keys.
- **Process-Group Isolation & Session Lock Termination**: Each worker runs in its own Unix process group. On session lock, system sleep, config reload, or daemon exit, `ExtensionHost::terminate_all()` immediately terminates every running extension process group with `SIGKILL`. Idle workers are automatically reaped.
