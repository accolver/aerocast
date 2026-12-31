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

## Review, approve and test a package

**Installation does not permit execution.** Every external worker needs a local
approval, even when the manifest requests no capabilities. The old
`AEROCAST_ALLOW_UNSANDBOXED_EXTENSIONS=1` switch is ignored. Remove it from
your launcher environment and restart the daemon after upgrading.

For a local Node example, start AeroCast with the same user and local data
directory as the CLI, then:

```sh
aerocast plugin init hello --template js
aerocast plugin verify hello
aerocast plugin dev hello
aerocast plugin review ext.hello
```

On Windows, install Node.js 20+ and make `node.exe` available on the daemon's
`PATH` or set `[extensions].node-path` to its full path. The CLI installs to
`%APPDATA%\aerocast\plugins` and stores local approvals under
`%LOCALAPPDATA%\aerocast`. After reviewing the files, use
`aerocast plugin approve ext.hello DIGEST --unsandboxed` only for trusted code;
the Linux isolation profile is unavailable on Windows.

`review` lists the installed directory, entrypoints, requested broker
capabilities, file inventory, execution status and a **local execution digest**.
Read the files in that directory, including dependencies. A digest identifies
bytes; it does not establish authorship or safety. For a custom installation,
pass `--path /absolute/path/to/package` to **both** `review` and `approve`.
Use the exact manifest plugin ID, including `ext.` where applicable.

On Linux with a trusted Node installation, system Bubblewrap at `/usr/bin/bwrap`
and permission for Bubblewrap to create user namespaces, replace `DIGEST` with all 64 hex
characters from the review:

```sh
aerocast plugin approve ext.hello DIGEST
aerocast run ext.hello:main
```

Look for “Hello from AeroCast!” in the launcher. For a package requesting
capabilities, also run `aerocast plugin grant ext.hello` before invoking it.
This grants **only the declared broker capabilities**. It cannot authorize
execution or relax the Linux profile. CLI activation is asynchronous; check
the launcher for startup errors. Run `aerocast reload-config` if a live
reload did not reach the daemon.

### Execution modes

Some distributions restrict user namespaces with AppArmor. If isolated
startup fails, check whether your system permits `/usr/bin/bwrap` to create
them. Installing the binary alone may not be sufficient. AeroCast does not
change system policy or fall back to unrestricted execution.

- **Isolated** (`approve`, default): Linux `node-compat` with Node only.
  This is a host-dependent profile; verify it on your system before relying on it.
  AeroCast invokes Bubblewrap with separate namespaces including network,
  PID, IPC and user, drops capabilities, disables nested user namespaces and
  starts a new session. It mounts the staged package, Node, runtime scripts
  and selected system library directories read-only. The profile includes
  `/proc`, a minimal `/dev` and ephemeral `/tmp` (32 MiB), with
  `supportPath` at `/tmp/support`. No host home or persistent support directory
  is mounted. Use broker `LocalStorage` for persistent state. Direct network
  access to the host or Internet is unavailable; network-domain grants govern
  brokered URL opening, not `fetch`. The broker refuses host file open, reveal,
  trash and named-application requests. The profile does not prevent subprocesses **inside**
  the sandbox or enforce a hard process-tree resource budget.
- **Unsandboxed** (`approve ext.hello DIGEST --unsandboxed`): only for code
  you trust with **everything your account can access**. Includes direct native
  file, process and network access outside the broker. Only the package files
  are pinned; runtime binaries, system libraries and code loaded externally
  are part of your trust decision. This is the only execution mode offered for
  Bun, stdio and platforms without the Linux profile. Bun and stdio also
  require Linux resident-memory monitoring. Node's memory limit covers V8 old
  space, not total memory.

Unsupported isolation, missing tools, incompatible Bubblewrap flags or
denied namespace setup **do not fall back** to an unsandboxed worker. An
approval records a policy, not proof that it works on your machine. To check
the Linux profile on your installation from a source checkout:

```sh
cargo test -p cast-ext-host --test ext_host_e2e isolated_node_cannot_access_host_files_or_host_network -- --ignored
```

This live test uses a host-only file, a local listener, a read-only package
write probe and a broker storage call. It is opt-in and requires the Linux
prerequisites above.

### Updates and revocation

The pin covers the canonical installation path, ID, sorted relative paths,
entry types, Unix executable bits and all file contents, including manifests,
hidden files and store stamps. Packages must use UTF-8 names, regular files
and directories only (64 MiB total, 8,192 entries, depth 32); links are
rejected. On invocation the host verifies the package even for a warm worker.
New workers run from private snapshots of the checked bytes. Editing the
installation cannot replace the files already staged for a running worker.
After edits rerun `dev`, review and approve the new digest. Existing broker
grants continue to apply only while their capability hash matches.

`aerocast plugin unapprove ext.hello` removes execution approval offline
without deleting grants, preferences or storage. `aerocast plugin revoke ext.hello`
also requests capability revocation from the running daemon. Workers check
for approval withdrawal during operation. Revocation cannot undo prior
actions or guarantee cleanup of detached unsandboxed processes. Approvals
live under `aerocast/extension-approvals-v1` in the user's local data
directory, outside package directories and config backups. Same-user programs
can change those files. Explicitly unapprove before manually removing a
package or removing it via the store: restoring identical bytes to the same
path can otherwise match an earlier pin.

## Configuration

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
aerocast plugin review <id> [--path <installed-directory>]
aerocast plugin approve <id> <digest> [--path <installed-directory>] [--unsandboxed]
aerocast plugin unapprove <id>
aerocast plugin remove <id>
aerocast plugin grant <id>
aerocast plugin revoke <id>
aerocast plugin dev <path>
```

- **`init <name>`** creates a new directory with `plugin.toml` and a `no-view` command that displays “Hello from AeroCast!”. The default `stdio` template writes an executable Python 3 worker at `bin/main`. Use `--template js` for a `node-compat` command at `src/main.js` (Node.js or Bun). `ts` is an alias for the same JavaScript starter. WASM, QuickJS, and theme-only runtimes are unsupported. For example, run `aerocast plugin init hello --template js`, then `aerocast plugin verify hello` and `aerocast plugin install hello`.
- **`install <path>`** stages a copy without symlinks (max 64 MiB, max depth 32), checks the manifest again, then renames it into the plugins directory (`~/.config/aerocast/plugins` on Unix or `%APPDATA%\aerocast\plugins` on Windows) and reloads the daemon. An existing directory is upgraded only if its manifest declares the exact same plugin ID. Both `install` and `dev` preserve grants and stored data on upgrades, and clear stale grants and credentials before a fresh install. If publishing an upgrade fails, AeroCast restores the previous directory or reports where to recover it.
- **`remove <id>`** requires one installed directory with a matching external manifest. It clears that plugin’s approvals, grants and stored data, removes the package, and reloads the daemon. Resolve duplicate installations or damaged manifests before trying again.
- **`grant <id>` / `revoke <id>`** manages the extension's declared capability set in `ext_grants`. The CLI also withdraws execution approval on revoke.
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
- **Environment**: The launcher clears inherited environment variables and sets runtime metadata. Unsandboxed workers also receive the user's `PATH`, `HOME`, selected locale variables and a temporary directory under `supportPath`. Extensions can receive declared preferences, including passwords, through the broker.
- **Lifecycle**: Workers are reaped on idle and stopped on lock, sleep, config reload or daemon exit. Unix process groups aid cleanup; they are not an OS sandbox.
