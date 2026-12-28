# Search App Menu Items

Search and trigger menu bar items in the currently frontmost application using
`builtin.menu-items`.

## Usage

1. Open AeroCast and run **Search Menu Items** (`builtin.menu-items:search`).
2. Type words matching either the menu item title or its full menu path (for example, `save` or `edit > find`).
3. Each enabled item displays its breadcrumb path (e.g. `Edit › Find › Find in Files…`) and keyboard shortcut when available.
4. Press **Enter** to dismiss AeroCast and invoke the menu item in the active application.

Menu items are cached briefly (1.5 s) while refining a query and refreshed whenever
the query is cleared, an item is invoked, or the session resets.

## Platform Support

- **macOS**: enumerates and invokes menu bar items via static JXA (`osascript`) using Accessibility APIs (up to 3 levels deep, max 500 items, 2 s timeout). Menu path segments are passed strictly via `argv`. Requires macOS **Accessibility** permission.
- **Linux**: currently reports unsupported unless a desktop environment exports D-Bus AppMenu.

## Configuration & Security

Disable the plugin in `~/.aerocast.toml`:

```toml
[plugins."builtin.menu-items"]
enabled = false
```

Menu paths are strictly validated (no empty segments, no control characters, bounded depth and length), and both search and invocation fail closed whenever the desktop session is locked.
