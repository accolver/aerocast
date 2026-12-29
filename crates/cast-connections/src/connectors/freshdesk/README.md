# Freshdesk · Open in app

Wire `shortcut.rs` separately as a local command. `mod.rs` would register a
connected account. Call `shortcut(site, ticket)` with a separately selected
lowercase tenant slug and a positive decimal ticket ID (`42` or `#42`).
Show the host privately and open only on explicit activation. Freshdesk checks
the browser user's agent permissions. No custom domains, account verification,
ticket previews or existence checks. Keep IDs and actions out of history and logs.

No registration, credentials, scopes, API quota usage, retained records or
grants to revoke. Remove the shortcut to disable it.

Official sources checked 2026-12-29:

- [Freshworks tutorial](https://developers.freshworks.com/docs/tutorials/foundations/react-meta/add-placeholders):
  `toTicketUrl` uses `https://{site}.freshdesk.com/a/tickets/{id}`.
- [Freshdesk API](https://developers.freshdesk.com/api/): `GET /api/v2/tickets/{id}`
  lists `freshdesk.tickets.view`; personal API keys are outside this flow.
- [Freshdesk OAuth](https://developers.freshworks.com/docs/app-sdk/v3.0/support_ticket/oauth-implementation-in-apps/)
  documents FDK Marketplace and custom apps. No verified public desktop
  registration with secretless PKCE and loopback redirect or device grant.
