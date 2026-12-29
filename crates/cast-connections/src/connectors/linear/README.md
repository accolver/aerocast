# Linear assigned issues (`linear.issues`, v1)

`connector()` is inactive pending provider and transport review. Linear's minimum
`read` scope grants account-wide reads, including content beyond this view.
Bind identity to Linear + `viewer.organization.id` (workspace) + `viewer.id`.
Discovery offers that viewer's “Assigned to me” selection. Fetch reads only
assigned issue identifiers and titles plus viewer ID and pagination metadata.
Filter loaded rows locally in the dedicated view (50 rows, 10 pages maximum).
No links or writes. Keep rows in memory only; clear on lock or disconnect.

**Broker requirement:** map only the two exact declared operations to bearer
JSON POST `https://api.linear.app/graphql`. Strip `query=` for the fixed GraphQL
document; send variables separately (`viewer` from the saved resource, `first`
as integer 1–50, optional opaque `after`; none for discovery). No arbitrary
documents or GET fallback. Respect 429 and GraphQL errors. OAuth limits per
user/hour: 5,000 requests and 2M complexity points; 10,000 points per query.

**Registration:** AeroCast workspace admins should register separate development
and release OAuth apps per platform in Linear Settings → API. Public client ID
only. System browser `https://linear.app/oauth/authorize`, user actor, state,
S256 PKCE; POST `https://api.linear.app/oauth/token` with verifier and identical
redirect. PKCE also permits secretless refresh. Honor `expires_in` (default 24h);
rotate the pair atomically (refresh lifetime 30 days). POST `token` to
`https://api.linear.app/oauth/revoke` on disconnect. Before enabling, confirm
distribution and tenant approvals and test each desktop OS: Linear demonstrates
fixed-port localhost, not necessarily `http://127.0.0.1:<ephemeral>/oauth/linear`.

Official references checked 2026-12-29 (documentation only):
[OAuth](https://linear.app/developers/oauth-2-0-authentication),
[GraphQL](https://linear.app/developers/graphql),
[schema](https://github.com/linear/linear/blob/master/packages/sdk/src/schema.graphql),
[pagination](https://linear.app/developers/pagination),
[limits](https://linear.app/developers/rate-limiting).
