# Pluggable Architecture Research & Design Synthesis

- **Project:** AeroCast (`aerocast`)
- **Date:** 2026-12-26
- **Companion Documents:** [README.md](../README.md) · [PRD.md](../PRD.md) · [TDD.md](../TDD.md)

This document synthesizes architectural research across modern launchers, command palettes, and extensible editors to establish **Pluggable Architecture** as a first-class core tenet of AeroCast from `v0.1.0` onward—rather than a late-stage add-on.

---

## 1. Landscape Survey: How Raycast and Others Build Pluggable Architectures

We evaluated 13 extensible launchers and developer platforms across five distinct architectural families:

| System | Domain & Host Stack | Extension Languages | Execution & Isolation Model | UI Rendering Paradigm | Key Architectural Strength | Primary Trade-Off / Limitation |
|---|---|---|---|---|---|---|
| **Raycast** | macOS / Windows native launcher (Swift / C++) | TypeScript / React | Pooled Node.js Worker Threads (V8 isolates) + IPC bridge | Custom `react-reconciler` serializing component trees to native UI (`List`, `Grid`, `Detail`, `Form`, `ActionPanel`, `MenuBarExtra`) | Gold-standard DX + uniform native UX; batteries-included `OAuth` PKCE, `Cache`, `LocalStorage`, `Preferences`, `Arguments`, `Tools`, `launchCommand` | Closed-source host; JS/Node-only walled garden; no OS-level zero-I/O capability sandbox |
| **Vicinae** | Linux / macOS native launcher (C++ / Qt) | TypeScript / React (`@vicinae/api` + `@raycast/api` shim), Script Commands | Decoupled C++ server (`vicinae-server`) + isolated Node.js worker processes over local IPC | Serialized React UI tree projected to native Qt widgets; unified `RootSearch` + `RootItemProvider` registry | Proves Raycast-compatible declarative React extensions can run natively on Linux without Electron; built-ins & extensions share `RootSearch` | Requires Node.js runtime; OS-specific Raycast APIs still diverge; no strict OS-level zero-I/O capability sandbox |
| **Microsoft Command Palette (`CmdPal`)** | Windows launcher (WinUI 3 / C#) | C# / .NET / C++ / WinRT | Out-of-process COM/WinRT extension servers (`ExtensionsContract`) | Typed page & command interfaces (`ICommandProvider`, `IListPage`, `DynamicListPage`, `IContentPage`, `IFormContent`, `IFallbackCommandItem`) | **Built-in features are implemented as extensions** using the exact same contract as 3rd-party plugins; first-class fallback handlers | Windows-only COM/WinRT coupling; heavier OOP boilerplate than declarative React |
| **Project Gauntlet** | Cross-platform launcher (Rust) | TypeScript / React | Embedded **Deno / V8** runtime with manifest permission gates | Custom React reconciler projecting to native Rust UI | Rust core + permission-gated JS/React + **decentralized Git-URL plugin distribution** (zero centralized store lock-in) | Single-language (JS/TS) runtime; Deno/V8 embedding increases binary size & memory baseline |
| **Kunkun** | Cross-platform launcher (Tauri / Rust + SvelteKit) | TypeScript / JS + external runtimes (Deno/Bun/Node) | `kkRPC` bidirectional RPC across iframes / workers / processes + dynamic permission proxy | WebView / SvelteKit UI + declarative templates | Granular manifest-declared permission groups (`clipboard:read-text`, FS, net) with transparent user consent & audit logging | WebView/Tauri footprint; relies on browser engine rather than pure GPU-native widgets |
| **Pop!_OS Launcher & Walker/Elephant** | Linux launchers (Rust / Go / GTK) | Any language (Rust, Go, Python, Bash, JS) | Out-of-process daemon (`pop-launcher` / `elephant`) spawning provider subprocesses over **JSON/stdio** or UDS | Flat result items + context actions | **Microkernel purity:** *every* data source (apps, calc, files, windows, clipboard, scripts) is a pluggable provider speaking one protocol | Flat result lists lack rich multi-step `Detail`/`Form`/`Grid` navigation stacks |
| **Sunbeam** | Cross-platform TUI launcher (Go) | Any language via shebang / CLI | On-demand CLI subprocesses returning structured **JSON Pages** (`List`, `Detail`, `Form`) + Actions over stdout | Declarative TUI views rendered by host | Proves rich multi-view UI (`List`, `Detail`, `Form`) works cleanly over a simple **language-agnostic JSON-over-stdio** contract | Cold-start process spawn latency per interaction; no warm reactive state |
| **Flow Launcher** | Windows launcher (C# / .NET) | C#, Python, JS/TS, any executable | In-process .NET plugins + out-of-process **JSON-RPC over stdio** (`IPublicAPI` callbacks) | Native WPF list + context menu | Pragmatic hybrid: fast native plugins + language-agnostic JSON-RPC stdio plugins | Windows-only; no OS sandboxing for plugins |
| **Alfred** | macOS launcher (ObjC / Swift) | Any language via shebangs + visual node workflows | Ephemeral subprocesses exchanging JSON Script Filter feedback + env vars | Native list filter, grid, text view, Universal Actions | Zero-friction scripting in any language; composable multi-step workflow piping & Universal Actions | High spawn latency; weak persistent state; macOS-only closed source |
| **Albert & KRunner** | Linux launchers (C++ / Qt) | C++ shared libs, Python, D-Bus runners (KRunner) | In-process C++/Python (Albert) or out-of-process D-Bus runners (KRunner) | Native Qt result list | Clean query-routing taxonomy (`TriggerQueryHandler`, `GlobalQueryHandler`, `IndexQueryHandler` in Albert; async `RunnerContext` in KRunner) | In-process C++/Python crashes host (Albert); D-Bus is Linux-only and flat-list oriented |
| **VS Code** | Cross-platform IDE (Electron / TS) | JS / TS | Dedicated out-of-process **Extension Host** over IPC | Restricted API + Contribution Points + Webviews | **Gold-standard extensibility engineering:** static declarative manifests, **Contribution Points**, **lazy Activation Events**, and **dogfooding built-in extensions** | Node.js memory bloat; process separation without true OS capability sandboxing |
| **Zed** | Cross-platform IDE (Rust + **GPUI**) | Rust (and any language compiling to WASI P2) | Embedded **Wasmtime** executing **WebAssembly Component Model (`.wasm` + WIT)** | Host-owned native GPUI rendering (extensions supply data/providers, not raw DOM) | Near-native speed, single cross-platform `.wasm` binary, strict linear-memory + capability-based WASI sandbox, compile-time WIT contracts | Higher authoring friction than TS/React; limited arbitrary UI primitives |
| **Obsidian** | Knowledge base (Electron / TS) | JS / TS | In-process direct DOM & vault API access | Full DOM / React / Svelte injection | Maximum flexibility for community plugins | Zero sandboxing; memory leaks and breaking internal APIs destabilize host |

---

## 2. Deep Dive: Why Raycast's Architecture Works So Well (and Where We Can Improve on It)

Raycast's extension ecosystem succeeded because of six tightly integrated design choices:

1. **Declarative Native UI Projection (No WebViews):**
   Extensions never touch HTML, CSS, or OS window APIs. A custom `react-reconciler` turns `<List>`, `<Grid>`, `<Detail>`, `<Form>`, `<ActionPanel>`, and `<Toast>` into a serialized render tree sent over IPC to the native shell. Every extension automatically inherits AeroCast's `< 16 ms` keyboard navigation, theme, IME handling, accessibility, and `Mod+K` Action Panel grammar.
2. **Rich Declarative Manifest (`package.json`):**
   Before a single line of extension code executes, the host knows the extension's commands, execution **modes** (`view`, `no-view`, `menu-bar`, `inline`), inline root-search **arguments** (`text`, `password`, `dropdown`), typed **preferences** (global and per-command, with automatic required-setup prompts), **tools** (headless structured capabilities), and **cross-extension** declarations.
3. **Composable Lifecycle & Navigation Primitives:**
   `useNavigation` (`push`/`pop`), `PopToRootType`, `launchCommand` (invoking another command or plugin with arguments/context), and **Fallback Commands** (`fallbackText` when Root Search has no local hit) turn isolated plugins into a cohesive keyboard workflow engine.
4. **Batteries-Included Host Services:**
   Instead of every plugin reinventing persistence, caching, or OAuth flows, the host provides:
   - **`LocalStorage`**: Namespaced encrypted key-value store.
   - **`Cache`**: Disk-backed LRU cache keeping worker heaps small.
   - **`OAuth.PKCEClient`**: Host-managed PKCE browser auth flow, redirect capture, and secure token storage.
   - **`Clipboard`**: Typed copy/paste/read with `concealed: true` privacy hints.
   - **`Environment`**: Capability probing (`canAccess(...)`), appearance, and launch context.
5. **Isolated Execution (Worker Threads / Processes):**
   Extension event loops and heap limits are isolated from the native UI thread so slow network calls or infinite loops never stall keyboard input.
6. **Zero-Friction Developer Loop:**
   Standard TypeScript/React + hot reload + instant error overlays lower the barrier to authoring high-craft extensions to minutes.

### Where AeroCast Can Go *Further* Than Raycast

| Raycast Gap | Solution Learned from Others | AeroCast Design |
|---|---|---|
| Built-in features & extensions live in separate worlds | **VS Code** (built-in extensions) + **CmdPal** (`ICommandProvider`) + **Pop/Elephant** (provider microkernel) | **Microkernel Core (`v0.1.0`):** Built-in features (Apps, Calc, Quicklinks, Clipboard, Snippets, Scripts, AeroGrid, File Search, Emoji, System) implement the **exact same `Provider` / `Command` / `ViewNode` / `Action` contract** as external plugins—and can be disabled, aliased, or replaced in `~/.aerocast.toml`. |
| Locked strictly to JavaScript/Node.js | **Zed** (WASM Component Model / WIT) + **Sunbeam / Flow / Pop-Launcher** (JSON-RPC stdio) + **Alfred** (Scripts) | **One Protocol (`aerocast-plugin-v1`), 4 Execution Tiers:** Built-in Rust (Tier 0), Script Commands (Tier 1), Polyglot WASM/WIT & Stdio JSON-RPC (Tier 2), and TypeScript/React `@aerocast/api` (Tier 3)—plus pluggable runtime adapters so an optional Node.js/Bun compat host (never Deno) can plug into the same wire protocol. |
| Broad Node.js OS access without OS-level zero-I/O capability sandbox | **Zed** (WASI capabilities) + **Kunkun** (granular manifest permissions) + **Gauntlet** (Deno permissions) | **Defense-in-Depth Capability Sandbox:** Zero-direct-I/O OS sandbox (Landlock+seccomp / `(deny default)` Seatbelt / Windows zero-capability AppContainer) + pinned capability hash (`ext_grants`) + daemon-brokered SSRF-safe network, `cap-std` FS, `I4`-gated clipboard, and `env_clear()` exec. |
| Centralized closed store & cloud sync | **Gauntlet** (Git-URL plugins) + **VS Code** (open manifests) | **Decentralized, Dotfiles-First Distribution:** Load plugins from local paths, pinned Git URLs (`git+https://...#v1.2.0`), or open JSON indexes, declarable directly inside `~/.aerocast.toml` so one dotfiles repo reproduces your entire plugin setup across macOS, Linux, and Windows. |
| Memory bloat from eager/Node workers | **VS Code** (lazy Activation Events + static Contribution Points) + **QuickJS / Wasmtime** | **Zero-Boot Lazy Activation & Idle Reaping:** Static manifest indexing only at startup; workers spawn lazily on invocation/trigger and hibernate after idle TTL (e.g., 60 s), preserving AeroCast's `< 45 MB` warm-hidden RAM budget. |

---

## 3. Core Architectural Principles Adopted for AeroCast

Based on this research, AeroCast adopts **six foundational pluggability tenets** starting in `v0.1.0`:

### Tenet 1: Microkernel Core & Built-In Dogfooding
`cast-core` does **not** hardcode feature silos. It is a pure, deterministic microkernel owning:
- The **Plugin & Provider Registry** (manifests, contribution points, preferences, aliases, hotkeys, fallback ordering, enable/disable overrides).
- The **Root Search & Frecency Aggregator** (unifying `RootItemProvider`, `InlineProvider`, and `FallbackProvider` contributions deterministically under `I3`).
- The **Universal View Stack, Action Panel, ConfirmationDialog, and Lock-Epoch FSM** (`I1`–`I10`).

Every built-in feature (`apps`, `calc`, `quicklinks`, `aerogrid`, `clipboard`, `snippets`, `scripts`, `files`, `emoji`, `system`) is a **Tier-0 Built-In Plugin** implementing the same manifest, command, view, action, preference, and fallback abstractions as external plugins. Users can disable or swap any built-in plugin in `~/.aerocast.toml` (for example, replacing `builtin.calc` with a Qalculate plugin, or `builtin.aerogrid` with a Hyprland/Niri/Yabai window-manager plugin).

### Tenet 2: Static Contribution Points & Zero-Boot Lazy Activation (VS Code + Raycast)
Plugins **never** run arbitrary code during daemon startup. Every plugin declares a static manifest (`plugin.toml` or Raycast-compatible `package.json`) describing:
- **Commands & Modes:** `view`, `no-view`, `inline-provider`, `root-item-provider`, `fallback`, `background-refresh`, `tool` (typed JSON-schema headless capability), and `theme` (pure declarative visual tokens, zero code).
- **Activation Triggers:** `onCommand`, `onRootPrefix` (e.g., `=`, `gh `, `> `), `onFallback`, `onInterval` (floored at `>= 60 s`, paused while locked/hidden unless opted in), `onDeeplink`.
- **Typed Arguments & Preferences:** Inline root-search arguments (`text`, `password`, `dropdown`) and declarative settings (`text`, `password`, `checkbox`, `dropdown`, `file`, `directory`) configurable in GPUI Settings or `~/.aerocast.toml` (with `password` values stored exclusively in encrypted `store.db`).
- **Platform & Capability Requirements:** Supported OS/compositor tags and default-deny capability grants (`network`, `filesystem`, `clipboard.*`, `exec`, `env`, `oauth`, `cross-plugin`).

### Tenet 3: One Wire Protocol (`aerocast-plugin-v1`), Four Pluggable Execution Tiers
All out-of-process plugins—regardless of authoring language or runtime—speak **one** versioned, length-prefixed JSON-RPC protocol (`cast-protocol::plugin_v1`) to `cast-daemon`'s capability broker and `cast-core`'s `ViewNode` renderer:

| Tier | Runtime | Best For | Isolation & Latency | Target Milestone |
|---|---|---|---|---|
| **Tier 0** | Built-In Rust Providers (`cast-plugin-*`) | Apps, Calc, Quicklinks, AeroGrid, Clipboard, Snippets, Scripts, Files, Emoji, System | In-process `#![forbid(unsafe_code)]` / audited backend traits; `< 1 ms` | `v0.1.0`–`v0.5.0` |
| **Tier 1** | Script Commands (`@raycast.schemaVersion 1`) | Quick 1-file Bash, Python, PowerShell, Bun automations | Subprocess `argv`-only (zero shell interpolation), timeout & kill group | `v0.5.0` |
| **Tier 2** | **WASM Component Model (WIT / Wasmtime)** & **Stdio JSON-RPC Executables** | Portable polyglot plugins (Rust, Go, C, Zig, Python) & local CLI integrations | Double-sandboxed (Wasmtime memory/fuel + OS sandbox) for WASM; OS-sandboxed subprocess for Stdio | `v0.6.0` |
| **Tier 3** | **TypeScript / React (`@aerocast/api` + `@raycast/api` shim)** | Rich interactive extensions with familiar Raycast DX & custom JSX/React reconciler | Bundled zero-dep OS-sandboxed QuickJS host (`aerocast-ext-host`), plus **pluggable host adapter slot** for an opt-in Node.js/Bun Raycast-compat runtime (never Deno) | `v0.6.0` |

### Tenet 4: Pluggable Runtime Host Adapters (Solving QuickJS vs. Node.js Cleanly)
A key lesson from comparing Raycast/Vicinae (Node.js), Zed (Wasmtime), and Sunbeam/Flow (stdio) is that **no single runtime optimizes for every trade-off simultaneously**:
- **QuickJS** gives tiny footprint (~300 KiB), instant startup, and zero-direct-I/O OS sandboxing—ideal as AeroCast's default bundled JS/TS host.
- **Wasmtime (WIT)** gives near-native compute speed, single cross-platform `.wasm` artifacts, and polyglot language support (Rust/Go/Zig/C/Python).
- **Node.js / Bun (opt-in compat host, never Deno)** gives broad npm ecosystem compatibility for porting existing Raycast Store extensions that depend on Node APIs.
- **Stdio JSON-RPC** gives zero-toolchain polyglot extensibility for power users.

Because `cast-daemon` talks exclusively to a **`PluginRuntimeHost` trait** speaking `aerocast-plugin-v1`, AeroCast ships QuickJS + Wasmtime (plus Script Commands and Stdio JSON-RPC) cleanly without hard-coupling the core to any one VM, while allowing an optional Node.js/Bun Raycast-compat host adapter to plug in cleanly with identical capability governance and `ViewNode` rendering.

### Tenet 5: Query-Routing Discipline (Protecting `< 1 ms` Root Search & `< 16 ms` Show)
Borrowed from Albert (`IndexQueryHandler` vs `TriggerQueryHandler` vs `GlobalQueryHandler`), Vicinae (`RootItemProvider`), and CmdPal (`IFallbackCommandItem`):
1. **Indexed Root Items (`< 1 ms` p99, zero IPC on keystroke):** `root-item-provider` plugins push/refresh compact `CatalogEntry` snapshots asynchronously on Lane 2 (cached in `cast-core` / `store.db`). Keystrokes NEVER block on out-of-process RPCs.
2. **Inline Instant Providers (`< 25 ms` async budget, `QueryGen`-tagged):** `inline-provider` plugins (e.g., Calculator, Unit/Currency Converter, Prefix-triggered lookups) run deterministically (Tier 0) or asynchronously on Lane 2 with strict `QueryGen` superseding (`I8`) so stale keystrokes are instantly dropped.
3. **Fallback Providers (zero-hit / bottom-of-list):** `fallback` commands receive `fallbackText` without polling on every keystroke.
4. **Active View Sessions:** Once a user opens a `view` command, `UiIntent` events stream to that single active plugin session over `aerocast-plugin-v1` with `ViewGen`/`ItemId` identity safety (`I6`).

### Tenet 6: First-Class Host Services & Universal Security Invariants
Every external plugin—across Tiers 1, 2, and 3—inherits AeroCast's hardened security posture automatically:
- **Capability Pinning (`ext_grants`):** Cryptographic hash of approved manifest capabilities stored in `store.db`; any install or privilege escalation requires `ConfirmationDialog` (`Cancel` default, `>= 500 ms` dwell).
- **Host-Managed Services:** `Preferences`, encrypted `LocalStorage`, bounded disk `Cache`, host-managed `OAuth.PKCEClient`, `Clipboard` (`I4`/`I10`-gated + `concealed: true` support), `launchCommand` (cross-plugin consent), and `environment.canAccess(...)`.
- **Lock-Epoch Zeroization (`I4`, `I8`):** `SessionLocked` immediately terminates active external plugin workers (`SIGKILL` / Job Object), drops cached plugin views/secrets, and rejects invocations until unlocked.
- **First-Class Plugin DevTools:** `aerocast plugin init|dev|install|list|inspect|verify|remove` with live hot-reload into GPUI and manifest/capability linting.
