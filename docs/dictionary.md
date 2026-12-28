# Dictionary & Thesaurus

`builtin.dictionary` provides instant offline inline definitions, synonyms, and antonyms
plus a dedicated search view backed by the built-in lexicon, local system dictionaries,
and an optional opt-in HTTPS API.

## Inline Lookups (Offline)

Type directly in the main launcher search bar:

- `define <word>` — shows the primary definition and phonetic pronunciation; press **Enter** to copy or **Mod+Enter** to paste.
- `synonym <word>` or `synonyms <word>` — lists synonyms; press **Enter** to copy.
- `antonym <word>` or `antonyms <word>` — lists antonyms; press **Enter** to copy.

Inline lookups query only the built-in offline lexicon so keystroke latency stays instant and zero network requests occur while typing in root search.

## Dictionary & Thesaurus View

Run **Dictionary & Thesaurus** (`builtin.dictionary:search`) and enter any word:

- **Copy Definition** (`Enter`)
- **Copy Synonyms** (`Mod+Enter`, when available)
- **View Full Entry** — opens a Markdown detail view with phonetics, parts of speech, numbered definitions, usage examples, synonyms, antonyms, and source attribution.

### Lookup Order

1. **Built-in Offline Lexicon** (exact match plus prefix suggestions).
2. **Local System Dictionary** (when not in the offline lexicon):
   - **macOS**: CoreServices `DCSCopyTextDefinition` via static JXA (`osascript`, 3 s timeout, word passed only via `argv`).
   - **Linux**: local `dict` CLI (`dict -- <word>`, 3 s timeout) if installed.
3. **Opt-In Free Dictionary API** (off by default): queries `https://api.dictionaryapi.dev/api/v2/entries/en/<word>` via `curl` (HTTPS only, 5 s timeout, 256 KiB cap) when enabled.

## Configuration

Online lookups are **off by default**. Opt in via `~/.aerocast.toml`:

```toml
[plugins."builtin.dictionary".preferences]
online = "true"
```

Disable the plugin with `[plugins."builtin.dictionary"] enabled = false`.

## Validation & Privacy

- Lookup words are restricted to 2–40 ASCII letters with optional internal single hyphens; paths, spaces, and flags are rejected.
- External lookup results are cached in memory (up to 256 entries) and cleared on session reset or lock. Both inline and search views fail closed when the session is locked.
