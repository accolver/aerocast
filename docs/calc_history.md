# Calculator history

Copy or paste an inline calculator answer to save it for this session. For example,
copy the answer to `6 * 7`, then type `ans + 1` to preview `43`. Until you copy or
paste the new answer, `ans` stays at `42`. You can use `ans` more than once, as in
`ans * ans`. For unit conversions, `ans` uses the copied number without the unit.

Open **Calculator History** to see the most recent answers first. Filter by
expression or answer, or leave the search empty to browse.

- **Copy Answer** (Enter) copies the saved value.
- **Use as ans** (Mod+Enter) moves that calculation to the top and makes its
  answer available in the launcher without changing the clipboard.
- **Copy Expression** copies the original input, including any `ans` references.
  Evaluating it again uses the current `ans`.

Run **Clear Calculator History** from the launcher and confirm to forget all
entries and reset `ans`. This does not clear the system clipboard.

`builtin.calc-history` keeps up to 50 distinct expression–answer pairs in memory
only. Typing a preview never adds an entry. Locking the session, reloading
configuration, or restarting AeroCast clears the history and `ans`.
