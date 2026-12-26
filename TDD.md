# Technical Design Document — AeroCast (`aerocast`)

- **Repository:** `github.com/accolver/aerocast`
- **Sibling Architecture Reference:** [AeroGrid](https://github.com/accolver/aerogrid)
- **Status:** Hardened Rev 5 (Gate 1 Pass 1–4 Findings Resolved — Final Verification Ready)
- **Target Platforms & Delivery Order:** **Pure Core & GPUI Spike (`v0.1.0`)** → **macOS 13+ (`v0.2.0`)** → **Linux Wayland & X11 (`v0.3.0`)** → **Windows 10 1809+ / 11 (`v0.4.0`)** → **Utilities, Extensions & GA (`v0.5.0`–`v1.0.0`)**
- **UI Framework:** Standalone [`gpui` + `gpui_platform`](https://github.com/zed-industries/gpui) (Metal on macOS, Vulkan on Linux Wayland/X11 with `gpui::layer_shell`, DirectX on Windows)
- **Companion Documents:** [README.md](./README.md) · [PRD.md](./PRD.md)

---

## Table of Contents

1. [Overview, Architectural Mandate & Process Topology](#1-overview-architectural-mandate--process-topology)
2. [Workspace & Crate Dependency Architecture](#2-workspace--crate-dependency-architecture)
3. [Core Domain Model, Invariants (`I1`–`I10`) & Algorithms (`cast-core`)](#3-core-domain-model-invariants-i1i10--algorithms-cast-core)
4. [Configuration Schema & 5-Profile Layering (`cast-config`)](#4-configuration-schema--5-profile-layering-cast-config)
5. [CLI, Untrusted Deeplinks & Hardened IPC (`cast-cli-args`, `cast-ipc`, `cast-cli`)](#5-cli-untrusted-deeplinks--hardened-ipc-cast-cli-args-cast-ipc-cast-cli)
6. [Declarative UI Protocol, GPUI Lifecycle & Concurrency (`cast-protocol`, `cast-ui`, `cast-daemon`)](#6-declarative-ui-protocol-gpui-lifecycle--concurrency-cast-protocol-cast-ui-cast-daemon)
7. [Platform Backend Specifications (`cast-backend-*`)](#7-platform-backend-specifications-cast-backend-)
8. [OS-Sandboxed Extension Host (`cast-ext-host` — `v0.6.0`)](#8-os-sandboxed-extension-host-cast-ext-host--v060)
9. [Storage, Cryptography & Security Threat Model (`cast-storage`)](#9-storage-cryptography--security-threat-model-cast-storage)
10. [AeroGrid Sibling Integration](#10-aerogrid-sibling-integration)
11. [5-Layer Verification Plan & Calibrated Performance Budgets](#11-5-layer-verification-plan--calibrated-performance-budgets)
12. [Versioned Roadmap (`v0.1.0` → `v1.0.0`) & Risk Register](#12-versioned-roadmap-v010--v100--risk-register)

---

## 1. Overview, Architectural Mandate & Process Topology

### 1.1 Hard Separation Mandate
AeroCast enforces the same core-purity invariants proven in AeroGrid:

- **Pure Core Crates (`cast-core`, `cast-config`, `cast-cli-args`, `cast-protocol`, `cast-calc`, `cast-script`, `cast-platform`):** MUST carry `#![forbid(unsafe_code, clippy::disallowed_methods, clippy::disallowed_types)]`, **zero** OS-windowing or FFI dependencies, **zero** syscalls/network I/O, and **zero** wall-clock reads (`std::time::Instant` and `SystemTime` are banned via `clippy.toml`; inject `SimInstant` and `SimWallTime` via `cast-platform`).
- **Thin UI Shell (`cast-ui`):** Renders declarative `ViewNode` snapshots from `cast-core` via GPUI and emits `UiIntent` events back. `cast-ui` NEVER owns ranking logic, clipboard privacy rules, SQLite queries, script spawning, or extension lifecycle.
- **Thin Platform Backends (`cast-backend-*`):** Own OS FFI only (hotkeys, app/file discovery, clipboard hooks, paste injection, active-app & screen-lock detection, keychain, system actions). Backends NEVER own search state, view stacks, or persistence.
- **Thin CLI (`cast-cli`):** Carries `#![forbid(unsafe_code)]` and depends ONLY on `cast-cli-args` and `cast-ipc` (blocking `std` client; zero Tokio, zero GPUI, zero OS-windowing/D-Bus/Win32 crates) so cold-start + IPC round-trip stays `< 5 ms` p95. All OS transport FFI (including Windows `AllowSetForegroundWindow`) is encapsulated inside `cast-ipc`.

### 1.2 Process Topology & Isolation Guarantees
A launcher balances sub-16 ms show latency against OS permission identity and GPU/compositor crash isolation:

- **Strict Protocol Boundary:** Brain (`cast-daemon`) and GPUI UI Host (`cast-ui`) communicate exclusively via typed `UiToBrain` / `BrainToUi` messages (`cast-protocol`).
- **macOS & Windows (Unified Resident Binary):** `AeroCast.app` (`AeroCastDaemon` binary inside bundle) and `aerocast-daemon.exe` run GPUI (`NSApplication` / Win32 message loop) on the main thread and the Tokio daemon/Brain runtime on background worker threads, connected via non-blocking coalescing mailboxes (§6.3). One signed binary owns macOS TCC / Windows session identity, tray, and warm GPU context.
- **Linux (Mandatory Supervised Split Mode):** `aerocast-daemon` (headless `systemd --user` service, **zero** `libxcb`/`libxkbcommon`/Vulkan linkage) owns SQLite, clipboard monitoring, app index, IPC server, and hotkey registration. It spawns and supervises a resident `aerocast-ui` (GPUI) child connected via a **private inherited anonymous `socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0)`**:
  - In `pre_exec`, the daemon clears `FD_CLOEXEC` ONLY on the child endpoint fd (passing its fd number via `AEROCAST_UI_FD`), and closes the child fd in the parent immediately after spawn.
  - Using `SOCK_STREAM` (over our length-prefixed framing) avoids Linux's `SOCK_SEQPACKET` `sk_sndbuf`/`wmem_max` (~208 KiB) `EMSGSIZE` cap on snapshots and thumbnails, while completely isolating `UiSession` from the public CLI UDS so no third-party same-UID process can ever attach or sniff decrypted clipboard previews.
  - Both ends run decoupled async reader and writer loops with latest-`UiPatch` coalescing, bounded thumbnail queues (cap `4`), and a `5 s` write deadline that triggers supervisor kill+respawn on stall (preventing bidirectional buffer deadlocks).
  - If the Wayland compositor restarts (`wl_display` EOF) or Vulkan hits `VK_ERROR_DEVICE_LOST`, `aerocast-daemon` respawns `aerocast-ui` cleanly without losing clipboard history, SQLite WAL, or CLI responsiveness.
- **Extension Host (Always Out-of-Process + OS-Sandboxed):** `aerocast-ext-host` runs as a separate OS-sandboxed process on all 3 OSes (§8.1).

---

## 2. Workspace & Crate Dependency Architecture

```mermaid
flowchart TD
    CLI[cast-cli] --> ARGS[cast-cli-args]
    CLI --> IPC[cast-ipc]
    IPC --> PROTO[cast-protocol]
    IPC --> ARGS

    UI[cast-ui / GPUI] --> PROTO
    UI --> IPC

    DAEMON[cast-daemon] --> CORE[cast-core]
    DAEMON --> CFG[cast-config]
    DAEMON --> ARGS
    DAEMON --> PROTO
    DAEMON --> IPC
    DAEMON --> PLAT[cast-platform]
    DAEMON --> STORE[cast-storage]
    DAEMON -. "cfg(macos/windows)" .-> UI
    DAEMON -. "cfg(macos)" .-> MAC[cast-backend-macos]
    DAEMON -. "cfg(linux)" .-> WL[cast-backend-linux-wayland]
    DAEMON -. "cfg(linux)" .-> X11[cast-backend-linux-x11]
    DAEMON -. "cfg(windows)" .-> WIN[cast-backend-windows]

    EXT[cast-ext-host] --> PROTO

    CORE --> PROTO
    CORE --> CFG
    CORE --> CALC[cast-calc]
    CORE --> SCRIPT[cast-script]
    CORE --> PLAT

    CFG --> ARGS
    CFG --> PLAT
    CALC --> PLAT
    SCRIPT --> PROTO
    STORE --> PROTO
    STORE --> PLAT

    MAC --> PLAT
    WL --> PLAT
    WL --> LCOM[cast-backend-linux-common]
    X11 --> PLAT
    X11 --> LCOM
    LCOM --> PLAT
    WIN --> PLAT
```

### Crate Contracts & Purity Rules

| Crate | `unsafe` | Role & Dependency Rules |
|---|---|---|
| `cast-cli-args` | `#![forbid]` | CLI subcommands, `aerocast://` deeplink parser, `ExitCode` (`0 \| 1 \| 2`). Zero heavy deps. |
| `cast-protocol` | `#![forbid]` | Declarative UI AST (`ViewNode`, `ActionNode`, `ConfirmationDialog`, `Toast`, `Hud`), identity/generation-tagged `UiIntent`, IPC `v1` wire messages, extension JSON-RPC types. |
| `cast-platform` | `#![forbid]` | `PlatformBackend` + sub-traits (`SystemActionsBackend`, `FileSearchBackend`, `KeychainBackend`), `BackendCapabilities`, `SimInstant`, `SimWallTime`, `SimClock`, feature-gated `MockPlatformBackend`. |
| `cast-config` | `#![forbid]` | `toml` + `toml_edit` span-aware config parser, two-axis 5-profile layering, additive denylist defaults, hard numeric bounds, Levenshtein diagnostics. |
| `cast-calc` | `#![forbid]` | Pure deterministic `rust_decimal` math, unit/base/timezone/offline-currency evaluator with strict AST depth/node caps and bundled IANA TZDB (`jiff-tzdb`). Zero I/O. |
| `cast-script` | `#![forbid]` | Pure `@raycast.schemaVersion 1` header parser, argument schema validator, RFC 3986 percent-encoder, positional empty-arg preserver, `SecretString` redactor, cross-OS `ScriptLaunchSpec` builder. Zero process spawning. |
| `cast-core` | `#![forbid]` | Deterministic `LauncherState`, `SlotMap` registries, `StableCommandKey`, fuzzy+frecency ranker, view-stack/ActionPanel/Confirmation FSM, clipboard privacy/dedup/echo/lock-epoch FSM, quicklink URL/path sanitizer. |
| `cast-storage` | `#![forbid]` | Bundled SQLite (WAL + `secure_delete = ON` + `wal_checkpoint(TRUNCATE)` on delete/prune/shutdown), domain-separated BLAKE3-KDF subkeys, padded XChaCha20-Poly1305 AEAD, `key_meta` canary + `KeyState` lock zeroization, `frecency` (`v0.2.0`) + `clipboard_items` (`v0.5.0`) + `ext_local_storage` (`v0.6.0`). |
| `cast-ipc` | Thin OS FFI | Explicit handshake + length-prefixed `v1` UDS / session-scoped Windows Named Pipe server (`server` feature) & blocking `std` client (default, including Windows `GetNamedPipeServerProcessId` + `AllowSetForegroundWindow`), binary thumbnail frame tag, mutual peer auth, AeroGrid `v2` IPC client adapter. |
| `cast-ui` | Thin GPUI | `gpui` + `gpui_platform` renderer for `ViewNode`, virtualized lists, Action Panel, ConfirmationDialog, IME handling, themes, platform overlay lifecycle. Standalone binary `aerocast-ui` on Linux; embedded crate on macOS/Windows. |
| `cast-backend-*` | Audited FFI | Target-gated OS backends (`macos`, `linux-common`, `linux-wayland`, `linux-x11`, `windows`). Every `unsafe` block requires `// SAFETY:` + `catch_unwind` at FFI callbacks. |
| `cast-ext-host` | Audited Sandbox | Out-of-process OS-sandboxed QuickJS extension runner (`v0.6.0`), zero direct FS/net access (bundle delivered over stdio), length-prefixed JSON-RPC, memory/interrupt limits. |
| `cast-daemon` | Orchestrator | 2-Lane Brain actor, indexers, clipboard watcher, script supervisor, capability broker, config watcher, IPC server, AeroGrid bridge, Linux `aerocast-ui` supervisor. |
| `cast-cli` | `#![forbid]` | Thin `< 5 ms` console binary (`aerocast`) depending ONLY on `cast-cli-args` + `cast-ipc`. Zero OS FFI. |
| `xtask` | Tooling | `verify-deps`, built-in SAST, `check`, `security` (mirroring AeroGrid's mechanical gates). |

---

## 3. Core Domain Model, Invariants (`I1`–`I10`) & Algorithms (`cast-core`)

### 3.1 Owned State, `StableCommandKey` & Sealed Mutators (`LauncherState`)
Every catalog item carries a canonical, collision-free `StableCommandKey`:
- `builtin:<id>` (e.g., `builtin:clipboard-history`, `builtin:empty-trash`)
- `app:<normalized-os-app-id>` (macOS bundle ID, Linux `.desktop` ID, Windows AUMID/normalized exe key)
- `script:<canonical-rel-path>`
- `quicklink:<id>`
- `snippet:<id>`
- `aerogrid:<command-id>`
- `ext:<extension-id>:<command-id>`

`LauncherState: Clone + Send` holds all live domain state inside typed `SlotMap` arenas and closed enums:
- `entries: SlotMap<EntryId, CatalogEntry>`
- `frecency: HashMap<StableCommandKey, FrecencyRecord>` (`score: f64`, `last_used_epoch_secs: i64`)
- `overlay: OverlayState`:
  - `Hidden { last_blur_hide_at: Option<SimInstant> }`
  - `Visible { session_id: SessionId, origin_app: Option<FrontmostApp>, origin_aerogrid_window_id: Option<u64>, stack: Vec1<ViewFrame>, action_panel: Option<ActionPanelState>, confirmation: Option<ConfirmationState> }`
- `ViewFrame`: `{ frame_id: FrameId, view_gen: ViewGen, query_gen: QueryGen, view: FrameKind, selected_index: Option<usize> }`
- `ActionPanelState`: `{ filter_query: String, filtered_actions: Vec<ActionId>, selected_index: Option<usize> }`
- `ConfirmationState`: `{ confirm_gen: u64, opened_at: SimInstant, focus: ConfirmFocus, title: String, message: String, confirm_label: String, destructive: bool, pending_action: PendingConfirmedAction }` (`focus` ALWAYS initializes to `ConfirmFocus::Cancel`; `message` pins the resolved executable/scheme/host at the top and escapes Unicode BiDi overrides `U+202A..=U+202E`/`U+2066..=U+2069`, control bytes, and excessive newlines)
- `clipboard_index: VecDeque<ClipboardSearchEntry>` (bounded metadata + capped `<= 4 KiB` UTF-8 `Zeroizing<String>` searchable preview; wiped on `SessionLocked`)
- `ephemeral_clipboard: VecDeque<EphemeralEntry>` (used in any `Ephemeral` state while keychain is unavailable/locked/denied; each `EphemeralEntry` holds `Zeroizing<Vec<u8>>` plus `{ item_uid, kind, source_app_id, created_epoch_secs }`; capped at `<= 64` items AND `<= 32 MiB` total; wiped unconditionally on every `SessionLocked`)
- `paste_echo: VecDeque<PasteEchoGuard>` (bounded 8-slot queue storing `(echo_nonce: [u8; 16], expected_keyed_hash: [u8; 32], expected_seq_no: Option<u64>, expires_at: SimInstant)`)
- `lock_epoch: u64` (strictly monotonic; incremented on every `SessionLocked`)
- `session_locked: bool`

All mutations execute strictly through sealed mutators calling `debug_assert!(self.assert_invariants().is_ok())` (unconditional in L1 `proptest`).

### 3.2 Core Invariants (`I1`–`I10`)
- **`I1` Non-Empty View Stack & Modal Hierarchy:** Whenever `overlay` is `Visible`, `stack.len() >= 1` and `stack[0]` is a valid root view. Popping the final frame transitions to `Hidden`. `Esc` unwinds strictly in order: `confirmation` -> `action_panel` -> non-empty query clear -> pop frame -> `Hidden`.
- **`I2` Valid Selection Bounds Everywhere:** In every `List`/`Grid` frame AND in `ActionPanelState::filtered_actions`, `selected_index` is `None` iff the rendered item list is empty, and `Some(i)` with `i < items.len()` otherwise.
- **`I3` Deterministic Total Ordering:** Ranking for `(query, wall_now, catalog, frecency)` is strictly deterministic across all OSes; ties break canonically by `(exact_alias, exact_prefix, frecency_score, entry_kind_priority, lowercase_title, stable_key)`.
- **`I4` Zero Concealed or Locked-Session Clipboard Persistence & Locked Overlay Invariant:** `session_locked == true` strictly implies `overlay == Hidden` (reject `Show`/`Toggle`/`Open` and extension invocations while locked). Any `ClipboardCapture` marked `Concealed`, `Transient`, `AutoGenerated`, originating from a denylisted app, arriving while `session_locked == true`, or arriving when `source_app` is `None` while `config.clipboard.allow_unknown_source == false` MUST be rejected before creating any `ClipboardSearchEntry` or emitting a storage write effect. On `SessionLocked`, `cast-core` MUST transition `overlay` to `Hidden`, zeroize/drop all `ViewFrame`s, queries, `ActionPanel`, `ConfirmationState`, `Form` `SecretString`s, `clipboard_index`, and `ephemeral_clipboard`, flush/zeroize outbound UI queues, and emit `BrainToUi::SessionLockedPurge { lock_epoch }`.
- **`I5` Secret Argument Hygiene:** Any script/form input marked `Secret` (`type: "password"`) wraps `SecretString` (`ZeroizeOnDrop`, `Debug` -> `"[REDACTED]"`) and MUST NEVER be persisted to history, logged, echoed in `UiSnapshot`, or exposed via CLI/IPC. *(Note: Raycast `schemaVersion 1` mandates passing script arguments via `argv`, which OS process listings such as `/proc/<pid>/cmdline` or `ps` can observe while the script runs; AeroCast documents this upstream limitation in UI/docs and avoids leaking password values anywhere inside AeroCast's own state, logs, or storage.)*
- **`I6` Modal Isolation, Anti-Confirm-Jacking & Safe Intent Validation:**
  - When `confirmation` is `Some(_)`, ONLY confirm/cancel intents matching `confirm_gen` are accepted. Focus initializes strictly to `ConfirmFocus::Cancel` (so bare `Enter` cancels unless the user explicitly moves focus to Confirm or presses the dedicated confirm chord), and any `Confirm` intent arriving within `500 ms` (`SimInstant`) of `confirmation.opened_at` is rejected (prevents browser-triggered deeplink confirm-jacking!).
  - When `action_panel` is `Some(_)`, keyboard intents route exclusively to `action_panel`.
  - Item-targeted activations (`UiIntent::Activate`, `UiIntent::RunAction`) carry `(session_id, frame_id, target_item_id, action_id)` and validate that `session_id`/`frame_id` match AND `target_item_id` still exists in the active frame permitting `action_id` (so benign background `inline` refreshes never drop valid `Enter` presses, while index-shift wrong-command execution is impossible!). Index-relative navigation intents validate `view_gen`.
- **`I7` Bounded Memory, Pinned Sub-Quota & Quota Enforcement:** `clipboard_index.len() <= config.clipboard.max_items`, each in-RAM preview `<= 4096` UTF-8 bytes, `ephemeral_clipboard.len() <= 64` and total ephemeral bytes `<= 32 MiB`, total on-disk encrypted clipboard bytes `<= config.clipboard.max_total_mb * 1024 * 1024`, `pinned_count <= config.clipboard.max_items / 2`, `pinned_bytes <= (config.clipboard.max_total_mb * 1024 * 1024) * 3 / 4` (excess `Pin` intents rejected cleanly with a Toast so unpinned eviction headroom always holds), and `paste_echo.len() <= 8`.
- **`I8` Generation- & Lock-Epoch-Tagged Async & UI Results:** Async query results tagged with `gen < active_frame.query_gen` (or mismatched `frame_id`) MUST be discarded. Every Lane 2 decrypt/preview/thumbnail job, `UiSnapshot`, `UiPatch`, `WriteClipboard`, and binary thumbnail frame (`frame_tag = 0x02`) carries `lock_epoch: u64`; any completion or UI frame with `msg_lock_epoch != current_lock_epoch` (or `<= purged_lock_epoch` in `cast-ui`) MUST be zeroized and discarded immediately.
- **`I9` Dual Injected Deterministic Clocks:** `cast-core` reads zero OS clocks. Monotonic `SimInstant` governs `PasteEchoGuard`, `last_blur_hide_at` coalescing, debounce, script timeouts, and crash backoff; `SimWallTime` (Unix epoch seconds, clamped non-negative on backward NTP jumps) governs persisted `frecency` decay, 30-day clipboard TTL pruning, and `cast-calc` date math.
- **`I10` Paste Target Integrity:** `PasteToOriginApp` is emitted ONLY when `origin_app` was captured pre-open, is NOT AeroCast, and `BackendCapabilities::SYNTHETIC_PASTE` is supported; otherwise `cast-core` deterministically emits `CopyToClipboard + Hud("Copied — press Ctrl+V / Cmd+V")`.

### 3.3 Fuzzy + Frecency Ranking & `cast-calc`
- **Fuzzy Matcher:** Case-insensitive ASCII + Unicode-normalized subsequence DP scorer (consecutive bonus, word-boundary/camelCase/separator bonus, prefix bonus, gap penalty). Exact `[aliases]` match receives top-tier priority.
- **Frecency Decay (`SimWallTime`):**
  - `dt_secs = (wall_now.epoch_secs() - record.last_used_epoch_secs).max(0) as f64`
  - `decayed = record.score * 0.5_f64.powf(dt_secs / (7.0 * 86400.0))`
  - On execution: `record.score = decayed + 1.0`, `record.last_used_epoch_secs = wall_now.epoch_secs()`; emitted as async `CoreEffect::PersistFrecency`.
- **Inline Calculator (`cast-calc`):**
  - Uses `rust_decimal::Decimal` for base-10 exact arithmetic (`0.1 + 0.2 == 0.3`), falling back to checked `f64` only for transcendentals (`sin`/`cos`/`log`) with explicit NaN/Inf rejection.
  - Hard DoS caps: max input `256` chars, max AST depth `32`, max AST nodes `128`, bounded exponent (`|exp| <= 10_000`) guaranteeing `< 0.1 ms` p99.
  - Pure signature: `eval(input: &str, wall_now: SimWallTime, local_tz: TzId, rates: &CurrencyTable) -> Option<CalcResult>` using bundled IANA TZ data (`jiff-tzdb`).

### 3.4 Clipboard Privacy, Deduplication & Nonce-Tagged Echo FSM
1. OS backend emits `PlatformEvent::ClipboardChanged { capture, source_app, echo_nonce, seq_no, monotonic_now, wall_now }`.
2. **Gate 1 (Lock / Sensitivity / Denylist):** Drop immediately if `session_locked`, `capture.sensitivity != Normal`, or `source_app` matches normalized case-insensitive `excluded_apps`. On Wayland where `source_app` is `None`: if `config.clipboard.allow_unknown_source == false`, drop and emit a one-time diagnostic toast; otherwise rely on MIME/hint filtering (`x-kde-passwordManagerHint=secret`) and report status in `doctor`.
3. **Gate 2 (Multi-Slot Echo Guard — Race- & Normalization-Proof):** Every AeroCast `write_clipboard` attaches a private custom clipboard format/MIME marker `io.aerocast.self-echo` carrying a 128-bit CSPRNG `echo_nonce` armed in `paste_echo` (TTL `2000 ms` on `SimInstant`) *before* dispatching the write. Gate 2 prunes expired guards and matches if `echo_nonce` matches OR `seq_no` matches `expected_seq_no` OR `capture.keyed_hash == expected_keyed_hash` (survives OS `\n -> \r\n` and PNG/TIFF normalization AND works identically on Wayland/X11 where no global sequence number exists).
4. **Gate 3 (Size Cap):** Reject payloads exceeding `max-item-mb`.
5. **Deduplicate & Persist:** Compare `keyed_hash` (`blake3::keyed_hash(&active_dedup_key, payload)`, using the persistent `dedup_key` when `Unlocked` or a per-session CSPRNG ephemeral key when in `Ephemeral` mode) against `clipboard_index`; bump recency (preserving `pinned`) or insert new entry with truncated `<= 4 KiB` UTF-8 preview; evict oldest unpinned entries beyond `max-items` / `max-total-mb`; emit `CoreEffect::PersistClipboard` (or retain in bounded `<= 64`-item ephemeral RAM ring if in `Ephemeral` mode).

### 3.5 Raycast Script Commands `schemaVersion 1` (`cast-script`)
- Scans first `64 KiB` / `64` lines for comment prefixes (`#`, `//`, `--`, `::`, `REM `) containing `@raycast.<key> <value>`.
- Full `schemaVersion 1` support:
  - Required: `schemaVersion` (`1`), `title`, `mode` (`fullOutput | compact | silent | inline`).
  - Optional: `packageName`, `icon`, `iconDark`, `description`, `author`, `authorURL`, `needsConfirmation` (rejected at parse time if combined with `mode = inline`!), `currentDirectoryPath` (defaults to script's parent directory, expands `~`), `refreshTime` (`inline` mode only: `<N><s|m|h|d>`, `10s` floor, max 10 active auto-refreshing scripts, arguments forbidden on `inline`, scheduled ONLY while overlay is visible or on-show if stale so idle CPU stays `< 0.1%`).
  - Arguments `argument1`..`argument3`: `type` (`text` | `password` | `dropdown` with `data: [{title, value}]`), `placeholder`, `optional`, `percentEncoded` (strict RFC 3986 encoding).
  - **Positional Preservation:** Empty optional `argument1` passes `""` when `argument2` is supplied so `$2` never shifts to `$1`.
  - **Mode Output & Exit Codes:** `fullOutput` streams stdout/stderr in `Detail` + exit banner; `compact` shows last non-empty stdout line in Toast (error Toast on non-zero exit); `silent` shows HUD on success / error Toast on failure; `inline` updates Root Search subtitle/accessory.
- **Cross-Platform Execution (Zero Shell Interpolation):**
  - Unix (macOS/Linux): requires executable bit (`0o111`) and launches directly via `Command::new(&script_path).args(&argv)`.
  - Windows: discovers `.ps1`, `.py`, `.js`, `.ts`, `.sh`, `.bat`, `.cmd` in `[scripts] directories` and dispatches via safe explicit interpreters:
    - `.ps1` -> `pwsh.exe` (fallback `powershell.exe`) with `-NoProfile -ExecutionPolicy Bypass -File <path> <args...>` (scoped strictly to user-configured `[scripts] directories` so Windows' default `Restricted` policy does not break user scripts).
    - `.py` -> `py.exe` / `python.exe <path> <args...>`.
    - `.js` / `.ts` -> `bun.exe` (fallback `node.exe` / `deno.exe`) `<path> <args...>`.
    - `.sh` -> parses shebang basename strictly against an allowlist (`sh`, `bash`, `zsh`, `dash`, `fish`, `python`, `python3`, `node`, `bun`, `deno`, `ruby`, `perl`) resolved via trusted `PATH` (never executes arbitrary/UNC shebang paths!).
    - `.bat` / `.cmd` -> requires explicit `[scripts] allow-windows-batch = true` opt-in and enforces a strict safe-argument filter rejecting `\r`, `\n`, `\0`, `"`, `(`, `)`, `&`, `|`, `<`, `>`, `^`, `%`, `!`.

---

## 4. Configuration Schema & 5-Profile Layering (`cast-config`)

Configuration lives at `~/.aerocast.toml` (override via `AEROCAST_CONFIG` or `--config`).

### 4.1 Two-Axis Layering & 5 Runnable OS Profiles
Every config parse synthesizes and validates all **5 runnable OS profiles**:
1. `macos`
2. `linux/wayland-layershell` (KDE Plasma 6, Sway, Hyprland, Niri, COSMIC)
3. `linux/wayland-gnome` (GNOME 46–51)
4. `linux/x11`
5. `windows`

**Strict Two-Axis Resolution (Prevents Defaults Clobbering User Overrides):**
1. **Layer A (Embedded Defaults):** Resolve `default-config.toml` for the active profile (`top-level` -> `[os.<family>]` -> `[os.linux.<session>]` -> `[os.linux.wayland.<compositor>]`).
2. **Layer B (User `~/.aerocast.toml`):** Resolve the user file in the same specificity order (`top-level` -> `[os.<family>]` -> `[os.linux.<session>]` -> `[os.linux.wayland.<compositor>]`) and overlay onto Layer A.
3. **Additive Denylist & Map Merge Semantics:** `clipboard.excluded-apps` is **additive** over the active profile's built-in password-manager defaults whenever `clipboard.use-default-excluded-apps = true` (default). Users can append custom apps without accidentally wiping the 6 default password managers, or explicitly allow an entry via `clipboard.allow-apps = [...]`. All app IDs are normalized lowercase before matching. Map tables (`[aliases]`, `[hotkeys]`) merge key-by-key from Layer A -> Layer B; setting a key to `""` explicitly unbinds an embedded default.
4. **Hard Numeric Bounds (Validated by `cast-config`):** `clipboard.max-items` in `1..=10_000`, `clipboard.max-item-mb` in `1..=50`, `clipboard.max-total-mb` in `10..=1024`, `search.max-results` in `5..=200`.

### 4.2 Canonical Config Schema
```toml
config-version = 1

[general]
hotkey = "alt-space"
theme = "system" # "system" | "dark" | "light" | "<theme-name>"
show-tray-icon = true
start-at-login = true
dismiss-on-blur = true
clear-query-after-hide-secs = 30

[search]
max-results = 50
show-calculator = true
currency-refresh = "off" # "off" | "manual" | "daily" (live refresh lands in v0.5.0)
excluded-apps = []
fallback-commands = ["quicklink:web-search"]

[security]
allowed-url-schemes = ["https", "http", "mailto"]

[ipc]
allow-cli-clipboard = false # default-deny same-UID CLI clipboard dump

[clipboard]
enabled = true
max-items = 1000
max-item-mb = 10
max-total-mb = 250
retention-days = 30
default-action = "paste" # "paste" | "copy"
allow-unknown-source = true # Wayland-only policy when compositor omits source_app
use-default-excluded-apps = true
excluded-apps = []
allow-apps = []

[scripts]
directories = ["~/.config/aerocast/scripts"]
default-timeout-secs = 30
allow-windows-batch = false

[snippets]
file = "~/.config/aerocast/snippets.toml"

[aerogrid]
enabled = "auto" # "auto" | "always" | "off"
# socket-path = "" # optional override; auto-discovered by default

[aliases]
"builtin:clipboard-history" = "cb"
"aerogrid:switch-window" = "w"

[hotkeys]
"builtin:clipboard-history" = "mod-shift-v"

[[quicklinks]]
id = "web-search"
name = "Web Search"
url = "https://duckduckgo.com/?q={argument name=\"query\"}"
alias = "ddg"

[[quicklinks]]
id = "github-repo"
name = "GitHub Repo"
url = "https://github.com/{argument name=\"owner\"}/{argument name=\"repo\"}"
alias = "gh"

# Local path quicklinks use `path` (mutually exclusive with `url`):
# [[quicklinks]]
# id = "projects"
# name = "Open Project"
# path = "~/dev/{argument name=\"project\"}"

[os.macos.clipboard]
excluded-apps = [
  "com.1password.1password",
  "com.agilebits.onepassword7",
  "com.bitwarden.desktop",
  "org.keepassxc.keepassxc",
  "com.apple.passwords",
  "me.proton.pass.electron",
  "com.dashlane.dashlane",
]

[os.linux.clipboard]
excluded-apps = [
  "1password",
  "com.onepassword.onepassword",
  "bitwarden",
  "com.bitwarden.desktop",
  "org.keepassxc.keepassxc",
  "keepassxc",
  "proton-pass",
  "me.proton.pass",
  "dashlane",
]

[os.windows.clipboard]
excluded-apps = [
  "1password.exe",
  "bitwarden.exe",
  "keepassxc.exe",
  "proton pass.exe",
  "dashlane.exe",
]

[os.linux.wayland.overlay]
layer-shell = "auto" # "auto" | "on" | "off"

[os.linux.wayland.gnome.overlay]
layer-shell = "off"
```

### 4.3 Hot-Reload & Non-Fail-Fast Diagnostics
- `notify` watches the parent directory of `~/.aerocast.toml` (handling atomic editor rename saves).
- Diagnostics collect **all** invalid keys, type errors, out-of-range numbers, and Levenshtein suggestions with `file:line:col` spans (`toml_edit`).
- Invalid edits retain the last known-good config and surface a Toast + `aerocast doctor` diagnostic.
- On Wayland using `GlobalShortcuts`, if a hot-reloaded `[hotkeys]` table adds or changes bindings that differ from the portal's bound shortcuts, AeroCast emits a non-blocking Toast prompting the user to run `"Configure Wayland Hotkeys"` rather than silently ignoring the edit or auto-popping OS dialogs.

---

## 5. CLI, Untrusted Deeplinks & Hardened IPC (`cast-cli-args`, `cast-ipc`, `cast-cli`)

### 5.1 CLI Surface, Untrusted Deeplinks & Quicklink Sanitization
- Commands:
  - `aerocast toggle | show | hide`
  - `aerocast open -- <aerocast://...>` (OS URL handler registrations MUST pass `--` to prevent flag injection!)
  - `aerocast run <stable-key> [--arg <val>...]`
  - `aerocast clipboard list [--json] [--limit N] | copy <id> | paste <id> | clear [--include-pinned]`
  - `aerocast security reset-key` (requests daemon-controlled overlay `ConfirmationState` — NEVER trusts a client-side TTY flag over IPC; rejects while `session_locked`. For headless/daemon-stopped recovery, run `aerocast-daemon --reset-key-offline` while the daemon is stopped, acquiring the exclusive single-instance lock before executing the exact same atomic rotation sequence)
  - `aerocast script list [--json] | run <id>`
  - `aerocast install-bridge gnome`
  - `aerocast reload-config`
  - `aerocast status [--json]`
  - `aerocast doctor`
- Exit codes: `0` = ok, `1` = false / empty / cancelled, `2` = error.
- **Fail-Closed Untrusted `aerocast://` Deeplinks:** Because browsers and chat apps can trigger OS URL handlers without user intent, `aerocast open` may ONLY open the overlay to a view or prefill search/form arguments. **Every** execution intent originating from a deeplink (scripts, quicklinks, snippets, AeroGrid commands, system commands, extensions) MUST open `ConfirmationState` (default focus **Cancel**, `>= 500 ms` dwell guard, resolved scheme/host/executable pinned at top with BiDi overrides and control bytes escaped) inside the overlay rather than executing silently.
- **Quicklink URL & Local Path Sanitization (2-Stage Validation):**
  - **URL Quicklinks:** Allowed schemes strictly match `[security] allowed-url-schemes` (`https`, `http`, `mailto` by default). Placeholders are forbidden in the URL scheme or authority/host. Query-position placeholders are RFC 3986 percent-encoded; path-position placeholders (`{argument name="repo"}` or explicit `{argument name="path" encoding="path-segments"}`) encode individual path segments while rejecting `..`, `?`, `#`, `\`, and NUL.
  - **Local Path Quicklinks (Stage 1 — Static Base Template):** Allows Unix absolute `/...`, `~/...`, and Windows `C:\...`; rejects `..` traversal, ASCII control chars (`0x00..=0x1F`, `0x7F`), UNC/device prefixes (`\\`, `//`, `\??\`, `\\?\`, `\\.\`), drive-relative paths (`C:foo`), and NTFS Alternate Data Stream colons outside Windows drive-letter index `1`.
  - **Local Path Quicklinks (Stage 2 — Substituted Placeholder Values):** Rejects leading `/` or `\`, drive prefixes (`C:`), `..` segments, `:`, ASCII control chars, and Windows reserved device names (`CON`, `NUL`, `AUX`, `PRN`, `COM1..9`, `LPT1..9`); **every** local-path quicklink containing dynamic placeholders requires `ConfirmationState`.

### 5.2 Transport, Socket Paths, Framing & Mutual Auth
Ports AeroGrid's audited IPC transport rules:
- **macOS Socket Path:** `~/.local/state/aerocast/s.sock` (via `getpwuid_r`, immune to `/usr/libexec/dirhelper` 72-hour `$TMPDIR` cleanup). If `path.len() > 103` bytes (`sockaddr_un.sun_path` limit), fall back deterministically to `confstr(_CS_DARWIN_USER_CACHE_DIR)` + `/aerocast/s.sock`. Create `0700` dir + `flock` lockfile; set socket permissions via `fchmodat(..., AT_SYMLINK_NOFOLLOW)` (never `fchmod()` on a macOS socket, which returns `EINVAL`).
- **Linux Socket Path:** `$XDG_RUNTIME_DIR/aerocast/s.sock` -> fallback `/run/user/<euid>/aerocast/s.sock` -> fallback `${XDG_STATE_HOME:-~/.local/state}/aerocast/s.sock` (`0700` dir + `flock`).
- **Windows Named Pipe:** `\\.\pipe\aerocast-<user-sid>-s<session-id>` (session-scoped to prevent local/RDP session collisions) created with `PIPE_REJECT_REMOTE_CLIENTS` and owner-only SDDL DACL. `AEROCAST_SOCKET` strictly validated to start with `\\.\pipe\`. Clients connect with `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` and verify server owner SID via `GetSecurityInfo`. Never pass `first_pipe_instance(true)` on pool instances `#1..N`. Server verifies `GetNamedPipeClientSessionId == self_session` and `client_il >= Medium`; impersonates strictly *after* reading the 4-byte connection handshake inside a non-`async` `!Send` `RevertGuard` aborting if `RevertToSelf` fails.
- **Windows Foreground Handoff (Inside `cast-ipc`):** `cast-ipc`'s audited Windows client module calls `GetNamedPipeServerProcessId` + `AllowSetForegroundWindow(daemon_pid)` automatically before transmitting `Show`/`Toggle`/`Open`, keeping `cast-cli` strictly `#![forbid(unsafe_code)]` with zero OS FFI deps.
- **Unambiguous Wire Framing (`v1`) & DoS Limits:**
  1. Connection handshake: client sends `[version: u32 LE = 1]` (4 bytes); server replies `[status: u32 LE]` after mutual peer auth.
  2. Subsequent frames: `[len: u32 LE][frame_tag: u8][payload: len - 1 bytes]`. **Reject `len < 1 || len > max_frame` BEFORE allocation** (prevents `len == 0` underflow and OOM!).
     - `frame_tag = 0x01`: UTF-8 JSON control/snapshot frame (cap `64 KiB` on CLI socket; `2 MiB` on private `UiSession` `socketpair`).
     - `frame_tag = 0x02`: Binary image thumbnail frame (`[lock_epoch: u64 LE][pixel_format: u8 (0x01=PNG, 0x02=RGBA8)][image_id: u64 LE][w: u32 LE][h: u32 LE][bytes]`, require `len >= 27` (non-empty bytes), `w, h <= 512`, exact `bytes.len() == w * h * 4` for `RGBA8`, cap `4 MiB`, permitted ONLY on private `UiSession` `socketpair`).
     - `frame_tag = 0x03`: Binary clipboard transfer frame (`[lock_epoch: u64 LE][echo_nonce: 16B][then_hide: u8][mime_len: u16 LE][mime_utf8][payload_bytes]`, cap `config.clipboard.max-item-mb` up to `50 MiB`, or sealed `memfd` via `SCM_RIGHTS`, permitted ONLY on private Linux `UiSession` `socketpair` for stock GNOME `WriteClipboard`).
  3. **Timeouts & Connection Caps:** `5 s` read/write timeouts on unary CLI RPC connections; streaming commands (`aerocast script run <id>`) stream output chunks + `2 s` heartbeats bounded by the script's configured timeout rather than the unary `5 s` limit; hard concurrency caps of `64` active CLI RPC connections and `128` subscriber streams.
- **Subscriber Fan-Out:** Per-subscriber `Arc<Mutex<RingBuf<ServerEvent, 256>>> + Notify` (drop-oldest; never `tokio::mpsc` for drop-oldest).
- **Clipboard & Destructive CLI Hardening:** `aerocast clipboard list|copy|paste` is **disabled by default** (`[ipc] allow-cli-clipboard = false`). IPC-triggered `aerocast clipboard clear` and `aerocast security reset-key` are rejected while `session_locked == true` and ALWAYS require daemon-controlled overlay `ConfirmationState` (`Cancel` default + `500 ms` dwell) — never trusting a client-side TTY confirmation flag over IPC!

---

## 6. Declarative UI Protocol, GPUI Lifecycle & Concurrency (`cast-protocol`, `cast-ui`, `cast-daemon`)

### 6.1 Declarative UI Tree (`cast-protocol::ViewNode`)
- `ViewNode::List { frame_id, view_gen, search_placeholder, query, is_loading, sections, detail_pane, empty_state }`
- `ViewNode::Grid { frame_id, view_gen, columns, aspect_ratio, sections, ... }`
- `ViewNode::Detail { frame_id, view_gen, markdown, metadata, is_loading }`
- `ViewNode::Form { frame_id, view_gen, fields, submit_label, validation_errors }`
- Plus optional overlays: `ActionPanelModel` and `ConfirmationDialogModel { confirm_gen, .. }`.
- Every interactive item carries a stable `item_id: ItemId`; `UiIntent::Activate` / `UiIntent::RunAction` echo `(session_id, frame_id, item_id, action_id)` (`I6`).

### 6.2 GPUI Window Lifecycle Contract (Verified by `v0.1.0` Spike)
`v0.1.0` includes a mandatory pre-`v0.2.0` GPUI spike pinning `gpui`/`gpui_platform` (or minimal upstream PR/patchset), measuring warm-hidden private dirty memory, deciding Linux `aerocast-ui` X11 linking (`dlopen` vs split Wayland/X11 UI binaries), and verifying all four platform lifecycles:

1. **macOS (`NSPanel` Warm Resident):**
   - `NSApplicationActivationPolicyAccessory` (no Dock icon, preserves active app's menu bar).
   - `NSPanel` subclass with `NSWindowStyleMaskNonactivatingPanel`, `canBecomeKeyWindow = true`, `hidesOnDeactivate = false`, `NSFloatingWindowLevel`, and `NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary`.
   - On `Show { anchor_monitor }`: updates window frame + DPI (`backingScaleFactor` resync) before `orderFrontRegardless` + `makeKeyWindow`. On `Hide`: calls `orderOut:`.
   - `dismiss-on-blur` binds strictly to `NSWindowDelegate::windowDidResignKey:`.
2. **Linux Wayland (`zwlr_layer_shell_v1` + GNOME `xdg_toplevel`):**
   - Keeps GPUI `App`, Vulkan device, shader pipelines, and font atlas warm in `aerocast-ui`.
   - Never leaves a `LayerShell` surface mapped while hidden with `KeyboardInteractivity::Exclusive`.
   - Each `Show { anchor_monitor }` creates a fresh `WindowKind::LayerShell(LayerShellOptions { namespace: "aerocast", layer: Layer::Overlay, keyboard_interactivity: KeyboardInteractivity::Exclusive, output: target_output, .. })` on the warm Vulkan context, and `Hide` destroys the layer surface.
   - On **GNOME Shell**: opens a borderless `xdg_toplevel` and invokes `xdg_activation_v1.activate(activation_token)` (plumbed from `GlobalShortcuts::Activated` or `XDG_ACTIVATION_TOKEN`). Optional GNOME Shell bridge supplies cursor-monitor centering. For **UI-assisted clipboard writes on stock GNOME without the bridge**, `cast-daemon` sends `frame_tag = 0x03` (`WriteClipboard`, supporting payloads up to `max-item-mb` / `50 MiB` or `memfd` via `SCM_RIGHTS`) over the private `socketpair` and awaits `WriteClipboardResult`: if `xdg_toplevel` is hidden/unfocused, `aerocast-ui` returns `Err(ClipboardWriteRequiresFocus)` rather than silently succeeding; when visible, `aerocast-ui` invokes `wl_data_device.set_selection(source, serial)` using its retained input `serial`, waits for a `wl_display.sync` round-trip so Mutter commits the selection, and only then unmaps/destroys `xdg_toplevel` (keeping `wl_data_source` alive on its persistent `wl_display` connection; revoked and zeroized on `SessionLockedPurge`).
3. **Linux X11 (`v0.3.0`):**
   - Warm-hidden borderless X11 window configured with EWMH `_NET_WM_WINDOW_TYPE_DIALOG`, `_NET_WM_STATE_ABOVE | _NET_WM_STATE_SKIP_TASKBAR | _NET_WM_STATE_SKIP_PAGER` (ensuring AeroGrid and other WMs float it automatically instead of tiling!).
   - On `Show { anchor_monitor }`: moves/centers on target monitor (`ConfigureWindow`), maps, and raises/focuses via `_NET_ACTIVE_WINDOW`; on `Hide`: unmaps cleanly.
4. **Windows (`WS_EX_TOOLWINDOW | WS_EX_TOPMOST` Warm Resident):**
   - Borderless `PerMonitorV2` DirectX GPUI window hidden via `SW_HIDE`, revealed via `SetWindowPos` (resyncing monitor + DPI scale inside GPUI's `Win32Window` state) + `SW_SHOW` + `SetForegroundWindow`.
5. **Blur-Toggle Bounce Guard & Lock-Epoch UI Purge:** `OverlayState::Hidden { last_blur_hide_at }` ignores tray-originated `Toggle` within `200 ms` of a blur-triggered hide (`SimInstant`). `cast-ui` / `aerocast-ui` tracks `purged_lock_epoch: u64`: on receiving `BrainToUi::SessionLockedPurge { lock_epoch }`, it sets `purged_lock_epoch = purged_lock_epoch.max(lock_epoch)`, immediately hides/destroys the overlay, zeroizes its cached `ViewNode` and input buffer, revokes/zeroizes any held Wayland `wl_data_source` selection buffer, evicts all decoded thumbnails and GPUI `RenderImage` buffers, and zeroizes+drops any subsequent snapshot, `frame_tag = 0x02`/`0x03` frame, or async decode completion with `msg_lock_epoch <= purged_lock_epoch`.
6. **IME & Virtualization:** Uses GPUI `uniform_list` for O(1) rendering up to 10k items; suppresses `Enter`/`Esc`/shortcut chords while GPUI's `InputHandler` has active IME pre-edit text.

### 6.3 2-Lane Brain & Deadlock-Free Threading Model
- **Lane 1 (Interactive Brain — `< 2 ms` p99):** Pure in-memory `LauncherState` updates + `CoreEffect` dispatch. Zero disk `fsync`, zero OS RPCs, zero subprocess waits.
- **Lane 2 (Background Tokio Workers):** App/file indexing, encrypted SQLite I/O (tagged with `lock_epoch`), off-thread thumbnail decoding (`Arc<RgbaBuffer>` in unified mode; PNG/binary frame over `socketpair` in Linux split mode), script execution, AeroGrid IPC, and extension host JSON-RPC.
- **Anti-Deadlock & Anti-Reentrancy Mandate:**
  - **Unified macOS/Windows:** GPUI main thread NEVER calls `blocking_send` or acquires mutexes held across `.await`. `UiToBrain` uses non-blocking `try_send` (coalescing rapid `QueryChanged`); `BrainToUi` uses an atomic latest-snapshot mailbox (explicitly overwritten with `SessionLockedPurge` on lock!) + non-blocking main-thread wakeup (`dispatch_async_f` / `PostMessageW`). OS callbacks enqueue events asynchronously and NEVER synchronously borrow GPUI `App`/`Window`.
  - **Linux Split Mode:** Both ends of the `SOCK_STREAM` `socketpair` run decoupled async reader and writer tasks with latest-`UiPatch` coalescing, bounded thumbnail queues, and `5 s` write deadlines triggering supervisor restart on UI stall.

### 6.4 Linux Split-Mode UI Supervisor
If `aerocast-ui` exits or stalls (`wl_display` EOF, Vulkan `VK_ERROR_DEVICE_LOST`, or `5 s` write deadline), `aerocast-daemon` kills the stalled child, creates a fresh private `socketpair`, respawns `aerocast-ui` with bounded exponential backoff (`200 ms` -> `5 s`, circuit breaker after 5 crashes in 30 s surfacing `aerocast doctor` alert), and resyncs `ViewNode`. Clipboard history and SQLite WAL stay uninterrupted.

---

## 7. Platform Backend Specifications (`cast-backend-*`)

### 7.1 `PlatformBackend` Trait Family (`cast-platform`)
Split into capability-gated traits (`BackendCapabilities` bitflags: `GLOBAL_HOTKEYS`, `CLIPBOARD_WATCH`, `CLIPBOARD_SOURCE_APP`, `SYNTHETIC_PASTE`, `LAYER_SHELL`, `DARK_MODE_TOGGLE`, `AUDIO_SWITCH`, `FILE_SEARCH`):
- **Core `PlatformBackend`:** `register_hotkeys`, `discover_apps` + watch stream, `launch_app`, `open_url_or_path` (receives pre-validated URLs/paths), `frontmost_app() -> Option<FrontmostApp>` (`pid`, `process_start_time`, normalized `app_id`, optional native window handle), `start_clipboard_watch`, `read_current_clipboard() -> Result<Option<ClipboardCapture>, ClipboardReadError>` (evaluates full `I4` concealed markers + active/deactivate-tracked denylist before returning bytes; delegates to UI-assisted focused read on stock GNOME without the bridge), `write_clipboard(payload, echo_nonce: [u8; 16]) -> Result<Option<u64>, ClipboardWriteError>`, `paste_to_origin_app(expected: &FrontmostApp, echo_nonce: [u8; 16]) -> PasteOutcome`, `is_session_locked()` + `PlatformEvent::SessionLocked`/`SessionUnlocked`.
- **`KeychainBackend`:** `get_master_key() -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError>` (`Locked | Unavailable | AccessDenied | Io`) and `store_master_key(&Zeroizing<[u8; 32]>)`. Never collapses `Locked` into `NotFound`.
- **`FileSearchBackend` (`v0.5.0`):** `search_files(query, limit, cancel_token)` (macOS `mdfind`, Linux Baloo/Tracker/`fd`, Windows Search).
- **`SystemActionsBackend` (`v0.5.0`):** `lock_screen`, `sleep`, `empty_trash`, `toggle_dark_mode`, `list_audio_devices` / `set_default_audio_device` / `set_volume`, `list_processes` / `signal_process(pid, start_time, signal)` (verifying `start_time` to prevent PID-reuse kills).

### 7.2 macOS Backend (`cast-backend-macos` — `v0.2.0`)
- **Hotkeys:** Carbon `RegisterEventHotKey` (linked via `Carbon`, never `HIToolbox` directly; zero Accessibility/Input Monitoring required for launcher trigger).
- **App Discovery:** `/Applications`, `/System/Applications`, `/System/Applications/Utilities`, `~/Applications` via `NSWorkspace`/`Info.plist` + `FSEvents` (`notify`).
- **Clipboard & Privacy (Deactivate-Attributed Polling):**
  - Subscribes to `NSWorkspaceDidDeactivateApplicationNotification` and polls `NSPasteboard::generalPasteboard().changeCount()` immediately, attributing any delta to the **deactivating** app (`userInfo[NSWorkspaceApplicationKey]`).
  - Tracks `last_observed_app`: whenever a `changeCount` delta is observed across an app transition (including on `NSWorkspaceDidActivateApplicationNotification`, overlay show, or on-demand `read_current_clipboard()`), checks **both** `previous_app` and `current_app` against `[os.macos.clipboard] excluded-apps` and drops if either matches (closing the 1Password -> `Cmd+Tab` misattribution window). Once activation settles with no `changeCount` delta, updates `previous_app = current_app` so subsequent copies in normal apps are not falsely dropped.
  - Background idle poll runs conservatively (`2.5 s`, paused on lock/sleep); inspects `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`, `org.nspasteboard.AutoGeneratedType`, `com.agilebits.onepassword`, and `io.aerocast.self-echo` before reading data.
- **Session Lock:** Subscribes to `NSDistributedNotificationCenter` (`com.apple.screenIsLocked` / `com.apple.screenIsUnlocked`), `NSWorkspaceWillSleepNotification` (lid close/sleep), `NSWorkspaceScreensDidSleepNotification`, and `NSWorkspaceSessionDidResignActiveNotification` (Fast User Switching) -> immediately triggers `SessionLocked` key & RAM zeroization (§9.1).
- **Paste Injection:** Verifies `origin_app` PID/start-time, checks `IsSecureEventInputEnabled()` (falling back to `FallbackCopiedOnly` if active), arms `PasteEchoGuard` with `echo_nonce` before `write_clipboard`, hides panel (`orderOut:`) and waits up to `100 ms` for `origin_app` to regain frontmost status + up to `150 ms` for held `Mod` keys (`CGEventSourceFlagsState`) to release, resolves `'v'` dynamically via the active keyboard layout (`UCKeyTranslate` / `TISCopyCurrentKeyboardInputSource`, never hardcoding `kVK_ANSI_V` which breaks Dvorak/Colemak!), and sends synthetic `Cmd+V` via `CGEvent` when Accessibility is granted; degrades cleanly to `FallbackCopiedOnly` otherwise.
- **Keychain:** `SecItemCopyMatching`/`SecItemAdd` scoped to `io.aerocast.clipboard-key` with `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` (prevents iCloud Keychain sync and locked-device reads).
- **Hard Bans (from AeroGrid):** Zero `kCGWindowName`/`kCGWindowOwnerName` reads via `CGWindowListCopyWindowInfo`, zero `ScreenCaptureKit` or direct `HIToolbox` linkage, zero ObjC/AX in POSIX signal handlers (GCD signal sources only), strictly inside-out `codesign`.

### 7.3 Linux Backends (`cast-backend-linux-wayland` & `cast-backend-linux-x11` — `v0.3.0`)
- **Strict Linking Boundary:**
  - `aerocast-daemon` and `aerocast` (CLI) MUST have **zero** dynamic `libxcb` or `libxkbcommon` links (`x11rb::rust_connection::RustConnection` + `xkeysym` in `cast-backend-linux-x11`, verified by `readelf -d` in CI).
  - `aerocast-ui` (separate binary) links `gpui_platform`; the `v0.1.0` spike decides whether GPUI's X11 backend uses `dlopen` (single Linux binary) or whether Linux packaging ships split `aerocast-ui-wayland` (zero `libxcb`) and `aerocast-ui-x11` binaries.
- **Wayland Global Hotkeys (Portal Lifecycle):**
  - Uses `org.freedesktop.portal.GlobalShortcuts` over `zbus` with installed `.desktop` file + `systemd --user` `AppId`.
  - On startup: `CreateSession` + `ListShortcuts` ONLY (zero modal spam on boot or hot-reload).
  - Calls `BindShortcuts` ONLY on explicit user command (`"Configure Wayland Hotkeys"` / first-run wizard); passes `activation_token` from `GlobalShortcuts::Activated` into `BrainToUi::Show`.
  - Universal fallback on wlroots/Niri compositors without portal support: bind compositor shortcut to `aerocast toggle` (`< 5 ms` CLI IPC, forwarding `XDG_ACTIVATION_TOKEN`).
- **GNOME Wayland Bridge (`bridges/gnome-shell/` — Private UDS + Mutual Peer Verification):**
  - Because stock GNOME Mutter omits both `zwlr_layer_shell_v1` and `ext-data-control-v1`/`zwlr_data_control_manager_v1`, AeroCast ships an optional EGO-compliant GNOME Shell extension (`aerocast install-bridge gnome`):
    - `"session-modes": ["user"]` only (NEVER `"unlock-dialog"`), synchronous `disable()`, GNOME 51 `global.stage.context.get_backend()`.
    - **Private UDS Transport (Prevents Session D-Bus `BecomeMonitor` Eavesdropping):** Connects to `$XDG_RUNTIME_DIR/aerocast/bridge.sock` (`0600`) rather than transmitting clipboard payloads over session D-Bus. `aerocast-daemon` resolves `gnome-shell`'s PID strictly via D-Bus `org.freedesktop.DBus.GetConnectionUnixProcessID("org.gnome.Shell")` before matching `SO_PEERCRED`. Symmetrically, the GNOME Shell extension verifies the server peer via `SO_PEERCRED` against the active `aerocast.service` systemd user unit `MainPID` (`org.freedesktop.systemd1`) — or, when not running under systemd, against the pinned daemon binary path+inode recorded by `aerocast install-bridge gnome` (emitting a `doctor` warning when non-systemd).
    - Uses non-blocking async `Gio.Cancellable` I/O cancelled synchronously in `disable()` (and `aerocast-daemon` treats GNOME lock-triggered `disable()` disconnects cleanly). Reads `Meta.Selection.transfer_async` strictly with a streaming byte cap (`<= max-item-mb`) and transfer timeout (`3 s`) so huge/stalled copies can never OOM-kill or wedge `gnome-shell`.
    - Observes `Meta.Selection::owner-changed` + focused `Meta.Window` `wm_class`/app-id, filters concealed & denylisted apps *before* sending over the private UDS, provides cursor-monitor centering, and gates opt-in `PasteAssist` on: (1) verified daemon peer identity, (2) AeroCast's `xdg_toplevel` relinquished focus within `< 300 ms`, (3) newly focused `Meta.Window` matches expected `origin_app` (`I10`) and is not denylisted, (4) held modifiers released, and (5) keysym injection via `Clutter.KEY_v` (degrading to `FallbackCopiedOnly` otherwise).
  - Without the bridge on stock GNOME: launcher, calculator, quicklinks, scripts, copy (`frame_tag = 0x03` UI-assisted `WriteClipboard`), and AeroGrid commands work via `xdg_toplevel` + `xdg_activation_v1`; `BackendCapabilities::CLIPBOARD_WATCH = false`, and `aerocast doctor` provides bridge setup instructions.
- **KDE Plasma 6 & wlroots Wayland Clipboard and `frontmost_app()`:**
  - Uses `ext-data-control-v1` (fallback `zwlr_data_control_manager_v1`), inspecting `x-kde-passwordManagerHint=secret`, `application/x-nspasteboard-concealed`, and `io.aerocast.self-echo`. Revokes and zeroizes held selection offer buffers on `SessionLocked`.
  - **Active-Window Attribution (`frontmost_app()`):**
    - On **KDE Plasma 6 / KWin**: binds `org_kde_plasma_window_management` via a dedicated daemon `.desktop` entry (`NoDisplay=true`, exact `Exec=<resolved_path>/aerocast-daemon`, `X-KDE-Wayland-Interfaces=org_kde_plasma_window_management`) generated by Homebrew/systemd installers (validated for multi-client binding alongside `plasmashell` during the `v0.1.0` spike). Explicitly documents that AppImage's randomized `/tmp/.mount_*` path cannot match a static `Exec=` in KWin (AppImage users on KDE require native/Homebrew install for `CLIPBOARD_SOURCE_APP` or future KWin script support) and emits an actionable `aerocast doctor` warning whenever KWin refuses the global.
    - On **wlroots / Sway / Hyprland / Niri / COSMIC**: binds `zwlr_foreign_toplevel_management_v1` (with AeroGrid IPC as secondary source).
    - Whenever `CLIPBOARD_SOURCE_APP == false` on a compositor, `aerocast doctor` emits an explicit warning that app-ID denylisting is inactive (relying solely on concealed MIME hints unless `allow-unknown-source = false`).
  - Default paste outcome on KDE/wlroots Wayland is `FallbackCopiedOnly` + HUD `"Copied — press Ctrl+V"`.
- **Linux X11 Backend (`cast-backend-linux-x11` — Pure-Rust `x11rb`):**
  - **Hotkeys:** `XGrabKey` via `x11rb` resolving `NumLock`/`ScrollLock` modifier masks dynamically via XKB / `GetModifierMapping` (never hardcoding `Mod3`/`Mod5`, which breaks `AltGr` / `ISO_Level3_Shift` on international layouts).
  - **Clipboard & Privacy:** `XFixesSelectSelectionInput` on `CLIPBOARD` handling single-shot and `INCR` chunked transfers (bounded by `5 s` timeout and `max-item-mb` running byte cap). Queries `TARGETS` first, then runs `ConvertSelection` on `x-kde-passwordManagerHint` (`"secret"`) and `io.aerocast.self-echo` (16-byte nonce) BEFORE fetching payload atoms; identifies owner via `GetSelectionOwner(CLIPBOARD)` -> `_NET_WM_PID` + `WM_CLASS` (falling back to `_NET_ACTIVE_WINDOW`). `write_clipboard` supports `INCR` chunked serving for payloads exceeding `maximum_request_length * 4`, and revokes/zeroizes held selection buffers on `SessionLocked`.
  - **Synthetic Paste:** Verifies `origin_window` still belongs to `(origin_pid, origin_start_time)` (XID-reuse guard), hides overlay, restores `_NET_ACTIVE_WINDOW` and waits up to `100 ms` for `GetInputFocus` convergence, waits up to `150 ms` for held modifiers to clear (`QueryKeymap`), resolves `XK_v` dynamically via XKB keymap, and injects `Ctrl+V` via `XTEST` (degrading cleanly to `FallbackCopiedOnly` if `XTEST` is unavailable).
- **Session Lock & Keychain:** Monitors `org.freedesktop.login1.Session` (`Lock`/`Unlock`/`LockedHint`) and `org.freedesktop.ScreenSaver` (`ActiveChanged`, plus X11 `MIT-SCREEN-SAVER` fallback on minimal X11 WMs without logind) over `zbus` to trigger immediate key/RAM zeroization on lock and retry keychain unlock on `SessionUnlocked`. Keychain uses pure-Rust `oo7` (Secret Service for KWallet & GNOME Keyring; zero `libsecret` C link).
- **App Discovery:** XDG `.desktop` scanner across `$XDG_DATA_DIRS` and `$XDG_DATA_HOME` (Flatpak + native), respecting `NoDisplay`/`Hidden`/`OnlyShowIn`/`NotShowIn`.

### 7.4 Windows Backend (`cast-backend-windows` — `v0.4.0`)
- **Hotkeys:** `RegisterHotKey` on dedicated Win32 message thread (detects `Alt+Space` conflicts cleanly).
- **App Discovery:** Start Menu `.lnk` (`IShellLinkW`), `App Paths`, and `shell:AppsFolder` (UWP/MSIX) on a dedicated STA COM worker.
- **Clipboard & Privacy:**
  - `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`) on a top-level hidden window (never `HWND_MESSAGE`).
  - Non-blocking `OpenClipboard` contention handling: **synchronously snapshot `GetClipboardOwner()` and `GetForegroundWindow()` inside `WM_CLIPBOARDUPDATE` BEFORE any retry** (preventing fast `Alt+Tab` misattribution!); if `OpenClipboard` fails, schedule up to 4 retries via Win32 `SetTimer` (`25 ms`, `50 ms`, `100 ms`, `200 ms`) using the snapshotted source app — zero `std::thread::sleep`.
  - Concealed checks: drop if `ExcludeClipboardContentFromMonitorProcessing` format is **present**, OR if `CanIncludeInClipboardHistory` format is present AND its `DWORD` value is `0` (do NOT drop `DWORD(1)`!). Check custom registered format `io.aerocast.self-echo` + `GetClipboardSequenceNumber()` for echo suppression.
  - Source app attribution: resolve the snapshotted `GetClipboardOwner()` first (falling back to `GetForegroundWindow()` only when owner is `NULL`). If the resolved process is `ApplicationFrameHost.exe` (UWP/MSIX), enumerate child `Windows.UI.Core.CoreWindow` handles (`EnumChildWindows`) to obtain the true underlying app process basename before checking `[os.windows.clipboard] excluded-apps`.
- **Session Lock:** `WTSRegisterSessionNotification` (`WTS_SESSION_LOCK` / `WTS_SESSION_UNLOCK`) -> immediate key & RAM zeroization (§9.1).
- **Paste Injection:** Verifies `origin_hwnd` still belongs to `(origin_pid, origin_start_time)`. Probes target elevation via `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, origin_pid)` -> token Integrity Level: if `OpenProcess` returns `ERROR_ACCESS_DENIED` OR target IL > self IL, immediately degrade to `FallbackCopiedOnly("Target app is elevated")` (never rely on `SendInput`'s return value, which still reports success when UIPI drops input!). Otherwise arms `PasteEchoGuard` with `echo_nonce`, writes clipboard, calls `SetForegroundWindow(origin_hwnd)` before `SW_HIDE`, confirms `GetForegroundWindow() == origin_hwnd` within `100 ms`, waits for physical `Ctrl`/`Alt`/`Shift`/`LWin`/`RWin` release (`GetAsyncKeyState`), and injects `Ctrl+V` via `SendInput`.
- **Keychain:** Single canonical store: Windows Credential Manager (`CredReadW`/`CredWriteW`, `CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`, target `io.aerocast.clipboard-key`).

---

## 8. OS-Sandboxed Extension Host (`cast-ext-host` — `v0.6.0`)

### 8.1 Zero-Direct-I/O OS Sandbox
`cast-daemon` loads extension bundle bytes in the daemon and sends them to `aerocast-ext-host` over stdio JSON-RPC `Init`, allowing the OS sandbox to deny **100%** of direct filesystem and network access:
- **Linux:** Landlock (empty ruleset — zero FS access) + `seccomp-bpf` syscall allowlist (blocking `socket`/`connect`/`openat` after init) + `PR_SET_PDEATHSIG(SIGKILL)` + `setpgid` + cgroup v2 `memory.max` (when available) + JS runtime memory cap (never overly tight `RLIMIT_AS` that breaks Rust allocator virtual reservations).
- **macOS:** Post-init Seatbelt profile starting with `(version 1) (deny default)` with only minimal non-I/O runtime rules (`(allow signal (target self))` + verified narrow `sysctl-name` allowlist; zero `mach-lookup`, zero `process-fork`/`process-exec`, zero `network*`, zero `file-read*`/`file-write*`), applied after QuickJS and watchdog thread initialization and strictly before evaluating untrusted JS, plus `setpgid`.
- **Unix Parent-Liveness Watchdog (macOS & Linux):** `aerocast-daemon` creates a dedicated unwritten **parent-liveness pipe** (parent holds write end with `O_CLOEXEC` and never writes; child receives read end). A dedicated watchdog thread inside `aerocast-ext-host` blocks on `read()` of that pipe and triggers QuickJS interrupt + `_exit(1)` immediately on EOF — avoiding Seatbelt `EPERM` on `kevent(EVFILT_PROC)`, avoiding `ppid`-reparent races, and avoiding `stdin` JSON-RPC contention.
- **Windows:** **Zero-capability AppContainer** (`PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` with empty capability list — blocks both Winsock network AND arbitrary file reads!) + Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `JOB_OBJECT_LIMIT_JOB_MEMORY`). `aerocast-ext-host.exe` and its runtime DLLs live in a dedicated `bin\` subdirectory (separate from `%LOCALAPPDATA%\AeroCast\store.db`), launched with `lpCurrentDirectory = bin\`; both the WiX MSI installer and dev/portable startup explicitly grant `FILE_GENERIC_READ | FILE_GENERIC_EXECUTE` ACEs for the AppContainer SID (or `S-1-15-2-1`) strictly on `bin\aerocast-ext-host.exe` and its sibling DLLs (never on `store.db` or user data) prior to `CreateProcessW`.
- **Transport:** Strictly **length-prefixed** (`[len: u32 LE][utf8 json-rpc]`, reject `len == 0 || len > 2 MiB`) over anonymous stdio pipes: on Unix, parent pipe ends carry `O_CLOEXEC` and child ends are `dup2`'d onto fds `0`/`1` in `pre_exec`; on Windows, ONLY the two child stdin/stdout pipe ends (plus optional bounded stderr pipe, or `hStdError = NULL`) set `bInheritHandle = TRUE` combined with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (all parent ends and other daemon handles remain `bInheritHandle = FALSE`).
- **JS Engine:** Embedded QuickJS (`rquickjs`) with hard `Runtime::set_memory_limit` (`64 MiB` default), interrupt callback enforcing per-turn CPU budget (`500 ms`), microtask/timer event loop driving a built-in JSX reconciler for `@aerocast/api`, and `Promise`-suspended `HostCall` requests routed strictly to `cast-daemon`'s capability broker.

### 8.2 Hardened Capability Broker (`manifest.json`)
Every privileged `HostCall` is enforced inside `cast-daemon`. **Capability Consent & Pinning:** `store.db` (`ext_grants` table) persists the SHA-256/BLAKE3 hash of each installed extension's approved `manifest.json` capabilities; any first install or capability escalation (e.g., after a `git pull`) blocks execution until the user explicitly approves the permission diff inside `ConfirmationState`.
- **`network`:**
  - Parse URLs strictly into `(scheme, host, port, path)` (reject userinfo `@`, require `https` unless explicitly allowed); reject extension-supplied `Host` or hop-by-hop headers.
  - **DNS-Rebinding-Safe, Proxy-Free Connector (`.no_proxy()`):** Explicitly disables `HTTP_PROXY`/`HTTPS_PROXY`/system proxies so proxies cannot bypass SSRF checks. Resolves DNS once, canonicalizes IPv4-mapped IPv6 addresses (`ip.to_ipv4_mapped()`), enforces a strict **global-unicast allowlist** (rejecting loopback, unspecified `0.0.0.0/8`/`::`, link-local, RFC1918/ULA private, CGNAT `100.64.0.0/10`, benchmark `198.18.0.0/15`, reserved `240.0.0.0/4`, IPv6 transition/deprecated `64:ff9b::/96`, `64:ff9b:1::/48`, `2001::/32` Teredo, `2002::/16`, `::/96`, `fec0::/10`, multicast, and broadcast unless explicitly opted in), and **pins the validated `SocketAddr` directly into the HTTP client connector** while preserving `Host` and TLS SNI!
  - Disable auto-redirects; re-validate every redirect hop (max `5`) through the exact same URL + pinned-IP pipeline, stripping `Authorization`, `Proxy-Authorization`, and `Cookie` headers on any cross-origin redirect.
  - Enforce hard caps: `10 s` connect timeout, `30 s` total request timeout, `10 MiB` max response body, max `4` concurrent requests per extension.
- **`filesystem`:** Confined via `cap-std` directory handles (`openat` with `O_NOFOLLOW | O_NONBLOCK`), verifying `metadata.is_file()` (rejecting FIFOs/device nodes that would stall daemon workers), capping single reads/writes at `<= 2 MiB` and total extension write quota at `<= 16 MiB`.
- **`clipboard`:** Split into `clipboard.read`, `clipboard.write`, and `clipboard.paste` (never exposes clipboard history dumps). `clipboard.read` MUST pass the full `I4` privacy gate (rejected if `session_locked`, concealed/transient/auto-generated, or denylisted `source_app`) and MUST ONLY succeed while the extension is foregrounded in `OverlayState::Visible`. `clipboard.write` requires `!session_locked`, `OverlayState::Visible`, payload `<= max-item-mb`, and routes through `PasteEchoGuard`. `clipboard.paste` requires a daemon-issued **one-shot user-activation token** minted per `UiIntent` (invalidated on consume, hide, or next intent) and routes through `I10` + `PasteEchoGuard`.
- **`exec`:** Explicit allowed binary path + argument policy; spawns with **`env_clear()`** passing only minimal safe base vars + manifest-declared `env` keys, strictly blocking linker/interpreter/daemon/shell injection variables (`LD_*`, `DYLD_*`, `NODE_OPTIONS`, `PYTHONPATH`, `PYTHONSTARTUP`, `BASH_ENV`, `ENV`, `ZDOTDIR`, `PERL5OPT`, `RUBYOPT`, `JAVA_TOOL_OPTIONS`, `GIT_SSH_COMMAND`, `GCONV_PATH`, `PATH`, `AEROCAST_*`, `AEROGRID_*`); launched in its own process group / Job Object killed on cancel/timeout; never runs through a shell.
- **`LocalStorage` & Preferences:** Stored in `ext_local_storage` namespaced strictly by `ext_id`, capped at `5 MiB` per extension, with `secret` values encrypted under the dedicated `ext-secret-aead` subkey.

---

## 9. Storage, Cryptography & Security Threat Model (`cast-storage`)

### 9.1 SQLite Schema, Domain-Separated Cryptography & Lock-Screen Key Zeroization
- Located inside a `0700` OS data directory (`~/Library/Application Support/io.aerocast/store.db`, `$XDG_DATA_HOME/aerocast/store.db`, `%LOCALAPPDATA%\AeroCast\store.db`).
- **Single-Instance Lock Ordering:** `aerocast-daemon` acquires its exclusive `flock` / Windows single-instance mutex BEFORE opening `store.db` or touching `KeychainBackend` (prevents multi-process bootstrap races).
- **SQLite Connection & Pragmas:** `cast-storage` owns a **single serialized SQLite connection** on a dedicated storage worker thread (`WAL` mode, `synchronous = NORMAL`, `foreign_keys = ON`, `secure_delete = ON`), ensuring no concurrent reader transactions hold open snapshots that could silently defeat `PRAGMA wal_checkpoint(TRUNCATE)` (verified by asserting `busy == 0` on checkpoint after explicit delete, history clear, TTL pruning, and clean daemon shutdown).
- **Domain-Separated Key Hierarchy (XChaCha20-Poly1305 + BLAKE3-KDF):**
  - Master key `M: Zeroizing<[u8; 32]>` lives in the OS keychain (`KeychainBackend`).
  - Derive 4 independent `Zeroizing<[u8; 32]>` subkeys via `blake3::derive_key`:
    - `canary_key = derive_key("aerocast/v1/key-canary-aead", M)`
    - `clip_aead_key = derive_key("aerocast/v1/clipboard-aead", M)`
    - `clip_dedup_key = derive_key("aerocast/v1/clipboard-dedup", M)`
    - `ext_secret_key = derive_key("aerocast/v1/ext-secret-aead", M)`
  - All AEAD operations use **XChaCha20-Poly1305** with fresh 192-bit CSPRNG nonces and **Padmé / fixed-bucket plaintext padding** (256-byte buckets up to `4 KiB`, 4-KiB buckets above) so ciphertext length does not reveal exact secret lengths (e.g., 6-digit OTP vs 16-char password).
- **Complete `KeyState` Startup & Lock Matrix:**

| `key_meta` in DB | `KeychainBackend::get_master_key()` | Resulting `KeyState` & Behavior |
|---|---|---|
| Absent (`clipboard_items` empty) | `Ok(None)` | **First-Time Init:** Generate CSPRNG `M`, call `store_master_key(M)` (if store fails -> fall back to `Ephemeral` without writing `key_meta`), write `key_meta` canary -> `Unlocked`. |
| Absent (`clipboard_items` non-empty) | `Ok(None)` | **`KeyMissing` (Corrupt/Orphaned DB):** Refuse to auto-generate over existing encrypted rows -> `Ephemeral` + warn; require confirmed `aerocast security reset-key`. |
| Absent | `Ok(Some(M))` | **Crash-Recovered / Recreated DB:** Reuse existing keychain `M` (if `clipboard_items` is non-empty, verify decryption of sample row first, else `KeyMismatch`), write `key_meta` canary -> `Unlocked`. |
| Absent | `Err(Locked \| Unavailable)` | **Ephemeral Mode:** Generate RAM-only CSPRNG `ephemeral_dedup_key`; zero disk clipboard writes; bounded `<= 64`-item / `<= 32 MiB` RAM ring; retry on `SessionUnlocked`. |
| Present | `Ok(Some(M))` + Canary valid | **`Unlocked`:** Mount `store.db`, load `<= 4 KiB` search previews into `Zeroizing<String>` RAM. |
| Present | `Ok(Some(M))` + Canary invalid | **`KeyMismatch` (Read-Locked):** Immediately zeroize mismatched `M`; refuse to overwrite DB or generate a new key; surface error in UI & `doctor`; require confirmed `aerocast security reset-key`. |
| Present | `Ok(None)` | **`KeyMissing` (Read-Locked):** Never auto-generate a new key over an existing encrypted DB; enter `Ephemeral` + warn in UI/`doctor`; require confirmed `aerocast security reset-key`. |
| Present | `Err(Locked \| Unavailable)` | **`Locked` / `Ephemeral`:** Never overwrite key; retry with bounded backoff (`500 ms`, `1 s`, `2 s`, `5 s`) on `SessionUnlocked`. |
| Any | `Err(AccessDenied)` | **`AccessDenied` / `Ephemeral` (Non-Retrying):** Do NOT retry automatically on `SessionUnlocked` (prevents macOS Keychain modal spam!); remain in `Ephemeral` until user explicitly runs `"Retry Keychain Access"`. |
| Any | `Err(Io)` | **`IoError` / `Ephemeral`:** Never overwrite `key_meta` or keychain; surface diagnostic in `doctor` and retry on explicit user action or next `SessionUnlocked`. |

- **Atomic `security reset-key` Transaction Order:**
  1. Require `!session_locked` and daemon-controlled overlay `ConfirmationState` (or `--reset-key-offline` while daemon is stopped under exclusive single-instance lock).
  2. Generate `M_new: Zeroizing<[u8; 32]>` and call `KeychainBackend::store_master_key(&M_new)` **FIRST** — if keychain write fails (`AccessDenied`/`Io`), abort immediately without touching `store.db`.
  3. In a single SQLite transaction, wipe `clipboard_items`, wipe `ext_local_storage` rows with `is_secret = 1`, and rewrite `key_meta` with the new canary under `M_new`; commit and run `PRAGMA wal_checkpoint(TRUNCATE)` asserting `busy == 0`.
  4. Zeroize old `M` + 4 subkeys, `clipboard_index`, `ephemeral_clipboard`, thumbnail LRU, terminate active `aerocast-ext-host` workers, increment `lock_epoch`, and emit UI purge/reset.
- **Lock-Screen Zeroization & `Ephemeral -> Unlocked` Reconciliation:**
  - On `PlatformEvent::SessionLocked`: immediately increment `lock_epoch`, zeroize and drop `M` and ALL 4 derived subkeys (`KeyState::Locked`), transition `OverlayState` to `Hidden`, zeroize/drop all `ViewFrame`s, queries, `Form` `SecretString`s, `clipboard_index`, `ephemeral_clipboard` + `ephemeral_dedup_key`, and daemon thumbnail LRU, terminate all active `aerocast-ext-host` workers (`SIGKILL` / Job Object), revoke/zeroize held Wayland/X11 selection buffers in `cast-backend-linux-*`, flush/zeroize outbound UI writer queues, overwrite the `BrainToUi` mailbox with `SessionLockedPurge { lock_epoch }`, and instruct `cast-ui` / `aerocast-ui` to hide and purge its cached `ViewNode`, input text, Wayland `wl_data_source`, and GPUI `RenderImage` buffers. Any in-flight Lane 2 or UI frame carrying `msg_lock_epoch <= purged_lock_epoch` is zeroized and dropped (`I8`).
  - On `PlatformEvent::SessionUnlocked`: retry `get_master_key()` with bounded backoff (`500 ms`, `1 s`, `2 s`, `5 s`) ONLY for `Locked`/`Unavailable`/`Io` states (never `AccessDenied`). Whenever transitioning from `Ephemeral` (current unlocked session only, since `SessionLocked` unconditionally wipes `ephemeral_clipboard`) -> `Unlocked` (via unlock backoff or `"Retry Keychain Access"`), atomically re-hash and persist buffered `EphemeralEntry` records into `store.db` under `clip_dedup_key`/`clip_aead_key` and zeroize `ephemeral_dedup_key`; on normal `Locked -> Unlocked`, reload `<= 4 KiB` previews fresh from `store.db`.
- **SQLite Tables (All AAD Tuples Length-Prefixed `[len: u32 LE][bytes]`):**
  - `key_meta (id INTEGER PRIMARY KEY CHECK (id = 1), nonce BLOB, ciphertext BLOB, created_epoch_secs INTEGER)` — AAD: `len_prefixed("key_meta", schema_version)`.
  - `clipboard_items (item_uid BLOB PRIMARY KEY, kind INTEGER, keyed_dedup_hash BLOB UNIQUE, padded_blob_len INTEGER, created_epoch_secs INTEGER, last_used_epoch_secs INTEGER, pinned INTEGER, nonce BLOB, ciphertext BLOB)` — caller-generated 16-byte random `item_uid`; AAD: `len_prefixed("clipboard", item_uid, kind, schema_version)`; padded `ciphertext` holds `{ payload, preview_4kb, source_app_id, exact_byte_len }`.
  - `frecency (stable_key TEXT PRIMARY KEY, score REAL, last_used_epoch_secs INTEGER)` — lands in **`v0.2.0`**.
  - `ext_grants (ext_id TEXT PRIMARY KEY, manifest_cap_hash BLOB, approved_epoch_secs INTEGER)` — pins user-approved extension capabilities (`v0.6.0`).
  - `ext_local_storage (ext_id TEXT, storage_key TEXT, is_secret INTEGER, nonce BLOB, value BLOB, updated_epoch_secs INTEGER, PRIMARY KEY (ext_id, storage_key))` — AAD for secrets: `len_prefixed("ext_secret", ext_id, storage_key, schema_version)` (prevents variable-length boundary collisions).

### 9.2 Security Threat Matrix

| Threat | Mitigation |
|---|---|
| Offline GPU brute-force or length-side-channel on `store.db` | Keyed BLAKE3 (`clip_dedup_key`), padded XChaCha20-Poly1305 AEAD (`clip_aead_key`) encapsulating payload + `source_app_id` + `exact_byte_len`, domain-separated subkeys, `wal_checkpoint(TRUNCATE)`. |
| Lock-screen RAM dump extracting keys or decrypted clipboard | `SessionLocked` immediately zeroizes `M`, all 4 subkeys, `OverlayState`/`Form` secrets, `clipboard_index`, `ephemeral_clipboard`, daemon LRU, outbound UI queues, `BrainToUi` mailbox, held Linux selection buffers, and `cast-ui` `ViewNode`/`RenderImage` caches, terminates active `aerocast-ext-host` workers, and rejects overlay open (`I4`); `lock_epoch` drops in-flight Lane 2 & UI frames (`I8`). |
| Password manager capture (incl. macOS `Cmd+Tab`, KDE Plasma 6, Windows UWP) | macOS `NSWorkspaceDidDeactivateApplicationNotification` + dual-app check; KDE `org_kde_plasma_window_management`; Windows synchronous `GetClipboardOwner()` snapshot + UWP `CoreWindow` unwrap + `CanIncludeInClipboardHistory == DWORD(0)`; additive 6-app per-OS denylists (`I4`). |
| Silent history bricking or keychain modal spam | Full 9-row `KeyState` matrix (`AccessDenied` non-retrying) + `key_meta` canary refuses key overwrite; retries `Locked`/`Unavailable` on `SessionUnlocked`. |
| Local clipboard sniffing (CLI UDS or Linux session D-Bus) | `aerocast-ui` isolated on private anonymous `socketpair`; CLI clipboard default-deny (`[ipc] allow-cli-clipboard = false`); GNOME bridge uses private `0600` UDS with mutual `SO_PEERCRED` verification (`org.gnome.Shell` PID & `aerocast.service` `MainPID`, avoiding session D-Bus `BecomeMonitor`; note same-UID root/ptrace adversaries remain outside OS user-session boundary). |
| Untrusted `aerocast://` deeplink / confirm-jacking / Quicklink traversal | Fail-closed deeplink `ConfirmationState` (default focus **Cancel**, `>= 500 ms` dwell guard, verbatim target/args) + `--` URL handler; safe URL scheme allowlist, path-segment encoding, UNC/NT-device/ADS/drive-relative rejection, mandatory confirmation on dynamic path quicklinks. |
| Script injection & Windows batch/shebang traps | Zero shell interpolation; Windows safe interpreter dispatch, shebang allowlist, strict `.bat` opt-in + metacharacter rejection (`I5` documents upstream `argv` OS visibility caveat). |
| Extension sandbox escape / SSRF / clipboard spying / daemon OOM | Zero-direct-I/O OS sandbox (Landlock+seccomp, `(deny default)` Seatbelt + parent-liveness pipe, Windows zero-capability AppContainer in `bin\` + Job Object); `ext_grants` capability pinning; daemon broker enforces `.no_proxy()` + pinned global-unicast IP + cross-origin header strip, `cap-std` regular-file FS with read/write caps, `I4`-gated `clipboard.read` + one-shot `clipboard.paste`, `env_clear()` exec. |

---

## 10. AeroGrid Sibling Integration

- `cast-ipc::aerogrid_client` speaks AeroGrid's `v2` JSON-framed IPC protocol using AeroGrid's exact platform socket discovery:
  - macOS: `~/.local/state/aerogrid/s.sock` (with `> 103`-byte `_CS_DARWIN_USER_CACHE_DIR` fallback)
  - Linux: `$XDG_RUNTIME_DIR/aerogrid/aerogrid.sock` -> `/run/user/<euid>/aerogrid/aerogrid.sock` -> `${XDG_STATE_HOME:-~/.local/state}/aerogrid/aerogrid.sock`
  - Windows: `\\.\pipe\aerogrid-<user-sid>-s<session-id>`
  - Supports AeroGrid's optional `[ipc] require-session-token = true` by reading AeroGrid's `0600` `session.token` alongside the socket when present.
- Runs strictly on Lane 2 (`250 ms` query timeout); **never performs blocking IPC on the overlay show path** (preserving the `< 16 ms` show budget).
- **Accurate Cache Invalidation:** Uses AeroGrid's `subscribe` (`FocusChanged`, `FocusedMonitorChanged`, `FocusedWorkspaceChanged`, `ModeChanged`, `WindowDetected`, `BindingTriggered`) strictly as a cache-invalidation trigger kicking off debounced async `list-windows --all --json` and `list-workspaces --all --json` refreshes, plus an async on-open refresh guarded by `QueryGen` (`I8`).
- **Pre-Overlay Target Capture:** Immediately before showing the overlay, AeroCast snapshots `origin_aerogrid_window_id` from its in-memory `FocusChanged` cache (zero blocking IPC!) so `aerogrid:move-window-to-workspace` passes `--window-id <origin_aerogrid_window_id>` and never moves AeroCast's own overlay window.

---

## 11. 5-Layer Verification Plan & Calibrated Performance Budgets

### 11.1 5-Layer Test Pyramid
- **L1 (`proptest` State-Machine Invariants):** Randomized sequences of queries, navigation pushes/pops, ActionPanel/Confirmation transitions, background refreshes vs item-targeted activations (`I6`), pinned-quota saturation (`I7`), stale async `QueryGen` & `lock_epoch` completions (`I8`), clipboard captures (normal, concealed, denylisted, duplicates, nonce echoes, `SessionLocked`/`Unlocked`), and dual-clock (`SimInstant` + `SimWallTime` with backward NTP jumps) asserting `LauncherState::assert_invariants()` (`I1`–`I10`).
- **L2 (Unit, Snapshots & Corpora):**
  - `cast-config` two-axis merge & additive denylist tests across all **5 runnable OS profiles** + `insta` diagnostic snapshots.
  - `cast-calc` decimal precision, overflow/AST-DoS caps, unit/base/timezone/currency tests.
  - `cast-script` Raycast `schemaVersion 1` corpus (Bash, Python, Bun, PowerShell, `.bat` rejection, shebang allowlist, `inline`/`refreshTime`, positional empty optional args, `percentEncoded`, `SecretString` redaction).
  - `cast-storage` padded XChaCha20-Poly1305 round-trip, length-prefixed domain-separated AAD tamper detection, keyed-dedup uniqueness, full 10-row `KeyState` startup matrix (`AccessDenied` non-retrying), `security reset-key` store-first rollback test, `wal_checkpoint(TRUNCATE)` (`busy == 0`) verification, and full key + UI/daemon/ext-host RAM zeroization on `SessionLocked`.
- **L3 (Compatibility Fixtures):** Parity fixtures against Raycast Script Command `v1` semantics and AeroGrid `v2` IPC wire snapshots.
- **L4 (Adversarial `MockPlatformBackend` + `SimClock` + Fuzz):**
  - Fault injection: rapid toggle + blur bounce, multi-paste echo storms with OS format normalization, macOS deactivate-vs-activate password-manager race, keychain locked-at-boot -> `SessionUnlocked` migration, stale `origin_app` HWND/PID reuse, fail-closed deeplinks, Quicklink UNC/`..`/scheme injection, extension SSRF redirect/DNS-rebinding/IPv4-mapped-IPv6/symlink/env-leak tests, `len == 0` & oversized IPC DoS frames, Linux `aerocast-ui` `socketpair` stall & crash-loop circuit breaker.
  - `cargo-fuzz` targets on `cast-script` header parser, `cast-calc` parser, `cast-ipc` frame decoder, `cast-cli-args` deeplink parser, and `cast-protocol` extension JSON-RPC decoder.
- **L5 (Real-OS E2E & Binary Audits):**
  - macOS: `NSPanel` fullscreen-Space E2E, `windowDidResignKey:` dismiss, Carbon hotkey smoke, `otool -L` asserting zero `ScreenCaptureKit` / direct `HIToolbox` linkage.
  - Linux: Xvfb X11 E2E (`_NET_WM_WINDOW_TYPE_DIALOG`, `XGrabKey`, `XFIXES`), headless KDE/GNOME Wayland E2E (`layer-shell` + `xdg_activation_v1` + private UDS GNOME bridge), `readelf -d` asserting zero dynamic `libxcb`/`libxkbcommon` on `aerocast-daemon` and `aerocast` CLI (plus `aerocast-ui` Wayland build audit), GNOME bridge `eslint` + `shexli`.
  - Windows: Session-scoped Named Pipe SDDL/impersonation + `AllowSetForegroundWindow` tests, UIPI elevated-target fallback test, UWP `CoreWindow` unwrap test, AppContainer sandbox isolation test, manifest check verifying `PerMonitorV2`.
- **Mechanical CI Gates (`cargo xtask check` & `cargo xtask security`):** `fmt`, `clippy -D warnings`, `verify-deps` DAG & `#![forbid(unsafe_code)]` enforcement (including `cast-cli`), built-in SAST, `cargo-deny`, `cargo-audit`, `cargo-machete`, and `gitleaks`.

### 11.2 Calibrated Performance Budgets

| Metric | Budget | Enforcement |
|---|---|---|
| Core fuzzy+frecency search (10k items) | `< 1 ms` p99 | `criterion` benchmark |
| Inline calculator evaluation | `< 0.1 ms` p99 | `criterion` benchmark |
| Brain interactive transaction | `< 2 ms` p99 | `criterion` + L4 telemetry |
| CLI IPC round-trip (`aerocast toggle`) | `< 5 ms` p95 | L4/L5 loopback benchmark |
| Warm resident overlay show -> first frame | `< 16 ms` p95 | L5 GPUI frame trace |
| Idle CPU (hidden) | `< 0.1%` | L5 profiler |
| Private dirty memory (warm hidden, excl. GPU driver `.so` & thumbnail LRU) | `< 45 MB` Linux · `< 55 MB` macOS/Win | L5 PSS/private-dirty audit (calibrated in `v0.1.0` spike) |

---

## 12. Versioned Roadmap (`v0.1.0` → `v1.0.0`) & Risk Register

### 12.1 Milestones
- **`v0.1.0` Pure Core, Guardrails & GPUI Spike:** Cargo workspace, `xtask verify-deps` & SAST, `cast-core`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`, `cast-ipc`, `cast-cli`, L1/L2/L4 green on all 3 OSes, plus the GPUI platform spike pinning `gpui`/`gpui_platform` window hooks, Linux X11 packaging (`dlopen` vs split UI binaries), and warm-hidden memory baseline.
- **`v0.2.0` GPUI Shell, Storage Base & macOS:** `cast-ui` (`List`, `Detail`, `ActionPanel`, `ConfirmationDialog`, `HUD`, `Toast`, theming), `cast-storage` (SQLite WAL + persisted `frecency`), `cast-backend-macos` (`NSPanel` + `Accessory`, Carbon hotkeys, app index), calculator, quicklinks, AeroGrid IPC.
- **`v0.3.0` Linux Wayland & X11:** Supervised split `aerocast-daemon` + `aerocast-ui` over private `SOCK_STREAM` `socketpair`, `cast-backend-linux-wayland` (`gpui::layer_shell` + GNOME `xdg_activation_v1` & optional private-UDS EGO-compliant GNOME bridge, XDG Portal `GlobalShortcuts`, `.desktop` index), `cast-backend-linux-x11` (pure-Rust `x11rb` + EWMH dialog overlay + `XFIXES`/`XTEST`).
- **`v0.4.0` Windows:** `cast-backend-windows` (DirectX GPUI `PerMonitorV2`, `RegisterHotKey`, Start Menu / UWP index, session-scoped Named Pipe SDDL IPC + `AllowSetForegroundWindow` inside `cast-ipc`, tray).
- **`v0.5.0` Clipboard, Snippets, Script Commands, File Search & System Actions:** `cast-storage` encrypted clipboard (padded XChaCha20-Poly1305 + domain-separated keys + `key_meta` canary + `SessionLocked` full key/RAM zeroization + `wal_checkpoint(TRUNCATE)`), clipboard watcher + additive per-OS 6-app denylist, snippets, Raycast Script Commands `v1` (all 3 OSes including Windows), OS file search, and built-in system commands.
- **`v0.6.0` OS-Sandboxed Extensions:** `cast-ext-host` (Landlock+seccomp / Seatbelt / Windows zero-capability AppContainer + Job Object sandboxed QuickJS worker + capability broker), `Grid` & `Form` GPUI views, `@aerocast/api` SDK, and reference extensions.
- **`v0.7.0` Hardening & Polish:** Fuzz corpus expansion, `cargo-mutants` on `cast-core`/`cast-calc`/`cast-script`, performance profiling against all budgets, and IME/accessibility audit.
- **`v1.0.0` GA & Distribution:** Signed macOS DMG, Linux Homebrew formula + systemd unit + AppImage, Windows per-user WiX MSI, complete user & extension docs.

### 12.2 Risk Register

| Risk | Severity | Mitigation |
|---|---|---|
| Upstream GPUI missing `NSPanel` Space flags, `layer-shell` surface recreate, or `SW_HIDE` DPI sync | Critical | Gate `v0.2.0` on the `v0.1.0` GPUI spike; isolate all platform window hooks inside `cast-ui::window_platform`; upstream PR or minimal pinned fork if needed. |
| GNOME Wayland omitting `layer-shell` and `ext-data-control-v1` | High | `xdg_toplevel` + `xdg_activation_v1` token for zero-bridge launcher; ship optional private-UDS EGO-compliant GNOME Shell bridge (`bridges/gnome-shell/`) for clipboard + centering; honest `doctor` capability reporting. |
| Clipboard plaintext/hash/key leakage or silent DB bricking | Critical | Domain-separated XChaCha20-Poly1305 + Padmé padding + keyed BLAKE3 dedup + `key_meta` canary + `SessionLocked` full key/RAM zeroization + `lock_epoch` + `wal_checkpoint(TRUNCATE)`. |
| Wayland compositors blocking synthetic `Ctrl+V` paste | High | First-class `PasteOutcome::FallbackCopiedOnly` UX (copy + HUD notice) with opt-in compositor bridge for auto-paste. |
| Extension sandbox bypass (AppContainer/SSRF/DNS rebinding/symlink/orphan) | High | Zero-direct-I/O OS sandbox + daemon broker enforcing pinned-IP DNS checks, redirect re-checks, body/timeout caps, `cap-std` FS, `env_clear()` exec, and process-group/Job-Object teardown. |
| Extension API scope creep (`@raycast/api` full React/Node parity) | Medium | Scope `v0.6.0` strictly to declarative UI primitives (`List`, `Grid`, `Detail`, `Form`, `ActionPanel`) over QuickJS + capability manifest. |
