# Clipboard history (FR-4)

History is **off by default**. Enable it explicitly in `~/.aerocast.toml`
and reload. Check `aerocast doctor` for sleep monitor and source availability.
Open the launcher, type `cb`, and choose **Clipboard History**. Type to filter
the private list by preview or source. Arrow keys update the preview. Enter
requests paste, Mod+Enter copies, and Mod+K opens actions including **View Full
Text**, **Paste as Plain Text**, pin/unpin, delete, and clear unpinned. The last
two use the launcher's Cancel-first confirmation and 500 ms dwell. Reopen to
refresh after capturing more items. The global `mod-shift-v` binding is not
registered by this prototype.

```toml
[clipboard]
enabled = true
max-items = 1000
max-item-mb = 10
max-total-mb = 250
retention-days = 30
allow-unknown-source = false # stricter than the default; disables Wayland and macOS capture
excluded-apps = ["com.example.PrivateEditor"]
```

`excluded-apps` adds to case-insensitive password manager defaults. Explicit
`allow-apps` overrides them. Explicit exclusions survive disabling the defaults.
Malformed clipboard tables, field types, array entries, and unknown clipboard
keys are rejected. An unreadable or invalid startup config disables capture;
a rejected reload keeps the previous validated policy. Disable
the plugin or `[clipboard] enabled` to stop watching and hide the command.
This does not erase existing ciphertext. Public IPC never returns history or
accepts history actions, including with `allow-cli-clipboard = true`.

## Platform behavior

`aerocast doctor` reports the watcher, unknown-source policy, and storage mode.
No item data or application names are included.

* macOS: NSPasteboard change count, marker checks, Apple Keychain. The
  clipboard owner is **unknown**, so strict `allow-unknown-source = false`
  still disables capture on macOS. Set `allow-unknown-source = true` to allow
  capture; when enabled, the frontmost app name is stored as a best-effort
  source label. A change of foreground PID/bundle between samples or during the
  read vetoes capture, as does a denylisted foreground app. A background writer
  and fast transitions between samples cannot be identified. The writer attaches
  `io.aerocast.self-echo`. Polling can miss rapid copies.
* Linux X11: XFixes CLIPBOARD owner notifications, owner WM_CLASS when
  present, TARGETS checks. Owners can omit or spoof their identity. Large
  INCR transfers are skipped. A replacement owner interrupts the old transfer
  and is processed on the existing subscription. Writes use `xclip` (text fallback `xsel`).
* Linux Wayland: ext-data-control or wlr-data-control, first seat. The MIME
  check and read use the same offer. **No source app is exposed**, so app
  exclusions cannot be enforced here. Default `allow-unknown-source = true`
  relies on sensitivity markers. Any KDE password hint is rejected regardless
  of value. Use `wl-copy` for writes. Linux helpers lack nonce tagging; the
  launcher uses its bounded, keyed, CRLF-normalized echo guard.
* GNOME Wayland: no watcher without a private Shell bridge. No bridge or
  session-bus clipboard fallback is shipped. No Windows backend exists here.
* Neither native backend advertises synthetic paste. Enter uses the copy
  fallback; paste manually in the target app. History stays open on failure.
  Success means NSPasteboard accepted the write or a native Linux helper
  exited successfully, not that the target consumed the paste. History never
  uses the unacknowledged GPUI fallback or X11 helpers on Wayland.

UTF-8 text, HTML fallback, local file URIs as paths, PNG, BMP and macOS TIFF
are supported. Text projections are plain text; RTF-only and remote URI
offers are skipped. Images are normalized to PNG under decode limits and use
a small RGB preview, not the shared GPUI image cache. Source and local-time
timestamp (without a timezone suffix) are shown with type/pin badges, not
native source icons.

## Storage and lifecycle

The dedicated serial worker opens the existing SQLite store. The OS credential
`io.aerocast.master.v1` / `store` holds the random master key (Secret Service
on Linux). The existing canary and domain-separated BLAKE3 keys authenticate
the key and encrypt padded records with XChaCha20-Poly1305. Payload, source,
preview, exact length and image envelope are inside ciphertext. UID, keyed
deduplication hash, padded size, timestamps and pin status remain visible.
Unavailable, missing or mismatched keys use a separate in-memory encrypted
store limited to 64 rows / 32 MiB of ciphertext. It is not migrated to disk.

Quota counts ciphertext bytes, not SQLite overhead or peak process memory.
Pins are limited to half the count and three quarters of bytes. Reducing a
limit below existing pins does not destroy them: unpin or delete to reclaim
space. TTL uses last copy time, excludes pinned items, and runs on open,
access, capture and every minute, with WAL truncation on deletion. Search
previews are capped at 4096 bytes each / 4 MiB total; larger histories share
the budget across all rows. Shortened previews can omit search terms or
thumbnails. Listing decrypts records serially to extract previews;
full text is fetched again for explicit display/copy. Busy queues can drop
captures. Queued history buffers share a 32 MiB budget, including encoded
image data; a single larger buffer cannot be queued even if `max-item-mb`
is higher. This limits queued sensitive bytes, not all allocator overhead.

Lock/sleep invalidates the session epoch and purges the mailbox and queued
history buffers independently of worker progress. A separate latest-control
slot prioritizes lock, unlock and reload over captures. Linux uses logind
LockedHint and holds a delay inhibitor through PrepareForSleep; macOS samples
the session dictionary and holds the synchronous workspace notification for
up to 1.8 s. The daemon waits up to 1.5 s for state and storage acknowledgement.
Capture stays disabled until monitoring is ready and stops on reported loss.
Unlock creates a fresh key session. The worker checks cancellation between
records and before mutations. A blocked keychain, SQLite, or OS call may
outlast the deadline. The macOS notification is not a system-wide inhibitor;
there is no guarantee against forced suspend or missed notifications.
Zeroizing buffers cover owned
keys, captures, previews, thumbnails and queued results, not all allocations
inside parsers, GUI rendering, system clipboard owners or third-party libraries.
Native desktop, suspend/resume, actual keychain prompts, GPU rendering and
clipboard-helper behavior still require interactive verification.

## Red / green record

Commands ran in the clipboard worktree via
`node /home/openchamber/packages/web/build/bin/heavy.cjs wait LABEL` then
`node /home/openchamber/packages/web/build/bin/heavy.cjs claim TICKET -- …`,
with `CARGO_TARGET_DIR=$PWD/target`, `CARGO_PROFILE_DEV_DEBUG=0`,
`RUST_FONTCONFIG_DLOPEN=1`, and `LIBRARY_PATH` and `LD_LIBRARY_PATH` both
`/tmp/opencode/cast-libs/usr/lib/x86_64-linux-gnu`.

* Red: `cargo test -j 3 --no-fail-fast -p cast-storage -p cast-config -p cast-plugins-builtin`
  exited 101. Retention returned 30 instead of 2; Linux lacked
  `com.apple.passwords`; the provider lookup failed; same-second eviction
  retained `first, second` instead of `third, second`.
* Red: `cargo test -j 3 --no-fail-fast -p cast-platform -p cast-storage`
  exited 101 (E0432, `cast_platform::clipboard` missing). The first daemon
  build also failed during wiring (E0433); the next multi-crate build
  reached the launcher test with `init_history` and `capture_history`
  missing (E0599).
* Green: `cargo test -j 3 --no-fail-fast -p cast-daemon -p cast-platform -p cast-core -p cast-config -p cast-storage -p cast-plugins-builtin -p cast-ui -p cast-backend-linux -p cast-backend-macos`
  passed 37 tests with one ignored latency benchmark. Includes real launcher
  intents with a mock desktop, rejection and stale query cases, image round
  trip, DB/WAL plaintext scans, ciphertext identity tampering, pin headroom,
  TTL boundary, same-second ordering, lock and guarded confirmation.
* Green: `cargo check -j 3 -p cast-backend-macos --target aarch64-apple-darwin`.
  This cross-check covers the AppKit adapter, not a linked macOS daemon.

### Independent review follow-up

* Red: `cargo test -j 3 --no-fail-fast -p cast-config -p cast-daemon -p cast-storage`
  exited 101: history was enabled by default, malformed settings were accepted,
  the explicit Bitwarden exclusion disappeared, typing during pin lost the
  update, and 1,027 retained rows yielded only 1,024 previews.
* Red: `cargo test -j 3 --no-fail-fast -p cast-daemon -p cast-storage -p cast-platform`
  exited 101 for the missing foreground policy, cancellation and queue APIs.
* Green: the nine-package test command above passed 48 tests with one ignored
  benchmark. Tests use mock desktops, memory-only keychains and isolated test
  databases. Coverage includes blocked-worker lock/unlock/reload, purge
  acknowledgement, unavailable monitoring, rejected writes, stable selection,
  unknown macOS ownership and interrupted X11 transfer events. The macOS
  backend cross-check also passed. No live clipboard or keychain was used.

### Clear / modal race

`cargo test -j 3 --no-fail-fast -p cast-daemon reconciliation` exited 101
before the fix. Five cases failed: a reopened panel, a second confirmation,
an already visible full detail, a delayed detail, and a full Brain channel
(delivery timeout). The worker had already cleared the test database.

Mutations now reserve bounded reply capacity before storage work. If no
slot is available the launcher reports busy and the mutation is not started.
Only the delivery relay waits on Brain capacity. Applying a result to the
original private frame dismisses dependent modals and details, invalidates
late previews, and filters the replacement rows using the current query.
If the refresh fails after deletion the old rows are discarded. The test
suite also checks that a blocked reply cannot delay purge or reopen history.
Green: `cargo test -j 3 --no-fail-fast -p cast-daemon -p cast-core` passed
22 tests, including all six race regressions, with one latency benchmark ignored.
