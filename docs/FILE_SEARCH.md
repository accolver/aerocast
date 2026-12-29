# Search Files (`builtin.files:search`)

Choose **Search Files** in the launcher, then type a name or a path fragment.
Up/Down selects a row. Enter opens it with the OS default handler, and
Cmd/Ctrl+Enter copies its absolute path. The action panel exposes both actions.
Escape dismisses a panel first, clears the query next, then returns to the
previous root query. To remove the command, set:

```toml
[plugins."builtin.files"]
enabled = false
```

## Search inside files on macOS

Both content settings are off by default. In Settings, type either command
and press Enter. Use `false` instead of `true` to turn it off.

- `File Search Contents true` includes text matches in **Search Files**.
- `File Search Root Contents true` includes text matches in the main launcher
  when file results are enabled (`[search]` → `include-files = true`).

For plain queries, AeroCast asks Spotlight for matching names or indexed
text in the same request. It keeps no separate content index. Results depend
on Spotlight coverage, file type and access permissions. A file matching both
appears once. Queries containing `/` still match paths only. Both settings
use the same folders, exclusions and hidden-file rules below.

## Scope and limits

In Settings, type `File Search Scopes ~/Documents;~/Projects` to replace
the search roots, or `File Search Scopes reset` to restore native defaults.
Use `File Search Ignores node_modules;*.tmp;~/Projects/Archive` to exclude
exact file or folder names, suffixes and absolute subtrees. Enter `File Search
Show Hidden true` to include dotfiles. The same settings in `~/.aerocast.toml`:

```toml
[plugins."builtin.files".preferences]
scopes = "~/Documents;~/Projects"
ignores = "node_modules;*.tmp;~/Projects/Archive"
show-hidden = "true"
search-contents = "true"
root-search-contents = "false"
```

Each list accepts up to 16 semicolon-separated entries. Roots must be
absolute or start with `~/`. Scope and ignore checks apply to displayed paths,
including direct browsing; they are search filters, not filesystem permissions.
Typing a dot prefix while browsing still explicitly requests hidden entries.
Showing hidden files does not disable native ignore rules or add files to
Spotlight's index.

Default behavior:

- Linux searches the home directory via `/usr/bin/fd` or `/usr/bin/fdfind`
  (literal, case-insensitive full-path matching; normal ignore rules apply).
  Without either, `/usr/bin/find` uses an escaped `-ipath` pattern, prunes
  hidden entries and does not apply Git ignore files. `find -H` follows a
  symlinked home directory but not nested symlinks. No Baloo or Tracker
  installation is required. Directories can also appear.
- macOS uses `/usr/bin/mdfind -0` and the Spotlight index. For queries
  containing `/`, it searches the final component and checks the returned
  full paths case-insensitively before applying the row limit. Results depend
  on indexing and access permissions. Broad queries can exceed the scan cap.
- This checkout has no Windows platform backend. There is no Windows Search
  implementation here.
- Results are in native order, up to 50 rows. Blank input starts no process.
  The worker allows 1,024 query bytes, 4,096 bytes per record, 4 MiB of stdout
  and five seconds per process. Invalid UTF-8, nonabsolute, control, ambiguous
  trailing whitespace and bidi-spoofed paths are omitted before counting rows.
  Oversized edits clear the list before being copied into state. A missing executable,
  nonzero exit before the row limit, timeout or malformed framing produces a
  search error. Native tools receive arguments directly; search text can be
  visible in the local process list.

## Lifecycle

`PushSearch` opens a provider-owned list. A dedicated thread coalesces edits
for 60 ms with at most one pending job. The platform adapter checks cancellation
while reading stdout and stops the child on cancellation or early return.
The search thread waits up to 100 ms for cleanup; a longer wait continues on
the process runtime so the next query can run. A process retains its slot until
reaped. If eight searches are still outstanding, new requests fail promptly
instead of spawning more children.
Only a matching session, frame, query generation and lock epoch may finish a
loading list, once. Edits immediately invalidate the old selection. Item IDs
include the query generation; the Brain resolves actions against its current
payloads rather than accepting paths from UI intents. Reload and lock invalidate
worker revisions. Only command usage enters frecency; result paths are ephemeral.
An already dispatched OS open cannot be recalled.

## Manual verification on a desktop

1. Create two visible files named `test note.txt` in different home subfolders.
   On macOS allow Spotlight to index them.
2. Open Search Files and type `test note`. Confirm both paths, then narrow with
   a parent folder name and `/test note`. Copy and compare the selected path.
3. Search again and press Enter. Verify the system handler opens the selected
   file. Repeat while changing the query rapidly, then Escape twice. No late
   results should replace the root list.
4. On macOS, put a unique word inside both files, but not in either name.
   After Spotlight indexes them, enable only **File Search Contents**. Verify
   the word finds both files in Search Files and neither in Root Search.
   Reverse the toggles and confirm the reverse behavior. Limit the scope
   to one folder and verify only its file appears.
5. Reload with the plugin disabled and verify the command disappears.

## Test record

The test-only commit `c60fd1b` was run from an archive of that commit in the
worktree's ignored `target/red` directory. `cargo test --offline -j 3 -p PACKAGE
--quiet` failed for each of these packages:

- `cast-file-search`: E0425/E0433, missing `fd`, `spotlight`, `run`, `linux`
  and command type (12 compile errors).
- `cast-plugins-builtin`: both new tests failed at `expect("files provider")`;
  the four existing tests passed.
- `cast-daemon`: E0609 on both accesses to the absent mock `files` field.

Review regressions initially failed for 50 rejected bidi paths exhausting the
row budget, a symlinked home returning no results, and a 1,026-byte edit entering
state. `cargo test --offline -j 3 -p cast-file-search stalled_reap` also failed
with `cleanup blocked the search worker: Timeout` using a deferred wait.
The queued Open regression passed immediately: holding the action lane until
lock or reload invalidation prevented dispatch in both cases.

Linux green run (45 passed, one ignored latency benchmark), using the worktree
target, `CARGO_PROFILE_TEST_DEBUG=0`, `RUST_FONTCONFIG_DLOPEN=1` and the local
XKB/XCB library directory in `LIBRARY_PATH` and `LD_LIBRARY_PATH`:

```sh
cargo test --offline -j 3 --no-fail-fast -p cast-file-search -p cast-core \
  -p cast-platform -p cast-plugin-api -p cast-plugins-builtin -p cast-daemon \
  -p cast-backend-linux -p cast-backend-macos
```

This exercised GNU `find` on disk, command construction for `fd` and `mdfind`,
and launcher intents, effects and workers with a mock desktop. No GPUI desktop,
live `fd` or macOS Spotlight session was exercised.
