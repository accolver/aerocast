# Open in Intercom

Local shortcut only. `shortcut.rs::shortcut(workspace, conversation)` takes
the app ID and numeric conversation ID from a known Inbox conversation.
Keep the pair together in a private view, never from launcher search text.
Open only on explicit activation. The browser session determines access.
This cannot find assignments, verify the teammate or read transcripts.
No API requests, permissions, registration, credentials or cache. Remove the
shortcut to disable it. No `mod.rs`: that would register an OAuth adapter.

Official sources checked 2026-12-29 (no live account):

- [Webhook example](https://developers.intercom.com/docs/references/preview/webhooks/webhook-models):
  `conversation_url` shows the `app.intercom.com` route. This is an example,
  not a stable link guarantee. Regional hosts are unverified.
- [REST OAuth setup](https://developers.intercom.com/docs/build-an-integration/learn-more/authentication/setting-up-oauth):
  Developer Hub registration requires HTTPS redirects and a client secret
  at `https://api.intercom.io/auth/eagle/token`. No public desktop exchange
  documented. Do not embed the secret.
- [OAuth scopes](https://developers.intercom.com/docs/build-an-integration/learn-more/authentication/oauth-scopes):
  a future API integration would need **Read conversations**, limited by
  the installing teammate's access but broader than their assigned items.
