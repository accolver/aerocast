# AeroCast

**A fast, open-source, keyboard-driven command palette and launcher for macOS, Linux, and Windows.**

AeroCast is a native Rust + [GPUI](https://github.com/zed-industries/gpui) launcher built on a **pluggable microkernel architecture** inspired by Raycast and designed as the sibling project to [AeroGrid](https://github.com/accolver/aerogrid): AeroGrid tiles your windows; AeroCast launches your apps, commands, clipboard history, snippets, scripts, and polyglot plugins using one declarative config across every machine.

---

## What AeroCast Does

- **Launcher & Fuzzy Search** — Launch apps and commands with persisted frecency. Choose [Search Files](docs/FILE_SEARCH.md) for a separate native search. File results stay out of usage history.
- **[Encrypted Clipboard History](docs/CLIPBOARD.md)** — Opt in with `[clipboard] enabled = true`, then type `cb` to search, preview, pin, delete, or copy items. Check `aerocast doctor` for monitoring and keychain availability. Current desktop backends use manual paste.
- **Inline Calculator, Units & Quicklinks** — Evaluate decimal math, unit conversions, base conversions, and timezones live in the search bar, or launch parameterized quicklinks and [text snippets](docs/snippets.md).
- **[Raycast Script Commands](docs/SCRIPT_COMMANDS.md)** — Run trusted executable `@raycast.schemaVersion 1` scripts on Linux and macOS with typed arguments, masked password prompts, and inline refresh.
- **[Emoji and symbols](docs/emoji.md)** — Type `emoji ` followed by a keyword, glyph, or Unicode code point. Enter copies the complete sequence.
- **[System commands](docs/system-commands.md)** — Search for Volume Control, Switch Audio Output, Process Killer, Lock Screen, or Export Diagnostics. Available actions depend on desktop services.
- **First-Class AeroGrid Integration** — Switch workspaces, focus or move windows, and run AeroGrid commands directly over local IPC when AeroGrid is running.
- **Pluggable Microkernel Architecture** — Built-in features (apps, calculator, clipboard, quicklinks, snippets, scripts, AeroGrid, file search, emoji, system commands) dogfood the exact same provider/command/view contract as third-party plugins and can be disabled or swapped in `~/.aerocast.toml`.
- **Polyglot Sandboxed Plugins (`aerocast-plugin-v1`)** — Extend AeroCast in TypeScript/React (`@aerocast/api` + `@raycast/api` shim), WebAssembly/WIT (Rust, Go, Zig, C, Python via Wasmtime), Stdio JSON-RPC executables, or Raycast Script Commands—rendering native GPUI `List`, `Grid`, `Detail`, `Form`, and `ActionPanel` views inside zero-direct-I/O OS sandboxes with zero-boot lazy activation and host-managed `OAuth` PKCE, `Cache`, and encrypted `LocalStorage`.
- **One Config, Every Machine** — Sync a single `~/.aerocast.toml` in your dotfiles with layered `[os.*]` overrides validated across macOS, Linux (Wayland layer-shell, GNOME Wayland, X11), and Windows.

---

## Essential Shortcuts

| Action | Default Shortcut |
|---|---|
| Toggle AeroCast | `Alt + Space` (first-run conflict check & guided rebind on OSes reserving `Alt+Space`) |
| Run primary action | `Enter` |
| Run secondary action | `Mod + Enter` |
| Open Action Panel | `Mod + K` |
| Navigate list | `Up` / `Down` or `Ctrl + N` / `Ctrl + P` |
| Go back / clear query / dismiss | `Esc` |
| Open Clipboard History | Type `cb` and press Enter (when enabled) |
| Open settings / reload config | `Mod + ,` |

*(Where `Mod` is `Cmd` on macOS and `Ctrl` on Linux and Windows, customizable in `~/.aerocast.toml`.)*

---

## Offline unit conversions

Type a conversion directly into the launcher. Use `in`, `to`, or `into` between
units. Press **Enter** to copy the number without its unit.

- `32 in Celsius` → `0 °C`. With no source unit, Celsius assumes Fahrenheit and vice versa.
- `12 inches in feet` → `1 ft`. Compact forms like `12in to ft` work too.
- `1 acre in square feet` → `43560 ft²`
- `36 km/h to m/s` → `10 m/s`
- `80 Mbps in MB/s` → `10 MB/s`

The [local conversion table](crates/cast-calc/src/units.rs) covers temperature,
length, mass, area, volume, time, speed, angles, pressure, energy, power, force,
frequency, torque, density, current, voltage, charge, storage and transfer rates.
Cooking measures default to US customary units. Use `imperial gallon` or `metric cup`
for other standards. A year is 365 days. Case distinguishes `Mb` from `MB`, `mW`
from `MW`, and `kn` (knots) from `kN` (kilonewtons).

## Currencies and stocks

Prices default to USD. To change the display currency, set a three-letter code in
the `[search]` section of `~/.aerocast.toml`, then run `aerocast reload-config`:

```toml
[search]
default-currency = "GBP"
```

- Type `EUR` or `250 EUR` in the launcher to convert to your default. Use `250 EUR to JPY` for a one-off conversion.
- Open **Search Currencies** and type a name or code, such as `yen` or `CAD`. The 30 supported currencies use bundled ECB reference rates from December 24, 2026. Rates work offline and do not refresh automatically.
- Open **Search Stocks** and type a company or ticker, such as `Apple` or `AAPL`. Only this view sends searches to Yahoo Finance, using `curl`. Results show the latest available regular-market price per share (possibly delayed), converted with the same bundled rates. The listing currency must be supported.

Press **Enter** on a result to copy its numeric value.

## Architecture at a Glance

AeroCast mirrors [AeroGrid](https://github.com/accolver/aerogrid)'s separation of concerns:

- **Pure Deterministic Microkernel (`cast-core`, `cast-plugin-api`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`):** `#![forbid(unsafe_code)]`, zero OS FFI, zero syscalls, and injected `SimInstant` / `SimWallTime` clocks owning the universal `PluginRegistry`, query routing, ranking, navigation, clipboard privacy rules, and capability invariants (`I1`–`I11`).
- **Dogfooded Tier-0 Plugins & Polyglot Runtimes (`cast-plugins-builtin`, `cast-ext-host`):** Built-in features implement `cast-plugin-api` in-process (`< 1 ms`), while external plugins plug into `aerocast-plugin-v1` across Script Commands (Tier 1), WASM/WIT & Stdio JSON-RPC (Tier 2), and TS/React (`@aerocast/api` + pluggable runtime adapters, Tier 3) with zero-boot lazy activation and OS sandboxing.
- **Native GPUI Overlay (`cast-ui`):** GPU-rendered UI over Metal (macOS), Vulkan (Linux Wayland with `gpui::layer_shell` + GNOME `xdg_toplevel` fallback, and X11), and DirectX (Windows), driven strictly by declarative `ViewNode` snapshots.
- **Background Daemon + Thin CLI (`cast-daemon`, `cast-storage`, `cast-ipc`, `cast-cli`):** Background indexing, XChaCha20-Poly1305 encrypted SQLite persistence, clipboard monitoring, and global hotkeys paired with a `#![forbid(unsafe_code)]` `< 5 ms` CLI over hardened local IPC.
- **Thin OS Backends (`cast-backend-*`):** Isolated platform FFI for hotkeys, app discovery, clipboard capture/paste, active-window context, screen-lock key zeroization, and OS keychain integration.

---

## Roadmap

| Milestone | Scope |
|---|---|
| `v0.1.0` | Pure Rust microkernel workspace (`cast-core`, `cast-plugin-api`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`, `cast-ipc`, `cast-cli`), `proptest` invariants (`I1`–`I11`), `xtask` guardrails, and GPUI platform spike |
| `v0.2.0` | GPUI overlay shell (`cast-ui`), declarative theme plugins, `cast-storage` (SQLite + persisted frecency), macOS backend (`NSPanel`, Carbon hotkeys), and first Tier-0 built-in plugins (`builtin.apps`, `builtin.calc`, `builtin.quicklinks`, `builtin.aerogrid`) |
| `v0.3.0` | Linux backend (supervised split `aerocast-daemon` + `aerocast-ui`, Wayland `layer-shell` + GNOME `xdg_activation_v1`/bridge, XDG Portal `GlobalShortcuts`, pure-Rust X11 daemon backend, `.desktop` app provider) |
| `v0.4.0` | Windows backend (DirectX GPUI, `PerMonitorV2`, `RegisterHotKey`, Start Menu / UWP app provider, session-scoped Named Pipe SDDL IPC) |
| `v0.5.0` | Tier-0 utility plugins (encrypted clipboard history with OS keychain + lock-screen zeroization, snippets, OS file search, emoji, system commands) + Tier-1 Raycast Script Commands (`schemaVersion 1`) across all 3 OSes |
| `v0.6.0` | Polyglot OS-sandboxed plugin runtimes (`aerocast-ext-host` WASM/WIT + QuickJS + Stdio JSON-RPC, pluggable host adapters), `OAuth` PKCE / `Cache` / `launchCommand`, `@aerocast/api` + `@raycast/api` shim, and `aerocast plugin dev` tooling |
| `v0.7.0` | Hardening, fuzz corpus expansion, mutation testing (`cargo-mutants`), performance profiling, and IME/accessibility audit |
| `v1.0.0` | Signed macOS DMG, Linux Homebrew/AppImage/systemd packaging, Windows per-user WiX MSI, and GA |

---

## Documentation

- [Product Requirements Document (PRD)](./PRD.md) — Goals, personas, pluggable microkernel requirements, privacy standards, and release acceptance criteria
- [Technical Design Document (TDD)](./TDD.md) — Hardened microkernel crate architecture, universal plugin protocol, invariants (`I1`–`I11`), GPUI overlay lifecycle, per-OS backends, cryptography, IPC, and verification plan
- [Pluggable Architecture Research](./docs/PLUGIN_ARCHITECTURE_RESEARCH.md) — Comparative analysis of Raycast, Vicinae, PowerToys Command Palette, Gauntlet, Kunkun, Pop!_OS Launcher, Walker/Elephant, Sunbeam, Flow Launcher, Alfred, Albert, KRunner, VS Code, Obsidian, and Zed
