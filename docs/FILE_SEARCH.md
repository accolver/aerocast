# Search Files (`builtin.files:search`)

Choose **Search Files** in the launcher, then type part of a name or path.
You can also search from the main launcher with `[search]` → `include-files = true`
(the default). Up/Down selects a row. Cmd/Ctrl+Enter copies the absolute path.

- **Search Files:** Enter opens the selected file or folder with the OS default
  handler. Escape dismisses a panel first, clears the query next, then returns
  to the previous root query.
- **Root Search:** Enter opens a file. On a folder, Enter or Tab completes the
  path and lists its contents. Type to narrow the list, or press Enter again
  without editing or moving the selection to open the completed folder in the
  file manager. The action panel's **Open** action opens it directly. On macOS
  and Linux, folders ending in `.app` open directly.
- **Direct browsing:** Type `~` for your home folder, `~/Doc` to narrow its
  entries, or an absolute path. An exact directory lists its contents even
  without a trailing separator. A partial name matches prefixes first, then
  substrings; folders come first within each group. Windows accepts `~\Doc`,
  `D:\Work\rep` and `D:/Work/rep`. A drive letter and colon (`D:`) browse
  that drive's root. Linux and macOS accept paths such as `/usr/local/`.

To remove the command and its root results, set:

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
Typing a dot prefix while browsing explicitly requests dotfiles. Windows also
checks the hidden file attribute. Showing hidden files does not disable native
ignore rules or add files to a system index.

Windows accepts drive-qualified paths and either slash style in these lists.
Use literal TOML strings to keep backslashes, for example:

```toml
[plugins."builtin.files".preferences]
scopes = '~\Documents;D:\Work'
ignores = 'node_modules;*.tmp;D:\Work\Archive'
```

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
- Windows searches the user profile by default. It queries the Windows Search
  index through WinRT for file and folder names and checks literal, case-insensitive
  name or path matches. A quick directory scan also includes top-level matches.
  If a scope is incompletely indexed or the index is unavailable, a cancellable
  breadth-first scan covers up to 24,000 entries in 250 ms across fallback scopes.
  This can miss deep or unindexed items. Narrow the scope or browse directly to
  find them. The walk skips symlinks and junctions. UNC paths, device names,
  alternate data streams and drive-relative paths such as `C:notes` are unsupported.
  Opening uses the Windows shell with the selected path, without a command line.
  **Compress to ZIP** uses the system `tar.exe` when available. **Move to
  Recycle Bin** is restricted to local items inside the user profile on
  fixed drives. AeroCast rejects hidden, system and reparse-point entries
  and keeps the shell's warnings enabled.
- Search Files shows up to 50 results. Root Search asks for up to 12 file
  results for ordinary queries and 50 for path browsing. Matching folders can
  appear ahead of files. The browser scans up to 500 entries, or 2,000 when
  narrowing by name. Blank input starts no search. The query limit is 1,024
  UTF-8 bytes and the path limit is 4,096 bytes. Nonabsolute, invalid Unicode,
  control, ambiguous trailing whitespace and bidi-spoofed paths are omitted.
- On Linux and macOS, the worker limits each process to 4 MiB of stdout and
  five seconds. Tools receive arguments directly; search text can be visible
  in the local process list. Windows uses no search subprocess. It allows
  650 ms for indexed queries and up to two seconds for the whole request.

## Lifecycle

`PushSearch` opens a provider-owned list. A dedicated thread coalesces edits
with at most one pending job. On Windows, the worker cancels pending WinRT
operations and checks for cancellation between filesystem entries. A stalled
system call retains one of four worker slots until it returns.
On Linux and macOS, the platform adapter checks cancellation while reading
stdout and stops the child on cancellation or early return.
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
   Allow Spotlight or Windows Search to index them where applicable.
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
5. In Root Search, type a partial folder name, select the folder, and press
   Enter twice. Confirm the first press lists its contents and the second
   opens the folder. Repeat in Search Files and confirm a single Enter opens it.
6. On Windows, try both slash styles, a hidden file and a mixed-case exclusion.
   Search an unindexed test folder with a small directory tree and confirm a
   partial name still finds the file. Change queries mid-search and check that
   only current results appear.
7. Reload with the plugin disabled and verify the command disappears.
