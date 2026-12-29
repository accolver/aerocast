# Jira Cloud · Open in app

Include `shortcut.rs` separately as a local command. `mod.rs` would automatically
register an OAuth connector. Call `shortcut(site, key)` with an independently
selected lowercase site slug (e.g. `sample-one`) and a complete ticket key.
Accepts 2–10 ASCII alphanumerics starting with a letter, a hyphen and a positive
1–19 digit number without leading zeros. No custom domains.

Show the site and key privately. Open only on explicit activation; the browser
chooses the account and Jira checks access. Keep inputs and actions out of
history and logs. No registration, scopes, credentials, API calls, quotas,
retention or grants to revoke. Remove the shortcut to disable. No assigned-work
listing or account verification.

Official references checked 2026-12-29:

- [Jira Cloud 3LO](https://developer.atlassian.com/cloud/jira/platform/oauth-2-3lo-apps/)
  requires a developer-console app, callback URL and confidential `client_secret`
  at code exchange. No documented secretless desktop flow for this API.
- [Jira Cloud issues reference](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issues/)
  links to `https://ecosystem.atlassian.net/browse/CHANGE-3082`, illustrating
  the site-specific ticket route used here. No live account tested.
