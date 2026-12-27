# Product Requirements Document — AeroCast

- **Project:** AeroCast (`aerocast`)
- **Sibling Project:** [AeroGrid](https://github.com/accolver/aerogrid)
- **Status:** Rev 6 (Pluggable Microkernel Architecture — Aligned with Hardened TDD Rev 6)
- **Target Platforms:** macOS 13+ · Linux (Wayland: KDE Plasma 6 / Bazzite, GNOME 46–51, wlroots/Niri; X11) · Windows 10 1809+ / Windows 11
- **License:** MIT OR Apache-2.0 (open source, local-first)
- **Companion Documents:** [README.md](./README.md) · [TDD.md](./TDD.md) · [docs/PLUGIN_ARCHITECTURE_RESEARCH.md](./docs/PLUGIN_ARCHITECTURE_RESEARCH.md)

---

## 1. Vision & Problem Statement

Raycast set the bar for keyboard-driven desktop launchers: sub-frame responsiveness, a consistent Action Panel (`Mod+K`), deep clipboard/snippet utilities, scriptable workflows, and clean native rendering. However, its ecosystem creates friction for multi-OS engineers:

1. **Platform Lock-In:** macOS-first with uneven or unavailable native parity on Linux (especially Wayland desktops like KDE Plasma 6 / Bazzite and GNOME) and Windows.
2. **Closed Source & Subscription Walls:** Core workflows like sync, advanced history, and deep customization sit behind closed binaries and cloud accounts.
3. **Dotfiles Drift:** Power users moving between macOS, Linux, and Windows end up maintaining three separate launchers with incompatible configs, shortcuts, and scripts.

**AeroCast** solves this with a single open-source, local-first, GPU-accelerated launcher built in Rust and GPUI on a **pluggable microkernel architecture**. It delivers Raycast-grade speed, native declarative UI ergonomics, and deep multi-language extensibility across macOS, Linux, and Windows from one declarative `~/.aerocast.toml` file that lives cleanly in git dotfiles, and integrates natively with [AeroGrid](https://github.com/accolver/aerogrid).

---

## 2. Target Users & Core Jobs to Be Done

1. **Multi-OS Systems & Application Engineer (Primary Persona):**
   - Uses macOS at work and Linux (Bazzite / KDE Plasma 6 / GNOME) or Windows at home, often paired with AeroGrid.
   - Wants identical muscle memory (hotkey trigger, `Mod+K` Action Panel, clipboard history, quicklinks, calculator) synced via dotfiles with zero account sign-in.
2. **Keyboard-First Power User / Scripter:**
   - Already maintains a folder of Bash, Python, PowerShell, or Bun scripts (including Raycast Script Commands) and wants instant invocation with argument prompts and clean output views.
3. **Extension & Plugin Author:**
   - Wants to build fast, keyboard-centric tools (`List`, `Grid`, `Detail`, `Form`, `ActionPanel`, inline providers, fallbacks, themes, or headless tools) in TypeScript/React (`@aerocast/api` + `@raycast/api` shim), WebAssembly/WIT (Rust, Go, Zig, C, Python), or stdio JSON-RPC executables—with strict OS sandboxing, batteries-included host services (`OAuth`, `Cache`, `LocalStorage`, `Preferences`), and native GPUI performance, without shipping an Electron app or depending on a closed store.

---

## 3. Product Goals & Explicit Non-Goals (Through `v1.0.0`)

### Goals
- **Instant Responsiveness:** Overlay appears in `< 16 ms` p95 from hotkey press (warm resident shell); keystroke-to-rendered-results stays `< 8 ms` p95 on local indexes.
- **True Cross-Platform Parity:** Identical core semantics, ranking, Action Panel grammar, and TOML config across macOS, Linux (Wayland & X11), and Windows, with honest platform capability reporting where Wayland compositors impose protocol limits.
- **Privacy by Default:** Zero telemetry, zero mandatory cloud accounts, padded XChaCha20-Poly1305 AEAD encryption + keyed deduplication for clipboard history, full key + RAM zeroization on screen lock, and strict password-manager exclusion.
- **Low Resource Footprint:** `< 45 MB` private dirty memory on Linux (`< 55 MB` on macOS/Windows) when warm-hidden (excluding GPU driver shared mappings and active thumbnail LRU), `< 0.1%` idle CPU.
- **Pluggable Microkernel Architecture (Core Tenet from `v0.1.0`):** Built-in features (Apps, Calculator, Quicklinks, Clipboard, Snippets, Scripts, AeroGrid, File Search, Emoji, System) dogfood the **exact same** manifest, provider, command, view, action, preference, and fallback contract as third-party plugins. Any built-in plugin can be enabled, disabled, aliased, or replaced in `~/.aerocast.toml`. External plugins plug into one versioned protocol (`aerocast-plugin-v1`) across 4 progressive tiers (Built-in Rust, Raycast Script Commands, Polyglot WASM/WIT & Stdio JSON-RPC, and TypeScript/React with pluggable runtime host adapters) with zero-boot lazy activation and idle worker reaping.
- **Dotfiles-First Configuration & Decentralized Plugins:** Human-editable `~/.aerocast.toml` with additive defaults, layered `[os.*]` overrides, declarative plugin sources (local paths, pinned Git URLs, or open JSON indexes), live hot-reload, and actionable `file:line:col` diagnostics.
- **AeroGrid Companion Experience:** Automatic local IPC integration with AeroGrid for window/workspace switching without subprocess lag.

### Explicit Non-Goals (Up to `v1.0.0`)
- **No Cloud Account, Sync Service, or Telemetry:** Config and snippets sync via the user's git/dotfiles or sync folder; encrypted clipboard stays local to the machine.
- **No Built-In Hosted AI / LLM Subscription:** AI workflows can be built by users as Script Commands or Extensions bringing their own keys/endpoints.
- **No Electron, WebView UI, or Deno Runtime:** All native UI renders through GPUI, and AeroCast never uses or embeds Deno.
- **No Custom Full-Text File Content Indexing Engine:** File Search (`v0.5.0`) queries native OS indexes (Spotlight `mdfind`, Baloo/Tracker, Windows Search) or user-configured `fd` rather than running a duplicate background crawler.
- **No SIP Disabling, Kernel Drivers, or `input`-Group Keylogger Daemons:** Operates strictly through documented OS user-space APIs (never asks Linux users to join the privileged `input` group).
- **No Closed Extension Store Lock-In:** Extensions load from local paths or open git/manifest repositories.

---

## 4. Functional Requirements

### FR-0: Pluggable Microkernel, Provider Registry & Unified Plugin Contract (`P0` — `v0.1.0`)
- **Dogfooded Built-In Providers:** Every built-in capability (`builtin.apps`, `builtin.calc`, `builtin.quicklinks`, `builtin.aerogrid`, `builtin.clipboard`, `builtin.snippets`, `builtin.scripts`, `builtin.files`, `builtin.emoji`, `builtin.system`) implements the universal plugin contract (`PluginManifest` + `ContributionPoints` + `ViewNode`/`ActionNode` + `Preferences`) rather than hardcoded core silos. Users can disable, re-prioritize, or swap any built-in provider in `~/.aerocast.toml` (e.g., swapping `builtin.aerogrid` for a Hyprland/Yabai plugin or `builtin.calc` for Qalculate).
- **Declarative Contribution Points & Zero-Boot Lazy Activation:** Plugins declare static manifests (`plugin.toml` or Raycast-compatible `package.json`) indexed at startup without executing plugin code. Supported contribution points:
  - `view` commands (`List`, `List.Dropdown`, `List.Item.Detail`, `Grid`, `Detail`, `Detail.Metadata`, `Form`)
  - `no-view` commands (silent/toast/HUD/clipboard/IPC actions)
  - `root-item-provider` (asynchronously cached items indexed directly into Root Search for `< 1 ms` lookup)
  - `inline-provider` (live top-of-search instant answers or prefix-triggered results bounded by strict latency & `QueryGen` cancellation)
  - `fallback` commands (receiving unmatched `fallbackText` when Root Search has no local hit)
  - `background-refresh` (`interval >= 60 s`, paused while locked)
  - `tool` (typed JSON-schema headless capabilities invocable via CLI, `launchCommand`, or local/BYOK automation)
  - `theme` (pure declarative visual token bundles requiring zero code execution or capabilities)
- **Typed Preferences & Inline Arguments:** Global and per-command declarative preferences (`text`, `password`, `checkbox`, `dropdown`, `file`, `directory`) editable in GPUI Settings or `[plugins."<id>".preferences]` in `~/.aerocast.toml` (`password` secrets stored exclusively in encrypted `store.db`, never plaintext TOML); missing required preferences auto-render a native Setup Form before launching the command. Commands may declare up to 3 inline root-search arguments (`text`, `password`, `dropdown`).
- **Decentralized, Dotfiles-First Distribution:** Plugins load from local folders (`~/.config/aerocast/plugins/`), pinned Git repositories (`git+https://...#v1.2.0`), or open registry index JSONs, declarable in `~/.aerocast.toml` (`[[plugins]]`) for reproducible cross-machine sync.

### FR-1: Root Search & Application Launcher (`P0` — `v0.2.0`, Built-In Provider `builtin.apps`)
- Launch installed desktop applications across macOS (`.app` bundles + system utilities), Linux (XDG `.desktop` entries honoring `NoDisplay`/`OnlyShowIn`/`NotShowIn`/`Hidden`, Flatpak exports, and AppImage desktop entries), and Windows (Start Menu `.lnk`, `App Paths`, and UWP `shell:AppsFolder`).
- Fuzzy subsequence matching with word-boundary bonuses, acronym matching (`vsc` -> `Visual Studio Code`), and persisted exponential-decay frecency scoring (`cast-storage` SQLite).
- Custom command aliases, per-command direct global hotkeys, hiding/excluding noisy apps, and configurable `[search] fallback-commands` when no local item matches.
- First-run hotkey conflict detection (since `Alt+Space` is commonly bound by GNOME/KDE/Windows window menus) with guided rebind UX.
- Live refresh of installed applications via filesystem watchers without daemon restart.

### FR-2: Universal Navigation Stack, Action Panel & Confirmation Modals (`P0` — `v0.2.0`)
- Every command renders using a small, consistent set of declarative views: `List` (with optional split detail pane), `Grid`, `Detail` (Markdown + metadata sidebar), and `Form`.
- Built-in `ConfirmationDialog` modal for destructive commands (`Empty Trash`, `needsConfirmation` scripts, dynamic local-path quicklinks, and all execution intents triggered by untrusted `aerocast://` deeplinks). Defaults focus strictly to **Cancel** with a `>= 500 ms` input dwell guard against confirm-jacking and displays the resolved command/URL/path and arguments with BiDi/control characters escaped.
- Consistent keyboard model everywhere:
  - `Enter`: primary action (dispatched against stable `(session_id, frame_id, target_item_id, action_id)`, never a bare stale list index)
  - `Mod+Enter`: secondary action
  - `Mod+K`: opens the searchable Action Panel overlay showing all contextual actions, sections, and bound shortcuts
  - `Esc`: closes ConfirmationDialog -> closes Action Panel -> clears non-empty search query -> pops view stack -> hides overlay
- Toast notifications (non-blocking bottom bar status) and compact HUD confirmations (auto-dismissing centered pill).

### FR-3: Inline Calculator, Units & Timezones (`P0` — `v0.2.0`)
- Live decimal-accurate evaluation directly in Root Search with zero mode switching:
  - Decimal arithmetic (`0.1 + 0.2 == 0.3`), percentages, powers (bounded against DoS), parentheses, common math functions (`sqrt`, `sin`, `cos`, `log`, `round`)
  - Unit conversions (`120 lb to kg`, `42 C to F`, `512 MiB to GB`)
  - Programmer conversions (`0xff to dec`, `4096 to hex`, `0b101010`)
  - Date & timezone queries (`3pm EST to PST`, `now + 45 days`, `days until 2027-01-01`) backed by bundled IANA TZ data
  - Currency conversion (`250 EUR to USD`) using a locally cached offline rate table (bundled static rates in `v0.2.0`; opt-in HTTPS ECB/Frankfurter cache refresh in `v0.5.0`, off by default in offline mode)
- `Enter` copies result to clipboard; `Mod+Enter` pastes directly into previous active app (or copies with HUD fallback where auto-paste is unavailable).

### FR-4: Encrypted Clipboard History (`P0` — `v0.5.0`)
- Captures text (plain, plus plain-text extraction from rich/HTML), file paths, and PNG/bitmap images (configurable per-item cap `max-item-mb = 10` up to `50`, total store cap `max-total-mb = 250` up to `1024`, pinned sub-quota ensuring unpinned headroom).
- Deduplicates identical items via keyed cryptographic hash, bumping recency without losing pinned status.
- Searchable list with live side-pane preview (full text decrypted on demand, monospace preview, character/word count, image thumbnail, source app icon & timestamp).
- Actions: Paste to frontmost app (`Enter`), Copy to clipboard (`Mod+Enter`), Paste as plain text, Pin/Unpin, Delete item, Clear unpinned history.
- **Strict Privacy & Security Controls (Hard Requirement):**
  - Honors OS concealed/transient/password-manager markers (`org.nspasteboard.ConcealedType`/`TransientType`/`AutoGeneratedType`, `x-kde-passwordManagerHint=secret`, Windows `ExcludeClipboardContentFromMonitorProcessing` presence and `CanIncludeInClipboardHistory == DWORD(0)`).
  - Additive, case-insensitive per-OS default denylists covering all 6 common password managers (1Password, Bitwarden, KeePassXC, Apple Passwords, Proton Pass, Dashlane — including Linux Flatpak reverse-DNS IDs and Windows UWP `CoreWindow` resolution).
  - Honest Wayland capability policy: on GNOME Wayland (which omits `ext-data-control-v1` / `zwlr_data_control_manager_v1`), clipboard watching requires the opt-in AeroCast GNOME Shell bridge extension connected over a private `0600` daemon UDS (never session D-Bus), filtering concealed/denylisted offers before transmission; without it, clipboard capture degrades honestly with `aerocast doctor` guidance.
  - All persisted clipboard payloads, source app IDs, and exact sizes are padded and encrypted at rest with XChaCha20-Poly1305 AEAD using domain-separated subkeys derived from an OS keychain master key; deduplication uses a separate keyed BLAKE3 subkey.
  - On OS screen lock/sleep, the master key, derived subkeys, active overlay/form secrets, capped RAM search previews (`<= 4 KiB`/item, `<= 4 MiB` total), ephemeral RAM ring (`<= 32 MiB`), active extension workers, and UI/daemon thumbnail caches are zeroized and dropped immediately; the overlay cannot open while locked.
  - CLI clipboard read/copy/paste (`aerocast clipboard list|copy|paste`) is disabled by default (`[ipc] allow-cli-clipboard = false`) so unprivileged same-UID processes cannot dump clipboard history.
  - Configurable retention TTL (default `30 days`, unpinned items auto-pruned + WAL truncated; pinned items retained within pinned sub-quota until unpinned or explicitly cleared).

### FR-5A: Quicklinks (`P0` — `v0.2.0`)
- Named URLs or local file/app paths supporting dynamic placeholders (`{argument name="query"}`, `{clipboard}`, `{date format="%Y-%m-%d"}`) prompted inline before opening.
- URL Quicklinks enforce a safe scheme allowlist (`[security] allowed-url-schemes = ["https", "http", "mailto"]`), forbid placeholders in the scheme or host, and safely encode placeholders (percent-encoding query parameters and safely encoding path segments without allowing `..` or authority injection).
- Local path Quicklinks validate static base paths (allowing Unix `/...`, `~/...`, Windows `C:\...`; rejecting `..`, control bytes, ADS colons, drive-relative paths, and Windows UNC/NT device paths `\\`, `//`, `\??\`, `\\?\`, `\\.\`) separately from substituted placeholder values (rejecting leading `/` or `\`, drive prefixes, `..`, `:`, control bytes, and Windows reserved device names), and require `ConfirmationDialog` for any local-path quicklink containing dynamic placeholders.

### FR-5B: Text Snippets (`P1` — `v0.5.0`)
- Named text templates stored in `~/.config/aerocast/snippets.toml` (dotfiles-friendly, human-readable) with placeholders (`{clipboard}`, `{date}`, `{time}`, `{cursor}`).
- Triggerable from the launcher on every OS (`Enter` pastes into previous app or copies with HUD notice).
- Opt-in background keyword auto-expansion (e.g., `;email`) is explicitly deferred until post-`v0.5.0` (macOS `CGEventTap` with `IsSecureEventInputEnabled` suppression, Windows `WH_KEYBOARD_LL`, Linux X11 only — never requiring Linux `input` group).

### FR-6: Raycast-Compatible Script Commands (`P0` — `v0.5.0`)
- Indexes scripts in configured `[scripts] directories` declaring `@raycast.schemaVersion 1` comment headers on macOS, Linux, and Windows (including `.ps1`, `.py`, `.js`, `.ts`, `.sh`, `.bat`, `.cmd` with safe interpreter dispatch on Windows).
- Supports all `schemaVersion 1` metadata: `title`, `mode` (`fullOutput`, `compact`, `silent`, `inline`), `packageName`, `icon`, `iconDark`, `description`, `author`, `authorURL`, `needsConfirmation` (rejected on `inline` mode), `currentDirectoryPath` (defaults to script parent dir), `refreshTime` (for `inline` mode, `>= 10s` floor, max 10 active auto-refreshing scripts, paused while hidden), and `argument1`..`argument3` (`type`: `text` | `password` | `dropdown` with `data`, `placeholder`, `optional` preserving positional empty strings, `percentEncoded` per RFC 3986).
- Password arguments are masked in UI (`SecretString`), never logged, saved in command history, or echoed in CLI status (with documented Raycast v1 caveat that `argv`-passed values are visible in OS process listings while executing).
- Arguments pass strictly via `argv` (zero shell string interpolation) with `AEROCAST_*` context environment variables.
- Supports cancellation (`Ctrl+C` / process-group or Job-Object kill) and configurable execution timeout.

### FR-7: Native AeroGrid Integration (`P1` — `v0.2.0`)
- Auto-discovers AeroGrid's local IPC socket (and optional `session.token`) when `[aerogrid] enabled = "auto"` (options: `"auto" | "always" | "off"`).
- Built-in commands with zero subprocess spawn overhead and zero blocking IPC on overlay show:
  - **Switch Window:** fuzzy search AeroGrid-managed windows across workspaces/monitors and focus on `Enter`.
  - **Switch Workspace:** jump to occupied or persistent workspaces.
  - **Move Focused Window to Workspace:** passes the cached pre-overlay `--window-id` so AeroCast never moves its own overlay window.
  - **Run AeroGrid Layout/Command:** `layout`, `balance-sizes`, `flatten-workspace-tree`, `reload-config`.
- Degrades cleanly (hides AeroGrid commands without errors) when AeroGrid is not running.

### FR-8: Declarative Configuration & 5-Profile Layering (`P0` — `v0.1.0`)
- Single entry config `~/.aerocast.toml` (overridable via `AEROCAST_CONFIG` or `--config`).
- Two-axis layering validated across all **5 runnable OS profiles**: `macos`, `linux/wayland-layershell`, `linux/wayland-gnome`, `linux/x11`, and `windows`.
- Live hot-reload on file save (watching parent dir for atomic rename saves); invalid edits keep the last known-good config active and display `file:line:col` diagnostics with typo suggestions.

### FR-9: OS File Search & Built-In System Commands (`P1` — `v0.5.0`)
- **Search Files Command:** Dedicated command delegating async path/name queries to native OS search (`mdfind` on macOS, Baloo/Tracker/`fd` on Linux, Windows Search) with generation-tagged results.
- **Built-In System Commands** (implemented via typed `PlatformBackend` sub-traits with explicit confirmation where destructive):
  - Lock Screen, Sleep, Empty Trash (always confirms), Toggle Dark Mode (where supported)
  - Audio Output/Input Switcher & Volume Control
  - Process Killer (live process list with CPU/RAM, PID + start-time verification, and `SIGTERM`/`SIGKILL`)
  - Emoji & Unicode Symbol Picker (bundled offline CLDR dataset with keyword search and frecency)
  - Reload Config, Open Config in `$EDITOR`, Restart AeroCast, Export Diagnostics (`doctor`)

### FR-10: Polyglot Sandboxed Plugin Runtimes, Host Services & `@aerocast/api` (`P0` Core Protocol `v0.1.0` · Out-of-Process Hosts `v0.6.0`)
- **One Protocol (`aerocast-plugin-v1`), Four Progressive Tiers:**
  - **Tier 0 (`v0.1.0`–`v0.5.0`):** Built-in Rust providers compiled in-process (`< 1 ms` latency, 100% dogfooding the universal plugin contract).
  - **Tier 1 (`v0.5.0`):** Raycast-compatible Script Commands (`@raycast.schemaVersion 1`) automatically adapted into standard commands.
  - **Tier 2 (`v0.6.0`):** Polyglot out-of-process plugins via **WebAssembly Component Model (`wasm32-wasip2` + WIT via Wasmtime)** (single portable `.wasm` binary across all 3 OSes/architectures for Rust, Go, Zig, C, Python) AND **Stdio JSON-RPC executables** (Sunbeam / Pop-Launcher / Flow Launcher model for zero-SDK local CLI plugins).
  - **Tier 3 (`v0.6.0`):** TypeScript/React extensions via **`@aerocast/api`** (custom JSX/React reconciler projecting `<List>`, `<List.Dropdown>`, `<List.Item.Detail>`, `<Grid>`, `<Detail>`, `<Detail.Metadata>`, `<Form>`, `<ActionPanel>`, `<Action.Push>`, `useNavigation`, `showToast`, `showHUD`, `Clipboard`, `LocalStorage`, `Cache`, `OAuth.PKCEClient`, `getPreferenceValues`, `launchCommand`, `environment.canAccess`) plus an opt-in **`@raycast/api` compatibility shim** (`@aerocast/raycast-compat`) that maps cross-platform Raycast primitives cleanly and reports unsupported macOS-only APIs honestly via `environment.canAccess(...)`.
- **Pluggable Runtime Host Adapters:** Because `cast-daemon` communicates exclusively via the `PluginRuntimeHost` trait over `aerocast-plugin-v1`, AeroCast bundles lightweight zero-dependency **QuickJS** + **Wasmtime** hosts inside OS-sandboxed `aerocast-ext-host` by default, while allowing an opt-in **Node.js / Bun Raycast-Compat Host Adapter** (for npm-heavy community Raycast extensions; never Deno) to plug into the exact same capability broker and native GPUI renderer without bloating default installs.
- **Zero-Direct-I/O OS Sandbox & Idle Reaping:** Every out-of-process host runs inside an OS sandbox (Landlock + seccomp on Linux, `(deny default)` Seatbelt on macOS, zero-capability AppContainer + Job Object on Windows) with lazy activation on demand, idle worker hibernation/reaping (`60 s` default TTL) to protect warm-hidden RAM, and immediate termination on `SessionLocked` (`I4`).
- **Capability Manifest & Host Services:** Default-deny permissions pinned by cryptographic hash in `store.db` (`ext_grants`, re-confirming in `ConfirmationDialog` on install or privilege escalation) and enforced in `cast-daemon` for:
  - `network` (strict URL parse, `.no_proxy()`, pinned resolved global-unicast IP, redirect re-checks stripping cross-origin credentials, response/timeout caps)
  - `filesystem` (directory-handle `cap-std`, regular files only, read/write byte caps, zero symlink escape)
  - `clipboard` (`clipboard.read` gated by `I4` + foreground-visible only, `clipboard.write` gated by visible + unlocked + size cap + `concealed: true` support, `clipboard.paste` gated by one-shot user-activation token + `I10`)
  - `exec` (scrubbed `env_clear()` + binary/arg policy) and `env`
  - `oauth` (host-managed `OAuth.PKCEClient` browser auth flow, loopback/`aerocast://oauth/callback` redirect handling, and encrypted token storage in `store.db` so plugins never implement raw auth flows or handle client secrets)
  - `cross-plugin` (`launchCommand` between plugins with manifest allowlist or explicit user consent)
  - `LocalStorage` (namespaced encrypted KV) & `Cache` (bounded disk-backed LRU per plugin)
- **First-Class Plugin Developer Tooling:** `aerocast plugin init | dev | install | list | inspect | verify | remove` with live hot-reload into the active GPUI overlay, structured error overlays, manifest/capability linting, and latency/memory inspection.

---

## 5. Non-Functional Requirements

| Category | Target | Measurement |
|---|---|---|
| Overlay show latency | `< 16 ms` p95 (warm resident shell -> first rendered frame) | L5 OS instrumentation |
| Keystroke-to-list-render | `< 8 ms` p95 (10,000 indexed items) | Criterion + GPUI frame trace |
| Core search query latency | `< 1 ms` p99 (10,000 items, fuzzy + frecency) | `criterion` benchmark |
| Inline calculator evaluation | `< 0.1 ms` p99 | `criterion` benchmark |
| CLI IPC round-trip | `< 5 ms` p95 (`aerocast toggle` / `status`) | Real UDS / Named Pipe benchmark |
| Idle CPU usage | `< 0.1%` sustained | OS profiler over 10 min idle |
| Private dirty memory (warm hidden, excl. GPU driver `.so` & thumbnail LRU) | `< 45 MB` Linux · `< 55 MB` macOS/Windows | OS PSS/private-dirty audit (calibrated in `v0.1.0` spike) |
| Startup to hotkey ready | `< 250 ms` cold start | Daemon boot trace |
| Privacy & security | Zero telemetry; zero plaintext clipboard on disk; zero concealed captures; keys + RAM zeroized on screen lock | Automated L2/L4/L5 security tests |
| Keyboard accessibility | 100% keyboard operable; full IME composition support; HiDPI/fractional scale crisp | Manual + L5 E2E |

---

## 6. Release Milestones & Exit Criteria

1. **`v0.1.0` Pure Microkernel Core, Plugin Contracts & GPUI Spike:** Workspace crate DAG enforced by `xtask verify-deps`; `cast-core` microkernel + universal plugin/provider registry (`cast-plugin-api` / `cast-protocol` `aerocast-plugin-v1` manifest, contribution points, `ViewNode`/`ActionNode`, capability & host-service contracts), `cast-config` (including `[[plugins]]` & per-plugin preferences/overrides), `cast-cli-args`, `cast-calc`, `cast-script`, `cast-platform`, `cast-ipc`, `cast-cli` passing L1 `proptest` invariants, L2 snapshots, and L4 fault-injection tests on all 3 OSes in CI; GPUI platform spike verifying macOS `NSPanel`, Wayland `layer-shell` recreate/monitor targeting, Windows `SW_HIDE`/`SW_SHOW`, Linux X11 packaging (`dlopen` vs split UI binaries), and warm-hidden memory baseline.
2. **`v0.2.0` GPUI Shell, Storage Base & macOS Daily Driver:** Resident GPUI `NSPanel` overlay (`ActivationPolicy::Accessory`), `cast-storage` (SQLite + persisted frecency), Carbon hotkeys, first Tier-0 built-in plugins (`builtin.apps`, `builtin.calc`, `builtin.quicklinks`, `builtin.aerogrid`), Action Panel, ConfirmationDialog, theme plugin loader, and CLI working natively on macOS 13+.
3. **`v0.3.0` Linux Daily Driver:** Supervised split `aerocast-daemon` + `aerocast-ui` over private `socketpair`, native Wayland `gpui::layer_shell` (KDE Plasma 6 / wlroots / Niri) + GNOME `xdg_toplevel` (`xdg_activation_v1` + optional GNOME Shell bridge over private UDS), XDG Portal `GlobalShortcuts`, pure-Rust X11 daemon backend (`zero libxcb`), and `.desktop` app provider.
4. **`v0.4.0` Windows Daily Driver:** DirectX GPUI `PerMonitorV2` overlay, `RegisterHotKey`, Start Menu / UWP app provider, session-scoped Named Pipe SDDL IPC + `AllowSetForegroundWindow` handoff inside `cast-ipc`, and tray icon.
5. **`v0.5.0` Power Utilities & Tier-1 Plugins:** Tier-0 built-in plugins for encrypted clipboard history (OS keychain + domain-separated XChaCha20-Poly1305 + keyed dedup + lock-screen key/RAM zeroization + per-OS additive password manager denylist), snippets, OS file search, emoji picker, and system commands across all 3 OSes, plus Tier-1 Raycast Script Commands (`schemaVersion 1`) adapter.
6. **`v0.6.0` Polyglot Sandboxed Plugin Runtimes (Tiers 2 & 3):** OS-sandboxed out-of-process `aerocast-ext-host` (WASM Component Model / WIT via Wasmtime + QuickJS JS/TS host + Stdio JSON-RPC adapter), pluggable `PluginRuntimeHost` adapter architecture (enabling optional Node.js/Bun Raycast-compat host), capability broker + `OAuth.PKCEClient` + `Cache` + `LocalStorage` + `launchCommand`, `Grid` & `Form` GPUI views, `@aerocast/api` SDK + `@raycast/api` compat shim, `aerocast plugin init|dev|verify` DevTools, and first-party reference plugins across Rust/WASM, TypeScript/React, and Python/Stdio.
7. **`v0.7.0` Hardening & Polish:** Fuzz corpus expansion, `cargo-mutants` on pure core crates, performance profiling against all NFR budgets, and accessibility/IME audit.
8. **`v1.0.0` GA & Distribution:** Signed macOS DMG, Linux Homebrew formula + systemd unit + AppImage, Windows per-user WiX MSI, clean SAST/audit gates, and full documentation.

---

## 7. Open Product Decisions (Tracked Pre-`v0.2.0`)

1. **GPUI Upstream vs Pinned Patchset & Linux X11 Packaging:** Validate during the `v0.1.0` spike whether upstream `gpui`/`gpui_platform` exposes all required window hooks and whether Linux ships a `dlopen`-based X11/Wayland `aerocast-ui` or split `aerocast-ui-{wayland,x11}` binaries.
2. **Wayland Paste-to-Frontmost-App UX:** Confirmed default is honest `CopyToClipboard + HUD ("Copied — press Ctrl+V")` on compositors without synthetic paste, with opt-in GNOME bridge support for seamless auto-paste (KDE Plasma 6 uses `org_kde_plasma_window_management` for active-window attribution and defaults to copy + HUD).
3. **Snippet Auto-Expansion (`post-v0.5.0`):** Launcher-triggered snippet pasting ships in `v0.5.0`; background keystroke auto-expansion is explicitly deferred post-`v0.5.0` pending secure per-OS input monitoring design (with `IsSecureEventInputEnabled` suppression on macOS and zero `input`-group requirement on Linux).
4. **Optional Node.js / Bun Raycast-Compat Runtime Adapter (`v0.6.0+`):** Default bundled `aerocast-ext-host` ships zero-dependency QuickJS + Wasmtime (WASM/WIT) for minimal footprint and strict zero-direct-I/O OS sandboxing (never Deno). Because runtime hosts plug into `cast-daemon` behind `aerocast-plugin-v1`, decide post-`v0.6.0` whether to ship an opt-in Node.js/Bun compat adapter for npm-heavy community Raycast extensions (using user-installed Node.js/Bun) under a documented relaxed-sandbox trust tier or keep strict QuickJS/WASM-only sandboxing.
