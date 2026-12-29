# monday.com board view — Open in app

Save a board view in monday.com with the dynamic **Me** person filter.
Select one canonical view link per desired board. `open_in_app.rs` exposes
`BoardView::parse(expected_account_slug, link)`, `present()` and `act()`.
The shortcut describes an HTTPS handoff on explicit activation. monday.com
controls the active user and filters; AeroCast cannot verify either or search
assignments. Keep selections private and bind them to the chosen account.

No registration, scopes, tokens, API calls, quota use or retained item data.
Remove the shortcut to disable it; there is no grant to revoke. Requires
separate launcher wiring and offline fixture execution. No `mod.rs`: that
would register an OAuth adapter in the GET-only broker.

Direct access is blocked: new apps require a registered OAuth client and
redirect URI, S256 PKCE **and** a confidential secret for token exchange.
Discovery lists only secret POST/Basic and no device grant. Revisit only
with a documented public flow and reviewed GraphQL POST support.

Official references checked 2026-12-29: [OAuth 2.1](https://developer.monday.com/apps/docs/oauth-2-1),
[discovery](https://auth.monday.com/.well-known/oauth-authorization-server),
[board view URL example](https://developer.monday.com/apps/docs/mondayset),
[dynamic filters](https://support.monday.com/hc/en-us/articles/25722908508946-Advanced-board-filters).
