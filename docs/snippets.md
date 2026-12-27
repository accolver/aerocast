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

Run `aerocast reload-config` or restart the daemon. Search for the name, ID
or “snippet”, select the entry and press **Enter**. Entries using the clipboard
are labeled. The template body does not appear in the search catalog.

* `{date}` and `{time}` use one local timestamp at expansion, in `YYYY-MM-DD`
  and 24-hour `HH:MM:SS` format.
* `{clipboard}` reads current text once, on activation, via the visible GPUI
  launcher. The result is literal, even when it contains placeholders.
  Unavailable/non-text clipboard data aborts the action. This is an explicit
  read independent of clipboard history; GPUI does not supply source-app or
  concealed-format filtering. The expanded text replaces the system clipboard.
* `{cursor}` marks the desired insertion point. Use it at most once. Copy
  omits the marker and shows how many left-arrow presses follow paste,
  counting Unicode grapheme clusters. Editors may navigate differently.
* Other braces and unknown placeholders are literal. No background keyword
  listener is installed.

The Linux and macOS backends currently use copy with a visible HUD: press
**Esc**, then **Ctrl+V** or **Cmd+V** in your editor. On a paste-capable
backend, automatic paste requires a captured, distinct origin with process
identity and no required caret movement. Native paste injection and automated
caret navigation are unavailable on the current backends. There is no native
Windows daemon backend in this workspace.

To change location, set this in `~/.aerocast.toml` (OS overrides also work):

```toml
[snippets]
file = "~/dotfiles/snippets.toml"
```

Disable indexing with `[plugins."builtin.snippets"]` and `enabled = false`.
Missing files yield an empty catalog. Invalid files yield a generic daemon
warning and no snippets, including on reload. Use a regular file up to 1 MiB
and 1,024 entries. IDs are 1–128 ASCII letters, digits, `.`, `_` or `-`;
names are nonblank, with no controls, up to 256 UTF-8 bytes. Unknown fields,
duplicate IDs, NULs, and empty or marker-only bodies are invalid. Expansion
is capped at 1 MiB. Files are plaintext.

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
