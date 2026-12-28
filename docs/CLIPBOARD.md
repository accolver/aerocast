# Clipboard History (FR-4)

Clipboard history is **off by default**. Opt in explicitly in `~/.aerocast.toml` and
reload AeroCast, then check `aerocast doctor` for sleep monitor and watcher status.

```toml
[clipboard]
enabled = true
max-items = 1000
max-item-mb = 10
max-total-mb = 250
retention-days = 30
default-action = "paste"      # "paste" (default) or "copy"
allow-unknown-source = true   # set false to require attributed owners (disables Wayland & macOS)
excluded-apps = ["com.example.PrivateEditor"]
```

`excluded-apps` merges additively with built-in password manager exclusions
(`1Password`, `Bitwarden`, `KeePassXC`, `Apple Passwords`, `Proton Pass`, `Dashlane`).
Use `allow-apps` to explicitly override defaults. Unknown keys or invalid types reject
the clipboard config (failing closed at startup or keeping the previous valid policy
on reload). Public IPC never exposes history or accepts history mutations, even when
`allow-cli-clipboard = true`.

## Usage, Type Filters & Actions

Open AeroCast, type `cb` (or press your configured `builtin.clipboard:history` hotkey),
and open **Clipboard History**:

- **Search**: type to filter by preview text, source application, or extracted image OCR text.
- **Type Filters**: cycle between **All Types**, **Text**, **Images**, **Links**, **Colors**,
  and **Files** with **`Cmd+P`** (macOS) or **`Alt+P`** (Linux/Windows), or click the
  filter pill in the search header.
- **Primary / Secondary Action**:
  - When `default-action = "paste"` (default): **Enter** pastes into the origin app; **`Mod+Enter`** copies.
  - When `default-action = "copy"`: **Enter** copies; **`Mod+Enter`** pastes.
- **Action Panel (`Mod+K`)**:
  - Text, Link, Color, and File items: **Paste**, **Copy**, **Paste as Plain Text**, **View Full Text**, **Pin / Unpin**, **Delete Item**, **Clear Unpinned History**.
  - Image items: **Paste**, **Copy**, **Extract Text (OCR)**, **Pin / Unpin**, **Delete Item**, **Clear Unpinned History**.
  - Destructive actions (**Delete Item**, **Clear Unpinned History**) require Cancel-first confirmation with a 500 ms dwell.

## Rich Previews & Image OCR

The preview pane automatically classifies and renders:

- **Images**: crisp PNG/JPEG thumbnails (up to 512×512) with pixel dimensions and any extracted OCR snippet. Decoded GPU preview images are purged and zeroized on hide or session lock.
- **Colors**: `#RGB`, `#RRGGBB`, `#RRGGBBAA`, `rgb()`/`rgba()`, and `hsl()`/`hsla()` swatches with HEX, RGB, and HSL readouts (plus a swatch badge in the list).
- **Links**: HTTP/HTTPS URL preview with a sanitized hostname tag accessory in the list row.
- **Files**: local file/directory metadata preview and inline image preview for local PNG/JPEG paths (up to 8 MiB).
- **Plain Text**: full text preview with character and word counts.

**Image OCR**: On **macOS**, captured PNG, BMP, and TIFF clipboard images automatically
run on-device **Vision.framework (`VNRecognizeTextRequest`)** OCR during capture.
Recognized text is stored inside the encrypted preview envelope (within the 4 KiB
preview budget, up to 1,536 bytes), making copied screenshots searchable by their text
and visible in the preview pane.

## Synthetic Paste & Platform Behavior

`aerocast doctor` reports the active watcher, unknown-source policy, and storage mode
without exposing item contents or app names.

- **macOS**:
  - Captures via `NSPasteboard` change count, sensitivity marker checks, and Apple Keychain (`io.aerocast.master.v1` / `store`). Because macOS does not authenticate the clipboard writer, set `allow-unknown-source = true` (the default) to enable capture; the frontmost app name is stored best-effort and denylisted foreground apps or focus transitions veto capture. Writes attach `io.aerocast.self-echo`.
  - **Synthetic paste**: verifies the origin app PID and process start time, then dispatches `Cmd+V` via static AppleScript (`osascript`, requires **Accessibility** permission). If focus changed or permission is missing, falls back cleanly to copy-only (`Copied — press Cmd+V / Ctrl+V`).
- **Linux X11**:
  - Captures via XFixes `CLIPBOARD` owner notifications with `WM_CLASS` attribution and `TARGETS` checks. Writes use `xclip` (text fallback `xsel`).
  - **Synthetic paste**: verifies frontmost app identity when available and sends `Ctrl+V` via `xdotool`; falls back to copy-only if `xdotool` is unavailable or focus changed.
- **Linux Wayland**:
  - Captures via `ext-data-control` or `wlr-data-control` (first seat). Because Wayland exposes no source app identity, sensitivity markers (including KDE password hints) are enforced. Writes use `wl-copy`.
  - **Synthetic paste**: sends `Ctrl+V` via `wtype` when available, falling back to copy-only otherwise.
- **GNOME Wayland**: no clipboard watcher without a private Shell bridge.

Clipboard history never falls back to unacknowledged GPUI clipboard writes or X11
helpers on Wayland.

## Storage & Session Lock Lifecycle

- Encrypted SQLite storage (`store.db`) with WAL, `secure_delete = ON`, and `wal_checkpoint(TRUNCATE)` on deletion.
- Master key stored in the OS keychain (`io.aerocast.master.v1` / `store`), expanded with domain-separated BLAKE3 KDF subkeys; records are length-padded and encrypted with XChaCha20-Poly1305 AEAD. If the keychain is unavailable, history uses an isolated in-memory encrypted store (capped at 64 rows / 32 MiB ciphertext) that is never migrated to disk.
- Pinned items are capped at half the item quota and three-quarters of total ciphertext bytes; TTL eviction excludes pinned items and runs on open, access, capture, and every minute.
- On screen lock or system sleep (`logind` `LockedHint` + `PrepareForSleep` delay inhibitor on Linux; workspace session notifications on macOS), AeroCast advances the lock epoch, purges UI/worker mailboxes and queued history buffers (32 MiB cap), and zeroizes all in-memory keys and decrypted previews.
