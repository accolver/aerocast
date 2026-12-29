<p align="center">
  <img src="./docs/assets/aerocast.svg" alt="AeroCast logo" width="96" height="96" />
</p>

<h1 align="center">AeroCast</h1>

**A fast, open-source, keyboard-driven command palette and launcher for macOS, Linux, and Windows.**

Windows support is experimental: the backend discovers and opens Start Menu
shortcuts, monitors session locks, and supports local CLI commands. Native
clipboard history, synthetic paste, and system keychain integration are not
available there. See [extension setup](docs/extensions.md#configuration) before
running external commands on any platform.

AeroCast is a native Rust + [GPUI](https://github.com/zed-industries/gpui) launcher built on a **pluggable microkernel architecture** inspired by Raycast and designed as the sibling project to [AeroGrid](https://github.com/accolver/aerogrid): AeroGrid tiles your windows; AeroCast launches your apps, commands, extensions, clipboard history, snippets, scripts, and desktop utilities using one declarative config across every machine.

---

## What AeroCast Does

- **Launcher, Fuzzy Search & Multi-Fallback Commands** — Launch apps and commands with persisted frecency, and run any ordered list of fallback commands (`search.fallback-commands`) on non-empty queries.
- **[Extension Runtime (`@raycast/api` & `@aerocast/api`)](docs/extensions.md)** — Run out-of-process TypeScript/React extensions on Node.js (v20+) or Bun plus native `stdio` plugins via `cast-ext-host` with `List`, `Grid`, `Detail`, `Form`, `ActionPanel`, `Clipboard`, `LocalStorage`, `Cache`, `OAuth.PKCEClient`, `useNavigation`, `launchCommand`, `aerocast plugin` CLI, `aerocast://` & `raycast://` deeplinks, capability pinning in `ext_grants`, and instant process-group termination on session lock.
- **[Encrypted Clipboard History](docs/CLIPBOARD.md)** — On macOS and Linux, opt in with `[clipboard] enabled = true`, type `cb`, and cycle type filters (`Cmd+P` on macOS, `Alt+P` on Linux). Inspect previews and search macOS Vision OCR text inside screenshots. If AeroCast cannot verify the paste target, it copies the item for manual paste.
- **[Text Snippets](docs/snippets.md)** — File-backed templates with optional `keyword` triggers, opt-in `[snippets] auto-expand = true`, and dynamic placeholders (`{cursor}`, `{clipboard}`, `{selection}`, `{date ±N}`, `{date format="..."}`, `{time}`, `{uuid}`, `{argument}`).
- **Inline Answers & [Dictionary](docs/dictionary.md)** — Type `20% off 150`, `days until Christmas`, `5pm NYC in London`, `6'2" in cm`, `1 TB at 100 Mbps`, `#ff5733 to rgb`, or `define ephemeral` / `synonyms concise` directly in search. See [math](docs/math.md), [dates and time zones](docs/datetime.md), [units](docs/units.md), [calculator history](docs/calc_history.md), [number formatting](docs/numbers.md), and [dictionary & thesaurus](docs/dictionary.md).
- **Desktop & OS Utilities**:
  - **[Search App Menu Items](docs/menu_items.md)** (`builtin.menu-items`) — Search and trigger frontmost application menu bar items (macOS Accessibility).
  - **[Rich File Search & Quick Look](docs/FILE_SEARCH.md)** (`builtin.files`) — Native file search with Open, Reveal, Quick Look preview, Copy Path/Name, Duplicate, Compress to ZIP, and Move to Trash.
  - **[Uninstall Applications](docs/uninstaller.md)** (`builtin.uninstaller`) — Inspect app + user leftover sizes and safely move them to the OS Trash.
  - **[Contacts](docs/contacts.md)** (`builtin.contacts`) — Search local vCard (`.vcf`) contacts, inspect contact cards, copy details, email, or call.
  - **Camera / Mirror Check** (`builtin.camera`) — Run **Check Camera** to open a mirror preview before meetings (Photo Booth on macOS; `snapshot`/`cheese`/`guvcview`/`kamoso` on Linux) or **List Cameras** to inspect detected devices.
  - **[Emoji & Symbols + 2D Grid](docs/emoji.md)** (`builtin.emoji`) — Type `emoji ` in root search or open the 6-column **Browse Emoji Grid**.
  - **[Developer Tools & Color Picker](docs/dev.md)** (`builtin.dev`) — **Pick Color from Screen** eyedropper (macOS native / Linux Portal, `hyprpicker`, `xcolor`, `grabc`), 5-column Grid **Color Picker** with recent picks, plus JSON, Base64, URL, Cron, and UUID tools.
  - **[System Commands](docs/system-commands.md)** (`builtin.system`) — Lock Screen, Sleep, Sleep Display, Toggle Dark Mode, Toggle Hidden Files, Toggle Desktop Icons, Empty Trash, Eject Disks, Eject All Disks, Battery Status, Toggle Bluetooth, Toggle Wi-Fi, Switch Audio Input/Output, Volume Control, Process Killer, Confetti, and Diagnostics.
  - **[Screenshots & OCR](docs/screenshots.md)**, **[Focus Sessions](docs/focus.md)**, and **[Workspaces](docs/workspaces.md)**.
- **Productivity** — **[Calendar](docs/calendar.md)** (macOS EventKit, local `.ics`, opt-in HTTPS `.ics` feeds, Create Calendar Event Form, and verified meeting links), **[Browser Search](docs/browser.md)**, **[Translate](docs/translate.md)**, **[Git Repositories](docs/repositories.md)**, and **[Pipelines](docs/pipelines.md)**.
- **Hotkeys & Personalization** — Open [AeroCast Settings](docs/settings.md), [Manage Aliases & Hotkeys](docs/shortcuts.md) (standard chords, **Hyperkey** `hyper-k`, or **Meh** `meh-k`), [Theme Editor](docs/themes.md), or [Favorites](docs/favorites.md).
- **[Settings Sync & Encrypted Backups](docs/sync.md)** — Export/import passphrase-encrypted `.aerocast-backup` archives (`aerocast backup` CLI or launcher Form) and manually sync scoped config, snippets, and workspaces with Git (`[sync] include`).
- **[Extension Store](docs/store.md) & [Script Commands](docs/SCRIPT_COMMANDS.md)** — Review and install Script Commands and full Extension Packages from local or BLAKE3-pinned HTTPS catalogs.
- **One Config, Every Machine** — Maintain one `~/.aerocast.toml` with `[os.<family>]` overrides validated across macOS, Linux (Wayland layer-shell, GNOME Wayland, X11), and Windows.

---

## Essential Shortcuts

| Action | Default Shortcut |
|---|---|
| Toggle AeroCast | `Alt + Space` (customizable; supports `hyper-<key>`, `meh-<key>`, `double-shift`, `double-mod`, `double-alt`, `double-ctrl`) |
| Run primary action | `Enter` |
| Run secondary action | `Mod + Enter` |
| Open selected result’s Actions menu (bottom right) | `Mod + K` |
| Open AeroCast menu (bottom left) | `F10` |
| Open AeroCast Settings | `Mod + ,` |
| Assign a shortcut to the highlighted action | `F2` in Actions |
| Cycle list / grid filter (e.g. Clipboard types) | `Cmd + P` (macOS) / `Alt + P` (Linux & Windows) |
| Navigate list | `Up` / `Down` or `Ctrl + N` / `Ctrl + P` |
| Go back / clear query / dismiss | `Esc` |
| Open Clipboard History | Type `cb` and press Enter (when enabled) |
| Edit settings / reload config | Search for `AeroCast Settings` or `Reload Config` |

*(Where `Mod` is `Cmd` on macOS and `Ctrl` on Linux and Windows.)*

### Hotkey Syntax (`~/.aerocast.toml`)

Use [Settings → Shortcuts](docs/shortcuts.md) to bind a command or a secondary
action. On macOS, enable Clipboard History and [Todoist](docs/todoist.md) to
assign `⌃⌥⌘C` and `⌃⌥⌘T` for direct access. Choose **Both** in
[Keyboard Navigation](docs/settings.md#keyboard) for Ctrl+H/J/K/L and Ctrl+B/N/P/F.

```toml
[general]
hotkey = "double-shift" # or "alt-space", "double-mod", "double-alt", "double-ctrl"

[hotkeys]
"builtin.clipboard:history" = "mod-shift-v"
"builtin.files:search" = "hyper-k"      # canonicalizes to mod-ctrl-alt-shift-k
"builtin.dev:pick-color" = "meh-c"      # canonicalizes to ctrl-alt-shift-c
```

### Multi-Fallback Commands

Configure multiple fallback commands shown in order at the bottom of root search whenever you type a query:

```toml
[search]
fallback-commands = [
  "builtin.quicklinks:web-search",
  "builtin.quicklinks:github-search",
]
```

---

## Offline Unit Conversions

Type a conversion directly into the launcher using `in`, `to`, or `into` between units. Press **Enter** to copy the numeric value:

- `32 in Celsius` → `0 °C`
- `12 inches in feet` → `1 ft` (compact forms like `12in to ft` also work)
- `1 acre in square feet` → `43560 ft²`
- `36 km/h to m/s` → `10 m/s`
- `80 Mbps in MB/s` → `10 MB/s`

The [local conversion table](crates/cast-calc/src/units.rs) covers temperature, length, mass, area, volume, time, speed, angles, pressure, energy, power, force, frequency, torque, density, current, voltage, charge, storage, and transfer rates. Case distinguishes `Mb` from `MB`, `mW` from `MW`, and `kn` from `kN`.

## Currencies and Stocks

Prices default to `USD`. Change the display currency in `~/.aerocast.toml` and run `aerocast reload-config`:

```toml
[search]
default-currency = "GBP"
```

- Type `EUR`, `250 EUR`, or `250 EUR to JPY` for inline conversions.
- Open **Search Currencies** to search 30 bundled ECB reference currencies ([enable manual or daily refresh](docs/markets.md)).
- Open **Search Stocks** to query Yahoo Finance via `curl` for equities and crypto tickers.

---

## Architecture at a Glance

- **Pure Deterministic Microkernel (`cast-core`, `cast-plugin-api`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`):** `#![forbid(unsafe_code)]`, zero OS FFI, zero syscalls, and injected clocks owning `PluginRegistry`, query routing, ranking, navigation, clipboard privacy rules, and capability invariants (`I1`–`I11`).
- **Built-in Plugins (`cast-plugins-builtin`):** Tier-0 Rust providers implementing `cast-plugin-api` in-process.
- **Out-of-Process Extension Runtime (`cast-ext-host`):** Sandboxed Node.js, Bun, and Stdio worker supervisor with `@raycast/api` + `@aerocast/api` shim, RFC 7636 OAuth PKCE loopback server, default-deny capability guard, sanitized environment, and process-group isolation.
- **Native GPUI Overlay (`cast-ui`):** GPU-rendered UI over Metal (macOS), Vulkan (Linux Wayland/X11), and DirectX (Windows), driven strictly by declarative `ViewNode` snapshots.
- **Background Daemon + Thin CLI (`cast-daemon`, `cast-storage`, `cast-ipc`, `cast-cli`):** Background indexing, XChaCha20-Poly1305 encrypted SQLite storage (`store.db`), encrypted `.aerocast-backup` bundles, clipboard monitoring, and a `#![forbid(unsafe_code)]` CLI over local IPC.
- **Thin OS Backends (`cast-backend-*`):** Isolated platform FFI for hotkeys, app discovery, synthetic paste, clipboard capture/Vision OCR, menu bar enumeration, screen eyedropper, screen-lock key zeroization, and OS keychain integration.

---

## Documentation

- [Extension Runtime (`@raycast/api` & `@aerocast/api`)](./docs/extensions.md)
- [Extension Store](./docs/store.md) & [Script Commands](./docs/SCRIPT_COMMANDS.md)
- [Clipboard History](./docs/CLIPBOARD.md)
- [Text Snippets](./docs/snippets.md)
- [Calendar](./docs/calendar.md)
- [Connections experience](./docs/connections.md) and [direct OAuth connector architecture](./docs/oauth-connectors.md) (proposed)
- [Settings Sync & Encrypted Backups](./docs/sync.md)
- [System Commands](./docs/system-commands.md)
- [Search App Menu Items](./docs/menu_items.md)
- [Contacts](./docs/contacts.md)
- [Dictionary & Thesaurus](./docs/dictionary.md)
- [Uninstall Applications](./docs/uninstaller.md)
- [File Search](./docs/FILE_SEARCH.md) · [Emoji](./docs/emoji.md) · [Developer Tools](./docs/dev.md) · [Shortcuts & Hotkeys](./docs/shortcuts.md)
- [Product Requirements Document (PRD)](./PRD.md) & [Technical Design Document (TDD)](./TDD.md)
