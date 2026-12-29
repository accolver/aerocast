# Emoji & Unicode Symbols (FR-9)

Type `emoji` in the launcher and press **Enter** on **Emoji & Unicode
Symbols**, or type `emoji ` (including the space). Browse the top results with
the arrow keys. Type to narrow the list, then press **Enter** or double-click
to copy the complete sequence by default and close the launcher. Backspace through the
prefix to return to ordinary search.

There is no native paste shortcut in the launcher's search field. The
glyph examples below describe query matching if the text reaches the field;
type the name or code point when direct input is unavailable.

Press **Cmd/Ctrl+Enter** on the picker command to browse the grid. On a
glyph, **Cmd/Ctrl+Enter** uses the alternate action (Paste by default).
Paste sends the result to the previous app where supported. Change these
defaults in Settings with `Emoji Grid Columns 4`, `Emoji Skin Tone medium`
or `Emoji Default Action paste`. A tone applies only when the catalog has a
matching variant. Explicitly toned results keep their original tone.

To add personal search terms, type `Emoji Custom Keywords 🚀=deploy,ship;✅=done`
in Settings or edit the preference below. Separate glyphs with semicolons and
keywords with commas. This replaces the custom list; use `Emoji Custom Keywords
reset` to clear it. Only bundled glyphs are accepted. Keywords work in both
`emoji ` search and the grid, alongside the original names and annotations.
Use up to 64 mappings, 16 keywords per glyph, 64 bytes per keyword and
2,048 bytes total.

Examples:

- `emoji cancer` finds 🦀 via an English CLDR annotation.
- `emoji woman coder medium skin tone` finds 👩🏽‍💻. Terms may appear in
  different annotations and in any order. Add terms to narrow broad matches.
- `emoji U+221E` finds ∞. The subtitle lists the sequence's Unicode scalars.
- `emoji 🏳️‍🌈` matches the exact rainbow flag, including both variation
  selector and joiner. Copy preserves all scalars.

Exact names, keywords, glyphs and code points also work directly in root
search. A whole glyph or complete code sequence outranks a keyword or an
embedded component, even one used more often. `U+1F469` prioritizes 👩 and
`U+2764` prioritizes ❤️. The fully qualified spelling and the spelling with
VS16 omitted both match; copying always uses the qualified data. `emoji +`
and `emoji !` select the literal punctuation ahead of annotated emoji.
The empty root shows the picker command instead of thousands of rows.
Scoped search uses ASCII-insensitive terms (up to 32 terms / 1,024 UTF-8
bytes), suppresses unrelated inline and fallback commands, and observes
`search.max-results`. It is a filtered top-results list, not a paged grid.
Font coverage depends on the system.

```toml
[plugins."builtin.emoji"]
enabled = true # false removes both the picker and individual symbols
prefix = "glyph" # optional; type "glyph " instead of "emoji "

[plugins."builtin.emoji".preferences]
grid-columns = "6" # 2–8
skin-tone = "default" # default, light, medium-light, medium, medium-dark, dark
default-action = "copy" # copy or paste
custom-keywords = "🚀=deploy,ship;✅=done"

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

### Review regression and latency checks

At `3ad73c3`, `cargo test --offline -j 3 -p cast-plugins-builtin --test emoji`
failed two tests: `emoji +` selected ➕ and root `U+1F469` selected the
previously activated 👩🏽‍💻. After the fix the three-package command above
passed 25 tests, with both manual benchmarks ignored. Coverage includes
replacing, removing and reinstalling the provider and deduplicating alias hits.

Root queries now look up exact picker terms in a per-provider index rebuilt
when its entries change. Scoped substring queries still scan the picker.
To measure the default providers rather than synthetic application rows:

```sh
cargo test --offline --release -j 3 -p cast-plugins-builtin --test emoji_latency -- --ignored --nocapture
```

Linux release run, median / p99 in microseconds, before → after:

| Query mix | Before | After |
| --- | ---: | ---: |
| Ordinary misses | 217.637 / 270.766 | 1.551 / 2.885 |
| Ordinary edits | 182.713 / 292.143 | 17.712 / 27.411 |
| Direct hits | 293.312 / 510.403 | 25.167 / 84.110 |
| Scoped picker | 1,012.738 / 1,574.499 | 995.031 / 1,458.856 |

Both runs used 4,189 entries and 50,245 keywords from the default plugins
with a mock platform and empty script directories. Each mix measured 1,000
query changes plus snapshots after 40 warm-ups. These are local observations,
excluding startup/index creation, daemon inline evaluation and native rendering.
