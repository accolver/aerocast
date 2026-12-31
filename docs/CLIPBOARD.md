# Clipboard History (FR-4)

Enter pastes to the application active before opening AeroCast. If the target
cannot be verified or automatic paste is unavailable, the item is copied instead.
Use Cmd+Enter (Ctrl+Enter on Linux and Windows) to copy only. The `default-action = "copy"`
preference swaps those shortcuts. The source is the best available app at capture
time, which can differ from the writer for background copies.

The history list uses compact previews. Selecting an image requests a larger
preview (up to 896 × 512) from the private history worker. Moving away discards
the larger preview. Paste uses the stored PNG, not the preview.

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
recognize-types = true        # show link, color and file icons and link hosts
auto-ocr = true               # macOS Vision, for newly captured images
allow-unknown-source = true   # set false to require attributed owners (disables Wayland & macOS)
excluded-apps = ["com.example.PrivateEditor"]
```

`excluded-apps` merges additively with built-in password manager exclusions
(`1Password`, `Bitwarden`, `KeePassXC`, `Apple Passwords`, `Proton Pass`, `Dashlane`).
Use `allow-apps` to explicitly override defaults. Unknown keys or invalid types reject
the clipboard config (failing closed at startup or keeping the previous valid policy
on reload). Public IPC never exposes history or accepts history mutations, even when
`allow-cli-clipboard = true`.

In **Settings → Clipboard**, choose a preset or search for `retention 14`,
`max items 500`, `item size 5` or `total size 250`. Item sizes are in MB;
the individual limit cannot exceed the total. Type `clipboard +com.example.editor`
to exclude an application. Open the Excluded Apps actions to remove a custom
entry. Turning off automatic recognition of image text does not erase existing
OCR text or disable the explicit **Extract Text** action.

## Sequential paste

Bind **Paste Next Clipboard Item** and **Reset Clipboard Sequence** in the
shortcut editor or in `~/.aerocast.toml`:

```toml
[hotkeys]
"builtin.clipboard:paste-next" = "mod-shift-j"
"builtin.clipboard:reset-sequence" = "mod-shift-k"
```

Each successful paste (or fallback copy) advances from newest to oldest,
then wraps. Pins do not change this order. Reset, a new capture, deletion,
lock or reload restarts at the newest item. Reset never writes the clipboard.
Use the launcher or native hotkeys; direct CLI activation is disabled for
these two commands.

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

- **Windows**:
  - The native listener accepts Unicode text, file lists and supported PNG/DIB
    images. AeroCast checks clipboard owner and foreground application, skips
    private formats and honors `CanIncludeInClipboardHistory`. Use executable
    names such as `example.exe` in `excluded-apps`. The storage key is held
    in Windows Credential Manager with local-machine persistence.
  - **Paste**: AeroCast checks the original window, process and start time,
    then sends `Ctrl+V` only if the recipient and clipboard still match.
    If Windows denies focus or input, use `Ctrl+V` yourself.
  - **Image OCR**: see [Windows OCR setup](screenshots.md#windows) for the
    local Tesseract installation.
- **macOS**:
  - Captures via `NSPasteboard` change count, sensitivity marker checks, and Apple Keychain (`io.aerocast.master.v1` / `store`). Because macOS does not authenticate the clipboard writer, set `allow-unknown-source = true` (the default) to enable capture; the frontmost app name is stored best-effort and denylisted foreground apps or focus transitions veto capture. Writes attach `io.aerocast.self-echo`.
  - **Synthetic paste**: verifies the origin app PID and process start time, then dispatches `Cmd+V` via static AppleScript (`osascript`, requires **Accessibility** permission). If focus changed or permission is missing, falls back cleanly to copy-only (`Copied — press Cmd+V / Ctrl+V`).
- **Linux X11**:
  - Captures via XFixes `CLIPBOARD` owner notifications with `WM_CLASS` attribution and `TARGETS` checks. Writes use `xclip` (text fallback `xsel`).
  - **Paste**: copies the item and prompts you to press `Ctrl+V`. AeroCast cannot verify the recipient of simulated keys.
- **Linux Wayland**:
  - Captures via `ext-data-control` or `wlr-data-control` (first seat). Because Wayland exposes no source app identity, sensitivity markers (including KDE password hints) are enforced. Writes use `wl-copy`.
  - **Paste**: copies the item for manual `Ctrl+V`.
- **GNOME Wayland**: no clipboard watcher without a private Shell bridge.

Clipboard history never falls back to unacknowledged GPUI clipboard writes or X11
helpers on Wayland.

## Storage & Session Lock Lifecycle

- Encrypted SQLite storage (`store.db`) with WAL, `secure_delete = ON`, and `wal_checkpoint(TRUNCATE)` on deletion.
- Master key stored in the OS keychain (`io.aerocast.master.v1` / `store`), expanded with domain-separated BLAKE3 KDF subkeys; records are length-padded and encrypted with XChaCha20-Poly1305 AEAD. If the keychain is unavailable, history uses an isolated in-memory encrypted store (capped at 64 rows / 32 MiB ciphertext) that is never migrated to disk.
- Pinned items are capped at half the item quota and three-quarters of total ciphertext bytes; TTL eviction excludes pinned items and runs on open, access, capture, and every minute.
- On screen lock or system sleep (`logind` `LockedHint` + `PrepareForSleep` delay inhibitor on Linux; workspace session notifications on macOS), AeroCast advances the lock epoch, purges UI/worker mailboxes and queued history buffers (32 MiB cap), and zeroizes all in-memory keys and decrypted previews.
