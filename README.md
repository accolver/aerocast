# AeroCast

**A fast, open-source, keyboard-driven command palette and launcher for macOS, Linux, and Windows.**

AeroCast is a native Rust + [GPUI](https://github.com/zed-industries/gpui) launcher inspired by Raycast and built as the sibling project to [AeroGrid](https://github.com/accolver/aerogrid): AeroGrid tiles your windows; AeroCast launches your apps, commands, clipboard history, snippets, and workflows using one declarative config across every machine.

---

## What AeroCast Does

- **Instant Launcher & Fuzzy Search** — Open a GPU-accelerated overlay in under 16 ms to launch apps, run built-in commands, and search files ranked by fuzzy match and persisted frecency.
- **Encrypted Clipboard History** — Search text and image history, pin items, paste directly into the previous app (or copy with an instant HUD notice where Wayland restricts synthetic input), and automatically ignore password managers and concealed clipboard entries.
- **Inline Calculator, Units & Quicklinks** — Evaluate decimal math, unit conversions, base conversions, and timezones live in the search bar, or launch parameterized quicklinks and text snippets.
- **Raycast-Compatible Script Commands** — Drop existing `@raycast.schemaVersion 1` Bash, Python, PowerShell, or Bun scripts into your scripts directory and run them with typed arguments, masked password prompts, and structured output views.
- **First-Class AeroGrid Integration** — Switch workspaces, focus or move windows, and run AeroGrid commands directly over local IPC when AeroGrid is running.
- **Sandboxed Extensions** — Extend AeroCast with OS-sandboxed out-of-process plugins rendering native GPUI `List`, `Grid`, `Detail`, `Form`, and `ActionPanel` views without Electron or WebView overhead.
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
| Open Clipboard History | `Mod + Shift + V` (configurable) |
| Open settings / reload config | `Mod + ,` |

*(Where `Mod` is `Cmd` on macOS and `Ctrl` on Linux and Windows, customizable in `~/.aerocast.toml`.)*

---

## Architecture at a Glance

AeroCast mirrors [AeroGrid](https://github.com/accolver/aerogrid)'s separation of concerns:

- **Pure Deterministic Core (`cast-core`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`):** `#![forbid(unsafe_code)]`, zero OS FFI, zero syscalls, and injected `SimInstant` / `SimWallTime` clocks so ranking, navigation, clipboard privacy rules, and script parsing are exhaustively testable offline.
- **Native GPUI Overlay (`cast-ui`):** GPU-rendered UI over Metal (macOS), Vulkan (Linux Wayland with `gpui::layer_shell` + GNOME `xdg_toplevel` fallback, and X11), and DirectX (Windows), driven strictly by declarative `ViewNode` snapshots.
- **Background Daemon + Thin CLI (`cast-daemon`, `cast-storage`, `cast-ipc`, `cast-cli`):** Background indexing, XChaCha20-Poly1305 encrypted SQLite persistence, clipboard monitoring, and global hotkeys paired with a `#![forbid(unsafe_code)]` `< 5 ms` CLI over hardened local IPC.
- **Thin OS Backends (`cast-backend-*`):** Isolated platform FFI for hotkeys, app discovery, clipboard capture/paste, active-window context, screen-lock key zeroization, and OS keychain integration.

---

## Roadmap

| Milestone | Scope |
|---|---|
| `v0.1.0` | Pure Rust workspace (`cast-core`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`, `cast-ipc`, `cast-cli`), `proptest` invariants, `xtask` guardrails, and GPUI platform spike |
| `v0.2.0` | GPUI overlay shell (`cast-ui`), `cast-storage` (SQLite + persisted frecency), and macOS backend (`NSPanel`, Carbon hotkeys, `.app` index, calculator, quicklinks, AeroGrid IPC) |
| `v0.3.0` | Linux backend (supervised split `aerocast-daemon` + `aerocast-ui`, Wayland `layer-shell` + GNOME `xdg_activation_v1`/bridge, XDG Portal `GlobalShortcuts`, pure-Rust X11 daemon backend, `.desktop` index) |
| `v0.4.0` | Windows backend (DirectX GPUI, `PerMonitorV2`, `RegisterHotKey`, Start Menu / UWP index, session-scoped Named Pipe SDDL IPC) |
| `v0.5.0` | Encrypted clipboard history (OS keychain + lock-screen key/RAM zeroization), snippets, Raycast Script Commands (`schemaVersion 1`), OS file search, and system commands across all 3 OSes |
| `v0.6.0` | OS-sandboxed out-of-process extension host (`List`, `Grid`, `Detail`, `Form`, `ActionPanel`) with capability permissions |
| `v0.7.0` | Hardening, fuzz corpus expansion, mutation testing (`cargo-mutants`), performance profiling, and IME/accessibility audit |
| `v1.0.0` | Signed macOS DMG, Linux Homebrew/AppImage/systemd packaging, Windows per-user WiX MSI, and GA |

---

## Documentation

- [Product Requirements Document (PRD)](./PRD.md) — Goals, personas, prioritized features, privacy standards, and release acceptance criteria
- [Technical Design Document (TDD)](./TDD.md) — Hardened crate architecture, invariants, GPUI overlay lifecycle, per-OS backends, cryptography, IPC, and verification plan
