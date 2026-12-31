# Search Git Repositories

Open **Search Git Repositories** in AeroCast to browse local working trees.
Type part of a name or path to filter, ignoring case. Exact names rank above
prefixes, other name matches, and path matches. **Enter** opens the editor;
**Mod+Enter** opens a terminal. The action menu also offers **Open in File
Manager** and **Copy Path**.

In `~/.aerocast.toml`, set string preferences under the plugin override:

```toml
[plugins."builtin.repositories"]
enabled = true

[plugins."builtin.repositories".preferences]
roots = "~/Projects,~/Developer,/opt/team projects"
max-depth = "3"
editor = "code"
terminal = "kitty"
```

`roots` replaces the defaults (`~/Projects`, `~/Developer`, `~/Code`, `~/src`,
`~/repos`, `~/work`). Use absolute or `~/` paths separated by commas,
semicolons or newlines. The filesystem root is excluded. Depth starts at zero
for each configured root, defaults to 3 and is capped at 8.

Use a single executable name or absolute executable path, without flags or
shell syntax. The editor (default `code`) receives the absolute project path
as one argument. A configured terminal starts in the project directory with
no arguments. Omit `terminal` for Terminal on macOS or `x-terminal-emulator`
on Linux. Windows starts Windows PowerShell without a profile in the selected
directory. Copied Git commands use PowerShell quoting. The default editor
checks the standard user and system VS Code locations. For other editors and
terminals, configure an `.exe` path, not a `.cmd` or `.bat` wrapper.

Discovery checks for a `.git` directory or regular file, without running Git
or reading remotes. It stops descending at a match. Add a nested repo as
another root to include it. Hidden directories, child symlinks, `node_modules`,
`target`, `vendor`, `build`, `dist` and unreadable entries are skipped.

Each search checks for cancellation and stops after 32 roots, 4,096 directories,
32,768 directory entries or a 400 ms scan budget, checked between filesystem
operations. Results may be partial; narrow the roots for large trees. The
view requests 50 results; the provider caps requests at 100.
