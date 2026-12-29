# Confluence Cloud · Open in app

Include `shortcut.rs` separately as a local command. A `mod.rs` would register
an OAuth connector. Call `shortcut(selected, &bookmark, query)` for each
user-supplied bookmark in a private view. Select the site and space independently
of the query. Empty search lists matches in that space. Use lowercase site
slugs, ASCII alphanumeric space keys and positive numeric page IDs. No custom
domains, personal `~` keys, remote discovery or page access verification.

Only activate the returned action explicitly. Confluence checks the browser
account's access; pages can move. No API calls, registration, scopes, quotas,
credentials or grants. Keep titles and queries out of logs/history. This helper
stores nothing; remove bookmarks to stop showing them.

Official sources checked 2026-12-29, without live sign-in:

- [Atlassian's supported links](https://support.atlassian.com/migration/docs/supported-products-and-types-of-links/)
  lists the space-key/page-ID route under the Confluence base URL.
- [Confluence 3LO](https://developer.atlassian.com/cloud/confluence/oauth-2-3lo-apps/)
  calls for one distributable developer-console app with a registered callback
  and requires `client_secret` for code exchange and refresh. [Issuer metadata](https://auth.atlassian.com/.well-known/oauth-authorization-server)
  advertises `none` and S256 but does not establish a secretless Confluence
  desktop registration. Direct search remains blocked.
