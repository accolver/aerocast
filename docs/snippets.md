# Text snippets (FR-5B)

Create `~/.config/aerocast/snippets.toml` as UTF-8 text. Each `[[snippets]]`
table needs a unique, stable `id`, a searchable `name` and nonempty `text`:

```toml
[[snippets]]
id = "meeting"
name = "Meeting notes"
text = """
{date} {time}
Topic: {clipboard}
Notes: {cursor}
"""

[[snippets]]
id = "thanks"
name = "Thank you"
text = "Thank you, {cursor}!"
```

For `{clipboard}` reads, explicitly enable clipboard access in
`~/.aerocast.toml`. The clipboard history integration changes the default to
`false`. This setting also enables clipboard history in that integration;
templates without `{clipboard}` do not require it.

```toml
[clipboard]
enabled = true
```

Run `aerocast reload-config` or restart the daemon. Search for the name, ID
or “snippet”, select the entry and press **Enter**. Entries using the clipboard
are labeled. The template body does not appear in the search catalog.

* `{date}` and `{time}` use one local timestamp at expansion, in `YYYY-MM-DD`
  and 24-hour `HH:MM:SS` format.
* `{clipboard}` requests current plain text once on activation on **Linux X11**.
  Substitutions are literal, even if they contain braces. Disabled clipboard
  access, missing attribution, excluded apps, sensitive formats, file offers,
  timeout or oversize data abort the action. On Wayland (including XWayland)
  and macOS this token fails with “Clipboard text unavailable” because the
  backend cannot verify the source. The clipboard is left unchanged on failure.
  Other templates work without a clipboard read.
* `{cursor}` marks the desired insertion point. Use it at most once. Copy
  omits the marker and shows how many left-arrow presses follow paste,
  counting Unicode grapheme clusters. A marker inside a cluster after
  substitution aborts the action. Editors may navigate differently.
* Other braces and unknown placeholders are literal. No background keyword
  listener is installed.

The Linux and macOS backends currently use copy with a visible HUD: press
**Esc**, then **Ctrl+V** or **Cmd+V** in your editor. On a paste-capable
backend, automatic paste requires a captured, distinct origin with process
identity and no required caret movement. Native paste injection and automated
caret navigation are unavailable on the current backends. There is no native
Windows daemon backend in this workspace.

“Copied” means the native backend reported success. If the backend cannot
write, the launcher tries a focused GPUI write. “Copy requested” appears only
after submission; GPUI cannot confirm OS acceptance. A subsequent interaction,
hide, lock or reload can cancel queued work. An OS call already in progress
cannot be recalled.

To change location, set this in `~/.aerocast.toml` (OS overrides also work):

```toml
[snippets]
file = "~/dotfiles/snippets.toml"
```

Disable indexing with `[plugins."builtin.snippets"]` and `enabled = false`.
Missing files yield an empty catalog. Invalid files yield a generic daemon
warning and no snippets at startup. On reload they reject the entire staged
configuration, keeping the previous live catalog. Use a regular file up to 1 MiB
and 1,024 entries. IDs are 1–128 ASCII letters, digits, `.`, `_` or `-`;
names are nonblank, with no controls, up to 256 UTF-8 bytes. Unknown fields,
duplicate IDs, NULs, and empty or marker-only bodies are invalid. Expansion
is capped at 1 MiB. Files are plaintext.

### X11 clipboard limits

The reader uses the X11 `CLIPBOARD` selection, not `PRIMARY`, the active
window or history. It requires XFixes and a selection owner with a complete
`WM_CLASS` (two nonempty ASCII fields, at most 1 KiB together). Both fields
are checked against the configured exclusions before requesting `TARGETS`.
The reader rechecks the window ID and both fields before and after the text
transfer and rejects selection changes. The activation and lock checks also
run after blocking steps, before requesting text, and before retrieving its
bytes. Dismissing the launcher or locking while `TARGETS` is pending prevents
the text request. A request already sent cannot be recalled; if cancellation
occurs during conversion, the reader skips the subsequent property fetch.
Attribution is required even if
history allows unknown sources. `WM_CLASS` is client-supplied, not authenticated;
an intermediary clipboard manager may be the owner instead of the original
application. Owners without a usable class are rejected.

The entire offer must contain only recognized plain-text or X11 conversion
targets (at most 128 targets). The reader prefers `UTF8_STRING`, then UTF-8
`text/plain`, then unqualified `text/plain` if it decodes as UTF-8. A private
marker, unknown format, file list, image or HTML representation disqualifies
the whole offer, even if text is also available. Incremental (`INCR`),
truncated, empty, NUL-containing and invalid UTF-8 results are rejected.
There is no raw GPUI read or file-to-path conversion.

The cap is the smaller of the policy limit and 1 MiB. One absolute deadline
(at most two seconds) covers connection, metadata and transfer. If a blocking
X server call outlives it, the result is discarded. At most one such helper
thread can remain blocked; further reads fail until it exits or the daemon
restarts. The daemon checks the returned capture and bounds its wait separately.

## Verification record

Linux, worktree-local `target`, `CARGO_PROFILE_TEST_DEBUG=0`, native library
paths and `RUST_FONTCONFIG_DLOPEN=1`, via `heavy.cjs wait` / `claim`:

* Red: `cargo test -q -j 3 -p cast-plugins-builtin --test snippets` failed
  all four cases. The demo provider returned rows for missing/invalid files,
  accepted foreign keys, and the config reader ignored invalid paths.
* Red: `cargo test -q -j 3 -p cast-plugins-builtin --test snippet_expansion`
  failed with E0432 (no `cast_plugins_builtin::snippets` module).
* Red: `cargo test -j 3 -p cast-daemon snippets` returned the DuckDuckGo
  fallback for `ZyxSnippet` instead of the configured entry.
* Green: `cargo test -j 3 -p cast-config -p cast-plugin-api -p cast-plugins-builtin -p cast-core -p cast-ui -p cast-daemon --no-fail-fast`
  passed 37 tests, including 16 snippet tests, with one ignored latency test.
  The launcher tests exercise catalog search, activation, worker callbacks,
  the UI mailbox and mock backend. No desktop session or native paste was
  exercised.

### Adversarial review follow-up

* Red: `cargo test -j 3 -p cast-plugins-builtin -p cast-ui -p cast-daemon --no-fail-fast snippets`
  failed six tests: unfiltered UI input, stale queued writes/pastes after hide,
  query change and reactivation, a queued UI copy surviving hide, conflicting
  feedback, invalid reload acceptance, and cursor splitting a grapheme.
* Red: `cargo test -j 3 -p cast-daemon snippets_revalidate` also reproduced
  stale copy and paste when another worker hid the launcher. After revocation
  was added, an older test timed out waiting for a cancelled callback; it now
  synchronizes on worker completion instead.
* Green: `cargo test -j 3 -p cast-platform -p cast-core -p cast-plugins-builtin -p cast-ui -p cast-daemon --no-fail-fast`
  passed 39 tests (23 snippet tests), one latency test ignored. The mock
  provider covers verified input and rejected captures. A deliberately busy
  clipboard lane verifies timeout and rejection of late reads.

### Native X11 reader

* Red: `cargo test -j 3 -p cast-backend-linux x11_snippet` against the
  unavailable reader failed five tests (success, owner checks, mixed offers,
  ownership changes and wire validation); the no-access case passed.
* Green: `cargo test -j 3 -p cast-backend-linux -p cast-daemon --no-fail-fast snippet`
  passed eight backend tests and twelve daemon tests. Mock transport tests
  include byte/target limits and a blocked exchange. No real X server,
  desktop clipboard or native paste was exercised.

### In-flight cancellation regression

* Red: `cargo test -j 3 -p cast-backend-linux x11_snippet_cancel` failed
  both delayed-response tests with “retrieved text after cancellation”.
* Green: `cargo test -j 3 -p cast-backend-linux -p cast-daemon --no-fail-fast snippet`
  passed 10 backend and 13 daemon tests. The mock transport pauses at
  `TARGETS` and at payload notification. The daemon test verifies dismissal
  and immediate lock-epoch revocation before the Brain processes the lock.
