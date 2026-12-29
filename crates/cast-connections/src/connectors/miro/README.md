# Miro board · Open in app

Include `shortcut.rs` in the local shortcut surface, outside OAuth discovery
(`mod.rs` would auto-register a connector). `shortcut(title, board_id)` returns
a searchable local label and an `Action::Open` for explicit activation. Use
the ID alone, not a share URL. This slice supports the 11 URL-safe characters
plus `=` shown in [Miro's board URL examples](https://developers.miro.com/docs/miro-live-embed-with-a-direct-link).

No registration, permissions, API calls, tokens or storage. Filter titles
locally. Miro checks access in the active browser session; the shortcut cannot
select an account, supply invitation credentials, discover boards or sync titles.
Remove the bookmark to disable it.

[Miro's OAuth guide](https://developers.miro.com/docs/getting-started-with-oauth)
requires `client_secret` at `POST https://api.miro.com/v1/oauth/token`.
No public desktop S256 exchange was verified. Keep account support disabled.
