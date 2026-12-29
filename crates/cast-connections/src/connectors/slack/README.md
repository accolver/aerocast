# Slack public channel shortcuts (`slack.channels` v1)

**Inactive pending integration.** Favorites are AeroCast selections, not Slack
stars. Request only [`channels:read`](https://docs.slack.dev/reference/scopes/channels.read/):
basic metadata for **all public channels** in one workspace. No private channels,
DMs, history scopes, writes, profiles or bot access.

- GET `https://slack.com/api/` + [conversations.list](https://docs.slack.dev/reference/methods/conversations.list/)
  (Tier 2, 20+/min): on-demand picker, 50 per page, at most ten pages. Respect
  `Retry-After`. Save selected IDs under the encrypted account grant.
- [conversations.info](https://docs.slack.dev/reference/methods/conversations.info/)
  (same origin/prefix, GET, Tier 3, 50+/min): one per selection. Keep only ID,
  name and `context_team_id` in memory; discard extras including any `latest`.
  Explicit activation opens the [Slack web client](https://docs.slack.dev/messaging/formatting-message-text/#linking-channels)
  at `https://app.slack.com/client/T…/C…`. Verify browser workspace routing on each OS.

## Activation requirements

Release owner: register separate development/release apps per platform.
Enable [PKCE](https://docs.slack.dev/authentication/using-pkce/) (public client,
one-way), S256, state, exact registered `http://localhost:PORT/oauth/slack`
callback. Verify loopback handling before enablement; do not assume numeric
loopback equivalence. Use [OAuth v2](https://docs.slack.dev/authentication/installing-with-oauth/)
`https://slack.com/oauth/v2/authorize` with `user_scope` only, then POST
`https://slack.com/api/oauth.v2.access` with client ID, code, redirect and
verifier, no secret. Enable rotation; atomically replace rotating credentials
(PKCE refresh tokens expire after 30 days). Verify user grant and exact scopes.

Broker must bind [auth.test](https://docs.slack.dev/reference/methods/auth.test/)
`team_id` + `user_id` to the grant and reject org-wide installations and
mismatched `channel.context_team_id` before returning data: `Client` exposes
no verified identity to the adapter. Clear rows on lock; on disconnect purge
selections and credentials and attempt [auth.revoke](https://docs.slack.dev/reference/methods/auth.revoke/)
(access token, not uninstall). Verify grant removal separately. Confirm
[distribution](https://docs.slack.dev/app-management/distribution/), workspace
admin approval, callback, refresh and disconnect before rollout. Sources above
checked against Slack documentation; synthetic fixtures only.
