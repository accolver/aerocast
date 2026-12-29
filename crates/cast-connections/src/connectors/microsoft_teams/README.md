# Microsoft Teams navigation (`microsoft.teams`)

`connector()` uses the Microsoft broker. The release owner must register a
single-tenant Entra public desktop client per environment/platform, supply
`AEROCAST_MICROSOFT_DESKTOP_ID` and `AEROCAST_MICROSOFT_TENANT` (UUID), and
enable the reviewed definition in `AEROCAST_CONNECTIONS`. Work/school accounts
only. Use the system browser, authorization code + S256 PKCE, no secret.
Register `http://127.0.0.1:<ephemeral>/oauth/microsoft` (HTTP IP loopback
requires manifest configuration; verify dynamic ports on macOS and Linux
before release). Identity: tenant-specific issuer plus Graph `/me` ID;
broker baseline `User.Read offline_access`.

Read-only GETs at `https://graph.microsoft.com/v1.0`:

- `Team.ReadBasic.All`: `/me/joinedTeams` for the picker (no projection;
  discard descriptions and archive status), `/teams/{resource}` for the
  selected ID, tenant and name.
- `Channel.ReadBasic.All`: selected team's `/primaryChannel` ID for the team
  link and `/channels` IDs, names, tenant and membership type for channel links.
  Both delegated grants cover names and descriptions beyond local selections.
  Neither normally requires admin consent; tenant policy can still block them.

Only directly joined teams and same-tenant standard/private channels. No
messages or shared channels. Build `https://teams.microsoft.com` links from
IDs, ignoring supplied URLs. Teams handles the active signed-in user; verify
same-tenant account switching before release. Dedicated on-demand view only;
broker retains encrypted selections and credentials, rows in memory until
lock or disconnect. Disable locally in Connections; revoke shared consent
via [My Apps](https://myapplications.microsoft.com/) or a tenant admin.
Graph limits include 30 joined-team requests/s per app per tenant and four
channel-list requests/s per team. Propagate throttling to the broker.

Microsoft references checked 2026-12-29 (documentation only):
[PKCE](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow),
[loopback](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url),
[permissions](https://learn.microsoft.com/en-us/graph/permissions-reference),
[joined teams](https://learn.microsoft.com/en-us/graph/api/user-list-joinedteams?view=graph-rest-1.0),
[team](https://learn.microsoft.com/en-us/graph/api/team-get?view=graph-rest-1.0),
[primary channel](https://learn.microsoft.com/en-us/graph/api/team-get-primarychannel?view=graph-rest-1.0),
[channels](https://learn.microsoft.com/en-us/graph/api/channel-list?view=graph-rest-1.0),
[links](https://learn.microsoft.com/en-us/microsoftteams/platform/concepts/build-and-test/deep-link-teams),
[limits](https://learn.microsoft.com/en-us/graph/throttling-limits#teams-service-limits),
[revocation](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/manage-application-permissions).
