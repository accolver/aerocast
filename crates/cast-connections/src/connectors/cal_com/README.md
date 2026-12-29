# Cal.com personal booking links — inactive

`connector()` → `cal_com.booking_links` (provider `cal_com`). On demand, choose
your personal username, find a visible event type and open its exact
`https://cal.com/{username}/{slug}` page. Copy from the browser; contract v1
has no clipboard action. No team, organization, custom domain or self-hosted
support. Keep only titles and URLs in private view memory, never raw responses.

Official references checked 2026-12-29:

- [OAuth](https://cal.com/docs/api-reference/v2/oauth): AeroCast must register
  public clients per platform/environment and obtain Cal.com approval.
  System browser `https://app.cal.com/auth/oauth2/authorize`, state and PKCE
  S256; JSON exchange and refresh at `https://api.cal.com/v2/auth/oauth2/token`
  without a secret. Access tokens last 30 minutes. Exact redirects (up to ten,
  no wildcards) conflict with ephemeral ports. Verify an approved local callback,
  refresh rotation, plan access and revocation/manual removal before enabling
  on any OS. No confirmed revocation endpoint.
- [GET /v2/me](https://cal.com/docs/api-reference/v2/me/get-my-profile):
  broker identity scope `PROFILE_READ` (profile and booking limits). Key by
  trusted Cal.com issuer and stable user ID, never username. Before fetch,
  broker must verify the selected username still belongs to that ID and reject
  any different event `ownerId` — username queries can return public data.
- [GET /v2/event-types](https://cal.com/docs/api-reference/v2/event-types/list-event-types):
  feature `EVENT_TYPE_READ` includes hidden settings, private links and event
  webhooks. No booking or write scopes. Broker must pin `cal-api-version:
  2026-06-12` on this operation. `username` selects one account; no documented
  pagination. Cap at 50 visible rows.
- [API v2](https://cal.com/docs/api-reference/v2/introduction): bearer requests
  to `https://api.cal.com` count per access token. Verify OAuth quota separately
  from the 120/min API-key limit; propagate throttling.

Provider policy, identity checks, version header and callback support are
integration gates. Offline fixtures only; no live authorization verified.
