# Text Snippets (FR-5B)

Create `~/.config/aerocast/snippets.toml` as UTF-8 text. Each `[[snippets]]`
table requires a unique, stable `id`, a searchable `name`, nonempty `text`,
and an optional `keyword`:

```toml
[[snippets]]
id = "meeting"
name = "Meeting notes"
keyword = ";mtg"
text = """
{date} {time format="%H:%M"}
Follow-up: {date +7d}
Topic: {clipboard}
Notes: {cursor}
"""

[[snippets]]
id = "thanks"
name = "Thank you"
keyword = ";ty"
text = "Thank you, {cursor}!"

[[snippets]]
id = "status"
name = "Status update"
text = "Status: {choice}. {cursor}"
choices = ["In progress", "Ready for review", "Done"]
```

## Configuration (`~/.aerocast.toml`)

Customize the snippets file and opt-in keyword auto-expansion in `~/.aerocast.toml`
(supports `[os.<family>.snippets]` overrides):

```toml
[snippets]
file = "~/dotfiles/snippets.toml"
auto-expand = true                           # opt-in; default false
expand-trigger = "delimiter"                 # delimiter (Space) or immediate
word-boundary = "exact"                      # exact, word or anywhere
expand-delay-ms = 0                          # 0–2000 ms, keyword expansion only
paste-on-expand = true                       # false always copies for manual paste
expand-excluded-apps = ["com.example.vault"] # merged with built-in password managers
```

- `auto-expand` defaults to `false`. When enabled, type an exact keyword such as
  `;mtg` into the launcher's empty search box and press **Space**. Expansion
  requires a known origin app and skips password managers and apps listed in
  `expand-excluded-apps`. AeroCast does not monitor typing in other applications.
- **Immediate** matches when you type the keyword's last character. **Delimiter**
  waits for Space. A configured delay lets you keep typing to cancel a match
  before AeroCast reads the clipboard or selection. Selecting a snippet manually
  bypasses the delay.
- **Exact** requires the entire search to match. **Word** also accepts a keyword
  following whitespace or punctuation, but not a letter, number or underscore.
  **Anywhere** accepts any matching suffix. The longest matching keyword wins;
  only its expanded template is inserted, without the preceding search text.
- For `{clipboard}` reads, explicitly enable `[clipboard] enabled = true` in
  `~/.aerocast.toml`. Templates without `{clipboard}` do not require it.
- Disable indexing with `[plugins."builtin.snippets"] enabled = false`.

**Settings → Snippets** controls keyword expansion and paste behavior.
Search for `snippets +com.example.editor` to exclude an app from keyword
expansion, or open the Excluded Apps actions to remove a custom entry.

Run `aerocast reload-config` or restart the daemon after editing `snippets.toml`.
Search by name, ID, keyword, or `"snippet"`, select an entry, and press **Enter**.
Entries using `{clipboard}` are labeled; template bodies are not indexed in search.
To remove an entry, open its Actions panel, choose **Delete Snippet…**, and
confirm. AeroCast updates the snippets file and reloads it. If the selected
entry changed on disk, reload and review it before deleting.

## Dynamic Placeholders

Placeholders are expanded in a single pass—substituted text is always literal and
never recursively re-scanned:

- `{cursor}` — marks the target insertion point (use at most once). Computes the
  exact Unicode grapheme cluster count (`cursor_left`) from the end of the text;
  aborts if the marker splits a grapheme cluster after substitution.
- `{clipboard}` — reads current plain text on explicit activation when
  `[clipboard] enabled = true` (see X11 limits below). Fails with
  `"Clipboard text unavailable"` if disabled, unattributed, excluded, or unsupported.
- `{selection}` — substitutes the active text selection when available; fails with
  `"Selected text unavailable"` if missing.
- `{date}` — current local date in `YYYY-MM-DD`.
- `{date ±N<unit>}` — date arithmetic with units `d` (days), `w` (weeks), `m` (months),
  and `y` (years), e.g. `{date +7d}`, `{date -1d}`, `{date +2w}`, `{date -1m}`, `{date +1y}`.
- `{date format="..."}` / `{date ±N<unit> format="..."}` — custom formatting using
  safe directives only (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`, `%B`, `%b`, `%A`, `%a`,
  `%I`, `%p`, `%%`; max 128 chars; unsupported directives fail).
- `{time}` / `{time format="..."}` — local 24-hour `HH:MM:SS` or custom safe format
  (e.g. `{time format="%H:%M"}`).
- `{uuid}` — generates a fresh random UUID v4 for each occurrence.
- `{choice}` — with a `choices` array, **Enter** and keyword expansion use the
  first option. Pick another option in the Actions panel. Use one marker and
  2–16 nonempty labels (up to 128 bytes each, no braces or control characters).
  Labels are visible as action titles; keep private text in the template.
- `{argument}` / `{argument name="..."}` — substitutes unnamed or named arguments
  (empty string when absent).
- Other braces and unknown placeholders remain literal.

## Insertion & Paste Behavior

- When `{cursor}` requires no caret movement (`cursor_left == 0`) and a distinct
  origin application was captured, AeroCast attempts synthetic paste into the
  origin app on macOS (`Cmd+V` via Accessibility). Linux uses copy-only mode.
- When synthetic paste is unavailable, focus changed, or `{cursor}` requires left-arrow
  movement (`cursor_left > 0`), AeroCast copies the expanded text and shows a HUD:
  `Copied — Esc, then Cmd+V / Ctrl+V` (plus `, then ← × N` when `cursor_left > 0`).
- A subsequent interaction, hide, session lock, or config reload cancels queued work.

## File Limits & Validation

- Regular UTF-8 file up to 1 MiB and 1,024 entries; expanded output capped at 1 MiB.
- `id`: 1–128 ASCII letters, digits, `.`, `_`, or `-`, unique.
- `name`: non-blank, no control characters, up to 256 UTF-8 bytes.
- `keyword` (optional): 2–32 characters, no leading/trailing whitespace or control
  characters, case-insensitively unique.
- Unknown fields, duplicate IDs, NUL bytes, and empty or `{cursor}`-only bodies are
  rejected. Missing files yield an empty catalog; invalid files reject staged reloads
  while preserving the previous live catalog.

## X11 Clipboard Limits (`{clipboard}`)

On Linux X11, `{clipboard}` reads the `CLIPBOARD` selection (never `PRIMARY` or
history) via XFixes, requiring an owner with a valid `WM_CLASS` (checked against
`excluded-apps` before and after transfer) and plain-text-only `TARGETS`
(`UTF8_STRING` / UTF-8 `text/plain`, ≤128 targets). Private markers, HTML, images,
file lists, `INCR` transfers, NUL bytes, and invalid UTF-8 are rejected. Reads are
bounded by a 2 s deadline and the smaller of policy limit and 1 MiB, and cancel on
dismissal or session lock.
