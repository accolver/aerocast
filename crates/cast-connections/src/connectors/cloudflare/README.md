# Cloudflare Zones (`cloudflare.zones`, v1)

Inactive pending provider integration. `connector()` lists zones on demand and
opens the selected zone's [Overview](https://developers.cloudflare.com/dns/zone-setups/full-setup/setup/)
at `https://dash.cloudflare.com/{account-id}/{zone-name}/`. No Workers access.

- [Cloudflare API schema](https://github.com/cloudflare/api-schemas/blob/main/openapi.json):
  GET `https://api.cloudflare.com/client/v4/zones` (50/page, ten pages;
  listing across more than 500 accounts unsupported), then GET `/client/v4/zones/{zone_id}`
  per saved zone. Zone Read (`zone.read`) covers configuration beyond the
  selection. Confirm the ID with `/client/v4/oauth/scopes` and both operations
  before activation: list labels the permission `Zone Zone Read`; details
  explicitly lists `zone.read`. No write or DNS grant.
- Bind selections to the signed-in identity and unique zone ID. The returned
  account ID identifies the zone owner, **not** the user. Keep only zone ID,
  ASCII domain and account ID in the private view; persist only selected IDs
  via the broker. [Shared quota](https://developers.cloudflare.com/fundamentals/api/reference/limits/):
  1,200 requests per user per five minutes; respect broker throttling.
- AeroCast maintainers need separate platform/dev/release [desktop clients](https://developers.cloudflare.com/fundamentals/oauth/create-an-oauth-client/)
  using authorization code, S256 PKCE and token authentication `none`.
  Private visibility restricts authorization to parent account members.
  Public distribution requires verified client domain, branding and required fields.
- [OAuth endpoints](https://developers.cloudflare.com/fundamentals/oauth/integrate-with-cloudflare/):
  `https://dash.cloudflare.com/oauth2/{auth,token,userinfo,revoke}`. Before
  shipping, verify ephemeral `http://127.0.0.1:<port>/oauth/cloudflare` on each
  OS, issuer and stable user subject, API audience, refresh, disconnect/revocation
  and dashboard routing with separate accounts. No live verification yet.
