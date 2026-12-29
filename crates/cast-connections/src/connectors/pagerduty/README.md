# PagerDuty responders (`pagerduty.responders`, v1)

US-only adapter; inactive until broker registration and desktop verification.
Select responders by user ID from `GET /users` (`users.read`, first 500).
For each selection, `GET /oncalls` (`oncalls.read`, both time bounds default
to now) then `GET /incidents` (`incidents.read`, triggered or acknowledged,
all creation dates) use `user_ids[]`. Up to 50 rows combined, shifts first;
shared incidents can appear under multiple responders. Grants cover accessible
profiles, shifts and incident details beyond these filters. On demand only;
keep rows in memory until cleared/locked, discard raw payloads and links.
No actions: the adapter cannot verify tenant-specific web origins.

The release owner must register separate development/release **Scoped OAuth**
clients without secrets per platform. Use the system browser, authorization
code, state, PKCE S256 and `http://127.0.0.1:8765/oauth/pagerduty` (runtime
port may vary). Use `https://identity.pagerduty.com/oauth/{authorize,token}`;
omit secrets on exchange and refresh. Home account only until published
and installed by each customer admin. Verify signed ID token issuer
`https://identity.pagerduty.com/global/oauth/anonymous`, expiry, client ID
and US API audience `https://api.pagerduty.com`; bind `account_id` and `sub`,
cross-check `user_id` via `/users/me`. Reject EU audiences. Broker needs
Bearer and `Accept: application/vnd.pagerduty+json;version=2`.

960 requests/minute per app/user; honor tighter operation limits and 429s.
Access lasts one day, refresh 30 days within a one-year window. Purge locally
on disconnect; verify individual revocation before release. App Registration's
**Revoke All Tokens** affects everyone. No live account or OS verification.

Official sources checked: [OAuth](https://docs.pagerduty.com/developer/oauth-functionality.md),
[scoped tokens](https://docs.pagerduty.com/developer/private-apps.md),
[identity](https://docs.pagerduty.com/developer/pagerduty-openid-token.md),
[REST schema](https://github.com/PagerDuty/api-schema/blob/main/reference/REST/openapiv3.json),
[limits](https://docs.pagerduty.com/developer/rest-api-rate-limits.md).
