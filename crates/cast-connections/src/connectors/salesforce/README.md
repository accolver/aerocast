# Salesforce · recent names (`salesforce.recent`, inactive)

`connector()` lists available record types via [Describe Global](https://developer.salesforce.com/docs/platform/api-rest/guide/resources-describeglobal.html).
Select Account or Opportunity independently. One [sObject Basic Information](https://developer.salesforce.com/docs/platform/api-rest/guide/resources-sobject-basic-info.html)
GET per selected type returns metadata and `recentItems` (including IDs and names).
Keep only type and name in the private view, up to 50 per type. Both reads
are single-page. Search loaded names locally; no full-org search or link actions.
Large orgs may exceed the broker's metadata response budget.

Both reads need `api`, API-enabled access and object read permission. **The
grant can also write and read other data** within the user's permissions.
Require explicit review of that breadth. No `full`, `web` or offline scope
for this slice; reconnect on expiry. Budget against the org's [rolling daily
allocation](https://developer.salesforce.com/docs/atlas.en-us.salesforce_app_limits_cheatsheet.meta/salesforce_app_limits_cheatsheet/salesforce_app_limits_platform_api.htm).
Disconnect clears local state and should POST to [OAuth revoke](https://developer.salesforce.com/docs/platform/mobile-sdk/guide/oauth-revoking-tokens.html).

## Activation gates

- Org admin: dedicated local External Client App, public consumer key per
  platform/environment, browser authorization code + [PKCE S256](https://developer.salesforce.com/docs/platform/isvforce/guide/secure-code-ac-eca.html),
  no web-flow secret. Salesforce's [public ECA example](https://developer.salesforce.com/docs/marketing/mcae-mcp/guide/mcae-mcp-setup.html)
  documents a fixed `localhost` callback. Verify AeroCast's exact literal
  loopback and port rules on macOS/Linux before enabling. Review packaging
  and distribution separately for other orgs.
- Integrator: pin `AEROCAST_SALESFORCE_ORIGIN` at build time to the reviewed
  [production My Domain](https://developer.salesforce.com/docs/platform/salesforce-cli-reference/guide/cli_reference_org_login_web.html)
  (`https://<org>.my.salesforce.com`, no slash). Missing/invalid origin
  disables operations. Require independent broker allowlisting, exact
  `instance_url` and issuer/audience checks, verified org ID + user ID,
  and reviewed identity scopes. Test two users, revocation and quota errors
  before registration. No live validation yet.
