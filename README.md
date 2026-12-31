<p align="center">
  <img src="./docs/assets/aerocast.svg" alt="AeroCast logo" width="96" height="96" />
</p>

<h1 align="center">AeroCast</h1>

**A fast, open-source, keyboard-driven command palette and launcher for macOS, Linux, and Windows.**

AeroCast uses Rust and [GPUI](https://github.com/zed-industries/gpui). Use it
on its own or alongside [AeroGrid](https://github.com/accolver/aerogrid) for tiling.

## Get started

1. [Install AeroCast or build from source](docs/install.md). Until there is a
   release for your platform, follow the [source instructions](docs/install.md#build-from-source).
2. Start **AeroCast** (`aerocast-daemon`). Press **Alt+Space**, type an app name
   or `20% off 150`, and press **Enter**. Try **Search Files** or **Search Windows**.
3. Open **AeroCast Settings → General → Setup & Diagnostics** to check desktop integration
   and enable optional features. If your desktop already uses Alt+Space, run
   `aerocast toggle` and choose another shortcut. `aerocast doctor` reports
   configuration and desktop problems.

On Windows, AeroCast finds both Start Menu shortcuts and packaged apps.
Use [Windows Search or browse a drive](docs/FILE_SEARCH.md), focus a
[window](docs/windows.md) or [restore a workspace](docs/workspaces.md).
See [Windows setup and checks](docs/windows-setup.md) for platform differences.

---

## What AeroCast Does

- **Launcher, Fuzzy Search & Multi-Fallback Commands** — Launch apps and commands with persisted frecency, and run any ordered list of fallback commands (`search.fallback-commands`) on non-empty queries.
- **[Extension Runtime (`@raycast/api` & `@aerocast/api`)](docs/extensions.md)** — Review each package and approve its exact contents before running it. The default isolation profile requires Linux, Node and Bubblewrap. On Windows and macOS, only approve trusted Node extensions: `--unsandboxed` gives them your account's permissions. [Review and approval instructions](docs/extensions.md#review-approve-and-test-a-package).
- **[Encrypted Clipboard History](docs/CLIPBOARD.md)** — Opt in with `[clipboard] enabled = true`, type `cb`, and cycle type filters (`Cmd+P` on macOS, `Alt+P` on Linux and Windows). If AeroCast cannot verify the paste target, it copies the item for manual paste.
- **[Text Snippets](docs/snippets.md)** — File-backed templates with optional `keyword` triggers, opt-in `[snippets] auto-expand = true`, and dynamic placeholders (`{cursor}`, `{clipboard}`, `{selection}`, `{date ±N}`, `{date format="..."}`, `{time}`, `{uuid}`, `{argument}`).
- **Inline Answers & [Dictionary](docs/dictionary.md)** — Type `20% off 150`, `days until Christmas`, `5pm NYC in London`, `6'2" in cm`, `1 TB at 100 Mbps`, `#ff5733 to rgb`, or `define ephemeral` / `synonyms concise` directly in search. See [math](docs/math.md), [dates and time zones](docs/datetime.md), [units](docs/units.md), [calculator history](docs/calc_history.md), [number formatting](docs/numbers.md), and [dictionary & thesaurus](docs/dictionary.md).
- **Desktop & OS Utilities**:
  - **[Search App Menu Items](docs/menu_items.md)** (`builtin.menu-items`) — Search and trigger frontmost application menu bar items (macOS Accessibility).
  - **[Rich File Search & Quick Look](docs/FILE_SEARCH.md)** (`builtin.files`) — Native file search with Open, Reveal, Quick Look preview, Copy Path/Name, Duplicate, Compress to ZIP, and Move to Trash.
  - **[Uninstall Applications](docs/uninstaller.md)** (`builtin.uninstaller`) — Inspect removable app files on supported Unix desktops or open Installed Apps on Windows.
  - **[Contacts](docs/contacts.md)** (`builtin.contacts`) — Search local vCard (`.vcf`) contacts, inspect contact cards, copy details, email, or call.
  - **Camera / Mirror Check** (`builtin.camera`) — Run **Open Windows Camera** or **Check Camera** on macOS or Linux to open a preview before meetings.
  - **[Emoji & Symbols + 2D Grid](docs/emoji.md)** (`builtin.emoji`) — Type `emoji ` in root search or open the 6-column **Browse Emoji Grid**.
  - **[Developer Tools & Color Picker](docs/dev.md)** (`builtin.dev`) — Sample a screen color, revisit recent picks, and work with JSON, Base64, URLs, cron and UUIDs.
  - **[System Commands](docs/system-commands.md)** (`builtin.system`) — Lock Screen, Sleep, Sleep Display, Toggle Dark Mode, Toggle Hidden Files, Toggle Desktop Icons, Empty Trash, Eject Disks, Eject All Disks, Battery Status, Toggle Bluetooth, Toggle Wi-Fi, Switch Audio Input/Output, Volume Control, Process Killer, Confetti, and Diagnostics.
  - **[Screenshots & OCR](docs/screenshots.md)**, **[Focus Sessions](docs/focus.md)**, and **[Workspaces](docs/workspaces.md)**.
- **Productivity** — **[Calendar](docs/calendar.md)** (macOS EventKit, local `.ics`, opt-in HTTPS `.ics` feeds, Create Calendar Event Form, and verified meeting links), **[Browser Search](docs/browser.md)**, **[Translate](docs/translate.md)**, **[Git Repositories](docs/repositories.md)**, and **[Pipelines](docs/pipelines.md)**.
- **Hotkeys & Personalization** — Open [AeroCast Settings](docs/settings.md), [Manage Aliases & Hotkeys](docs/shortcuts.md) (standard chords, **Hyperkey** `hyper-k`, or **Meh** `meh-k`), [Theme Editor](docs/themes.md), or [Favorites](docs/favorites.md).
- **[Settings Sync & Encrypted Backups](docs/sync.md)** — Export/import passphrase-encrypted `.aerocast-backup` archives (`aerocast backup` CLI or launcher Form) and manually sync scoped config, snippets, and workspaces with Git (`[sync] include`).
- **[Extension Store](docs/store.md) & [Script Commands](docs/SCRIPT_COMMANDS.md)** — Review bundled packages offline. Windows can install, update and remove Python commands from bundled or local catalogs. Linux and macOS also support extension packages and BLAKE3-pinned HTTPS catalogs.
- **One Config, Every Machine** — Maintain one `~/.aerocast.toml` with `[os.<family>]` overrides validated across macOS, Linux (Wayland layer-shell, GNOME Wayland, X11), and Windows.

---

## Essential Shortcuts

| Action | Default Shortcut |
|---|---|
| Toggle AeroCast | `Alt + Space` (customizable) |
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

Inside the launcher, `Mod` means `Cmd` on macOS and `Ctrl` on Linux and Windows.
For **global** config bindings, `mod` means Command, Super or the Windows key.

### Hotkey Syntax (`~/.aerocast.toml`)

Use [Settings → Shortcuts](docs/shortcuts.md) to bind a command or a secondary
action. On macOS, enable Clipboard History and [Todoist](docs/todoist.md) to
assign `⌃⌥⌘C` and `⌃⌥⌘T` for direct access. Choose **Both** in
[Keyboard Navigation](docs/settings.md#keyboard) for Ctrl+H/J/K/L and Ctrl+B/N/P/F.

```toml
[general]
hotkey = "alt-space" # choose a chord with a non-modifier key, e.g. "ctrl-space"

[hotkeys]
"builtin.clipboard:history" = "ctrl-alt-v"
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

Keep one launcher across desktops. Put behavior in `cast-core`, pass snapshots
and intents through `cast-protocol`, and keep native handles in the backends.
For example, the core chooses active shortcuts, resolves conflicts and rejects
stale presses. The daemon applies that plan through Carbon, Win32, X11 or a
desktop portal and returns registration results. Run `cargo run -p xtask -- verify-deps`
to check the boundaries across all targets.

- **Core and contracts (`cast-core`, `cast-plugin-api`, `cast-config`, `cast-cli-args`, `cast-calc`, `cast-script`, `cast-protocol`, `cast-platform`):** Plugin registration, query routing, ranking, navigation, clipboard privacy rules and platform interfaces.
- **Built-in Plugins (`cast-plugins-builtin`):** Tier-0 Rust providers implementing `cast-plugin-api` in-process.
- **Extension Runtime (`cast-ext-host`):** Supervises out-of-process workers. Package approval controls execution. Capability grants control access through AeroCast's API; they cannot restrict direct OS access by unsandboxed code.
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

## Contributing

Run `cargo test --workspace` and `cargo run -p xtask -- verify-deps` before
submitting changes. [Report a bug](https://github.com/accolver/aerocast/issues/new/choose)
with your OS, AeroCast version and a minimal reproduction. Omit clipboard
contents, credentials and personal paths. See [release checks](docs/releasing.md).

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
