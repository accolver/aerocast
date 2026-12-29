# Open in Box — local shortcut only

Wire `shortcut.rs` outside the account registry. `shortcut(Target::Folder(id),
label)` or `Target::File(id)` returns a local row and an action for explicit
activation. Use a user-chosen label and a nonzero decimal object ID from the
[Box web app](https://developer.box.com/guides/getting-started/locating-values).
Box checks the current browser account's access. No account binding, API calls,
scopes, registration, tokens, cache or background reads. Remove the bookmark
to disable it. Keep saved labels and IDs private.

**Recent documents in selected folders remain blocked.** Box's
[code exchange](https://developer.box.com/guides/authentication/oauth2/without-sdk)
uses a client secret, which [Box says not to distribute](https://developer.box.com/guides/authentication/best-practices).
The [token reference](https://developer.box.com/reference/post-oauth2-token)
documents no secretless PKCE or device grant for this flow. Do not add
`mod.rs` (auto-registration). Revisit with a verified public desktop registration
and reviewed identity and revocation policy. Box's
[`root_readonly`](https://developer.box.com/guides/api-calls/permissions-and-errors/scopes)
allows reading content beyond selected folders and document titles.
