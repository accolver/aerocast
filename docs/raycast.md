# Local Raycast extensions

`builtin.raycast` imports a small subset of Raycast source packages as native
AeroCast commands. You can show a static note, open an HTTPS link or copy text.
For standalone scripts with `@raycast.schemaVersion 1` headers, use
[Script Commands](SCRIPT_COMMANDS.md) instead.

## Try a package

Create `~/extensions/guide/package.json`:

```json
{
  "name": "guide",
  "title": "Guide",
  "commands": [
    { "name": "docs", "title": "Open Guide", "mode": "no-view", "keywords": ["manual"] },
    { "name": "copy", "title": "Copy Greeting", "mode": "no-view" },
    { "name": "note", "title": "Read Note", "mode": "view" }
  ]
}
```

Add these three files in its `src` directory. Each example is a complete file.

`src/docs.ts`:

```ts
import { open } from "@raycast/api";
export default async function Command() {
  await open("https://example.org/docs");
}
```

`src/copy.ts`:

```ts
import { Clipboard } from "@raycast/api";
export default async function Command() {
  await Clipboard.copy("Hello!");
}
```

`src/note.tsx`:

```tsx
import { Detail } from "@raycast/api";
export default function Command() {
  return <Detail markdown={"# Guide\nUse the manual to get started."} />;
}
```

Opt in to this directory in `~/.aerocast.toml`:

```toml
[plugins."builtin.raycast".preferences]
"package.guide" = "~/extensions/guide"
```

Use an absolute path or `~/…`. Keep the quotes around `package.guide` and
replace `guide` with the exact `name` in the package. Add one key per package.
Run `aerocast reload-config`, then search for **Raycast**, a title or a keyword.
Check the subtitle for the package and action (including the destination host
for links). Press Enter to run it. Reload after changing a package. Remove its
key to stop importing it, or set `enabled = false` in `[plugins."builtin.raycast"]`
to disable all imports. Disabling `[plugins."ext.guide"]` also skips `guide`.

## Compatibility and trust

- Only explicitly configured directories are read. The importer validates
  `package.json` with AeroCast's Raycast manifest importer and recognizes the
  entire source file as one of the patterns above. Use JSON double-quoted strings
  or simple single-quoted strings without escapes. `main` and anonymous default
  functions also work. Extra imports, comments, dynamic expressions, arguments,
  preferences, intervals, bundles and other APIs are unsupported. Unsupported
  commands offer **Show Compatibility Limits** instead of an executable action.
- Only literal HTTPS URLs without credentials are accepted; HTTPS must also
  be enabled in AeroCast's URL policy. Clipboard commands write literal text,
  never read or paste. Keep secrets out of source, titles and keywords.
- No npm install, lifecycle scripts, JavaScript execution or background actions
  occur. The importer caches native actions under `builtin.raycast` until reload.
  It neither installs external plugins nor changes their capability grants.
  General TypeScript/React extensions need a separate sandboxed runtime.
- Limits: first 16 configured packages by key, 32 commands per package,
  128 KiB per manifest and 16 KiB per source file. Package and command names
  use 1–80 ASCII letters, digits, `_` or `-`. Use unique command names, short
  single-line titles (up to 160 bytes), UTF-8 regular files and real directories.
  Invalid or mismatched manifests are skipped; check the daemon log if a
  package does not appear.
