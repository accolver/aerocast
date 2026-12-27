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

## Scope and limits

- Linux searches the home directory via `/usr/bin/fd` or `/usr/bin/fdfind`
  (literal, case-insensitive full-path matching; normal ignore rules apply).
  Without either, `/usr/bin/find` uses an escaped `-ipath` pattern, prunes
  hidden entries and does not apply Git ignore files. No Baloo or Tracker
  installation is required. Directories can also appear.
- macOS uses `/usr/bin/mdfind -0` and the Spotlight filename index. For queries
  containing `/`, it searches the final component and checks the returned
  full paths case-insensitively before applying the row limit. Results depend
  on indexing and access permissions. Broad queries can exceed the scan cap.
- This checkout has no Windows platform backend. There is no Windows Search
  implementation here.
- Results are in native order, up to 50 rows. Blank input starts no process.
  The worker allows 1,024 query bytes, 4,096 bytes per record, 4 MiB of stdout
  and five seconds per process. Invalid UTF-8, nonabsolute, control, ambiguous
  trailing whitespace and bidi-spoofed paths are omitted. A missing executable,
  nonzero exit before the row limit, timeout or malformed framing produces a
  search error. Native tools receive arguments directly; search text can be
  visible in the local process list.

## Lifecycle

`PushSearch` opens a provider-owned list. A dedicated thread coalesces edits
for 60 ms with at most one pending job. The platform adapter checks cancellation
while reading stdout and kills/reaps the child on cancellation or early return.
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
4. Reload with the plugin disabled and verify the command disappears.

## Test record

The test-only commit `c60fd1b` was run from an archive of that commit in the
worktree's ignored `target/red` directory. `cargo test --offline -j 3 -p PACKAGE
--quiet` failed for each of these packages:

- `cast-file-search`: E0425/E0433, missing `fd`, `spotlight`, `run`, `linux`
  and command type (12 compile errors).
- `cast-plugins-builtin`: both new tests failed at `expect("files provider")`;
  the four existing tests passed.
- `cast-daemon`: E0609 on both accesses to the absent mock `files` field.
