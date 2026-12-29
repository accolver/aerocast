# Zoom Meetings (`zoom.meetings`, v1)

`connector()` offers one opt-in selection per account: **Meetings I host**.
On demand, read `https://api.zoom.us/v2/users/me` (`user:read:user`, profile
access) and `/v2/users/me/meetings?type=upcoming` (`meeting:read:list_meetings`,
scheduled meeting metadata including agendas and join links). No admin scopes.
Bind the grant to Zoom's user `id` and tenant `account_id`, not email or the
literal `me`. The broker must verify that identity independently.

Each page costs one LIGHT profile and one MEDIUM list request; limits depend
on account plan. Respect broker throttling; page tokens expire after 15 minutes.
The list can include live meetings and up to six months of data. Keep only
matching hosts and starts in the next seven days, in memory. No agenda or
host start link. Open only an exact approved HTTPS `/j/<meeting number>`
link on activation; optional `pwd` stays private. Other domains (including
vanity domains) and unfamiliar URL formats are display-only. Browser sign-in
is independent of the connected account.

## Registration before activation

Register a user-managed General App per platform/environment. Enable **Use
Public Client OAuth** and use its public ID, system browser, state and S256
PKCE. Register `http://127.0.0.1:<port>/oauth/zoom` (only port may vary).
Use `https://zoom.us/oauth/authorize`, then form POST to `/oauth/token`
with public `client_id`, verifier, code and matching redirect. No Basic auth
or secret. Rotate the refresh token on every refresh; POST `client_id` and
access `token` to `/oauth/revoke` on disconnect. Confirm tenant approval,
PKCE justification and Marketplace security review before public release.
Requires shared provider policy, identity, OAuth and revocation wiring.

Official sources checked 2026-12-29 (documentation only):
[PKCE and loopback](https://developers.zoom.us/docs/integrations/PKCE/),
[user-level OAuth](https://developers.zoom.us/docs/api/using-zoom-apis.md),
[Get a user](https://developers.zoom.us/docs/api/users.md),
[List meetings](https://developers.zoom.us/docs/api/meetings.md),
[Marketplace review](https://developers.zoom.us/docs/distribute/llms-full.txt).
