# Emoji & Unicode Symbols (FR-9)

Type `emoji` in the launcher and press **Enter** on **Emoji & Unicode
Symbols**, or type `emoji ` (including the space). Browse the top results with
the arrow keys. Type to narrow the list, then press **Enter** or double-click
to copy the complete sequence and close the launcher. Backspace through the
prefix to return to ordinary search.

Examples:

- `emoji cancer` finds 🦀 via an English CLDR annotation.
- `emoji woman coder medium skin tone` finds 👩🏽‍💻. Terms may appear in
  different annotations and in any order. Add terms to narrow broad matches.
- `emoji U+221E` finds ∞. The subtitle lists the sequence's Unicode scalars.
- `emoji 🏳️‍🌈` matches the exact rainbow flag, including both variation
  selector and joiner. Copy preserves all scalars.

Exact names, keywords, glyphs and code points also work directly in root
search. The empty root shows the picker command instead of thousands of rows.
Scoped search uses ASCII-insensitive terms (up to 32 terms / 1,024 UTF-8
bytes), suppresses unrelated inline and fallback commands, and observes
`search.max-results`. It is a filtered top-results list, not a paged grid.
Font coverage depends on the system.

```toml
[plugins."builtin.emoji"]
enabled = true # false removes both the picker and individual symbols
prefix = "glyph" # optional; type "glyph " instead of "emoji "

[aliases]
"builtin.emoji:picker" = "pick"
```

The normal launcher ranking and SQLite `frecency` path apply to each glyph.
Opening the picker does not record usage. Validated copy activations add one
to the decayed score (seven-day half-life); usage ranks the empty picker and
breaks search ties. As for other catalog actions, this measures activation,
not confirmation of an OS clipboard write. Persistence requires an available
store and successful background writes. Keys retain the eight original IDs;
new IDs use `builtin.emoji:u-` followed by the full lowercase hexadecimal
scalar sequence separated by hyphens. These IDs reveal which symbols were
selected in the launcher's ordinary unencrypted frecency table.

## Data and redistribution

`crates/cast-plugins-builtin/data/emoji.tsv` is derived from the English
Unicode CLDR 47 [annotations](https://github.com/unicode-org/cldr/blob/release-47/common/annotations/en.xml)
and [derived annotations](https://github.com/unicode-org/cldr/blob/release-47/common/annotationsDerived/en.xml).
It includes all 4,179 short names in these files and their available keywords,
including symbols and components. CLDR omits U+FE0F in its keys. The generator
restores the fully qualified spellings of all 3,781 sequences from
[Emoji 16.0 emoji-test.txt](https://www.unicode.org/Public/emoji/16.0/emoji-test.txt).
The plugin also supplies the original ⌘ entry and legacy keyword aliases.
This is not the full Unicode character database or a multilingual index.

Copyright © 1991–2026 Unicode, Inc. Distributed under
[Unicode License v3](../crates/cast-plugins-builtin/data/UNICODE-LICENSE.txt).
Include that notice with redistributions or their associated documentation.

Only maintainers refreshing the data need Python 3 and network access:
`python3 scripts/generate-emoji.py` verifies pinned SHA-256 digests before
generating the TSV (glyph, short name, zero or more lowercase keyword columns).
For offline regeneration, pass a directory containing the original inputs
named `annotations`, `annotationsDerived`, and `emoji-test`. Cargo embeds
the committed TSV; building and searching require no dataset download.

## Verification record

The initial `cargo test --offline -j 3 -p cast-plugins-builtin --test emoji`
run (`ffb3958`) failed all four tests: eight rows, an accepted empty payload,
and no results for either the picker or the ZWJ query. On the test-only
`d7b079c` snapshot, `cargo test --offline -j 3 -p cast-daemon emoji` failed:
the mock clipboard was `None` instead of `Some("👩🏽‍💻")`. A fallback title
could echo the query, so the final test also verifies provider and action IDs.

After fixing a closure lifetime error and clearing stale artifacts from the
red snapshot, the following passed on Linux (22 passed, one existing manual
latency benchmark ignored):

```sh
cargo clean --offline -p cast-core -p cast-plugins-builtin -p cast-daemon
cargo test --offline -j 3 -p cast-core -p cast-plugins-builtin -p cast-daemon --no-fail-fast
```

The daemon test exercises default plugin indexing, UI intents, worker queues,
clipboard delivery to `MockPlatformBackend` and a second connection to a
temporary SQLite database. It does not exercise a native window or desktop
clipboard.
