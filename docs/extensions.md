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

- **AeroCast `plugin.toml`**: declares `id` (non-`builtin.*`), `name`, `version`, `runtime` (`node-compat` or `stdio`), `commands`, `preferences`, `capabilities`, and optional `entrypoint` or `[entrypoints]`.
- **Raycast `package.json`**: automatically mapped to `ext.<name>` with command modes, arguments, preferences, and platform filters. Commands with `"mode": "menu-bar"` are skipped.

Command entrypoints are resolved strictly inside the extension root in this order:
1. Explicit `plugin.toml` `[entrypoints].<command_id>` or `entrypoint`.
2. `src/<id>.tsx`, `src/<id>.ts`, `src/<id>.jsx`, `src/<id>.js`, `dist/<id>.js`, `dist/<id>.mjs` (plus `bin/<id>` and `<id>` for `stdio`).

## Configuration

External worker execution is disabled by default. To run trusted local extensions, start
the daemon with `AEROCAST_ALLOW_UNSANDBOXED_EXTENSIONS=1`. This enables unsandboxed
workers for **all** installed extensions. Check the configured directories first.
These processes have your OS privileges; API grants only restrict calls through AeroCast.
Node's memory setting limits V8 old space, not total process memory. Bun and stdio
require resident-memory monitoring and may be unavailable on your platform.
Opening preferences requests the config editor (`$EDITOR`).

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

### Extension preferences

Use `[plugins."ext.<id>"]` for `enabled`, `priority`, and `prefix`. Set ordinary
preferences under `[plugins."ext.<id>".preferences]`. An explicit value overrides
the selected command's default, which overrides the extension default. Missing
required values prevent that command from launching.

Never put a password in `~/.aerocast.toml`. Startup and reload reject overrides
for any password declared by the extension or one of its commands, even if the
name looks harmless. Remove the override and reload before setting it securely.

With the daemon running, the session unlocked, and the extension active:

```sh
aerocast plugin inspect ext.demo
aerocast plugin set-password ext.demo color
```

Choose a name from `password_preferences` in the inspection output. Enter the
value at the hidden terminal prompt. Run the same command to replace it. The
CLI stores it encrypted in `store.db` using the system keychain. The value is
never a command-line argument or a config value. An authorized command receives
only extension-wide preferences and its own command preferences through
`getPreferenceValues`. Password defaults are ignored. Names are shared within
an extension; use distinct names for different credentials. Clearing
`LocalStorage` preserves passwords; uninstalling removes them.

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
- **`OAuth.PKCEClient`**: RFC 7636 S256 PKCE using a loopback callback on `127.0.0.1` with a dynamically assigned port (120 s default callback timeout). Use the returned `redirectURI` for the token exchange. Tokens are stored encrypted under the `ext-secret-aead` subkey in `ext_local_storage` and gated by `oauth_hosts`.
- **Feedback & Prompts**: `Toast`, `showToast`, `showHUD`, `confirmAlert`.
- **System & Context**: `launchCommand` (cross-extension launches require `cross_plugin`), `getSelectedText`, `getSelectedFinderItems`, `getFrontmostApplication`, `getApplications`, `getDefaultApplication`, `open`, `showInFinder`, `trash`, `getPreferenceValues`, and `environment` (`extensionName`, `commandName`, `commandMode`, `supportPath`, `assetsPath`, `isDevelopment`, `appearance`, `launchType`, `launchContext`, `raycastVersion`, `textSize`).

## CLI Management

```sh
aerocast plugin list [--json]
aerocast plugin init <name> [--template stdio|js]
aerocast plugin inspect <id>
aerocast plugin verify <path>
aerocast plugin install <path>
aerocast plugin remove <id>
aerocast plugin grant <id>
aerocast plugin revoke <id>
aerocast plugin dev <path>
```

- **`init <name>`** creates a new directory with `plugin.toml` and a `no-view` command that displays “Hello from AeroCast!”. The default `stdio` template writes an executable Python 3 worker at `bin/main`. Use `--template js` for a `node-compat` command at `src/main.js` (Node.js or Bun). `ts` is an alias for the same JavaScript starter. WASM, QuickJS, and theme-only runtimes are unsupported. For example, run `aerocast plugin init hello --template js`, then `aerocast plugin verify hello` and `aerocast plugin install hello`.
- **`install <path>`** stages a copy without symlinks (max 64 MiB, max depth 32), checks the manifest again, then renames it into `~/.config/aerocast/plugins/<name>` and reloads the daemon. An existing directory is upgraded only if its manifest declares the exact same plugin ID. Both `install` and `dev` preserve grants and stored data on upgrades, and clear stale grants and credentials before a fresh install. If publishing an upgrade fails, AeroCast restores the previous directory or reports where to recover it.
- **`remove <id>`** deletes the installed external plugin, revokes its capability grant, and reloads the daemon.
- **`grant <id>` / `revoke <id>`** approves or revokes the extension's declared capability set in `ext_grants`.
- **`dev <path>`** installs a snapshot using the same checks as `install`. Discovery skips symlinks, so rerun `aerocast plugin dev <path>` after each edit. Keep the source outside its installation directory. If an older `dev` command left a symlink at the destination, verify where it points and remove only the link before retrying.

## Deeplinks (`aerocast://` & `raycast://`)

Open deeplinks via `aerocast open <url>` (all execution intents are parsed strictly without executing code first and require confirmation):

- `aerocast://extensions/<plugin_id>/<command_id>?arguments=<json>&context=<json>&fallbackText=<text>`
- `raycast://extensions/<author>/<extension>/<command_id>?arguments=<json>&context=<json>&fallbackText=<text>` (maps to `ext.<extension>`; rejects `builtin.*` spoofing)
- `aerocast://search?q=<query>` (or `query=`)
- `aerocast://run/<stable_key>?q=<query>`

`arguments` must be a flat JSON object of strings, numbers, or booleans; `context` must be valid JSON.

## Security & Lifecycle

- **Capability Pinning (`ext_grants`)**: External extensions run **default-deny**. Requested capabilities (`network_domains`, `filesystem_read`, `filesystem_write`, `clipboard_read`, `clipboard_write`, `clipboard_paste`, `exec_binaries`, `oauth_hosts`, `cross_plugin`) are canonicalized and hashed with BLAKE3 into SQLite `ext_grants`. Any capability change invalidates the prior grant until re-approved.
- **Sanitized Environment**: Workers launch with `env_clear()` and receive only `PATH`, `HOME`, a private `TMPDIR` under `supportPath/tmp`, locale variables (`LANG`, `LC_ALL`, `TZ`), and `AEROCAST_*` runtime metadata—never parent credentials or API keys.
- **Process-Group Isolation & Session Lock Termination**: Each worker runs in its own Unix process group. On session lock, system sleep, config reload, or daemon exit, `ExtensionHost::terminate_all()` immediately terminates every running extension process group with `SIGKILL`. Idle workers are automatically reaped.
