# Basecamp · recent pending to-dos

`connector()` → `basecamp.todos` (inactive until provider integration).
Set `AEROCAST_BASECAMP_ACCOUNT_ID` to one positive decimal account ID per
build. The v1 broker supplies the selected project, not a trusted tenant.
Bind the grant to issuer, `identity.id` and this account; request
`resource=urn:bc:account:<id>`. Discovery requires exactly that `bc3`
account and resource in `/authorization.json`.

Use a **public** `https://app.basecamp.com` registration, token auth `none`,
S256 and a verified loopback redirect. Request account-wide `read` and
`offline_access` for renewal only. Never fall back to Launchpad or `full`.
Confirm third-party native registration, redirect, refresh and revocation
before activation. Revoke at `/oauth/revocations` and clear local grants
and selections on disconnect. No live flow tested.

`https://3.basecampapi.com` requires an app/contact User-Agent from the
broker. Budget for 50 requests/10 seconds/IP; honor 429 `Retry-After`.
List active projects with To-dos enabled. Fetch active Todo recordings
for each selected bucket; discard completed items and bodies, keeping
only titles and validated open links in memory. Both lists are first-page
only: `Client` cannot see `Link` headers. An empty sample does not mean
the project has no pending work.

Official sources checked 2026-12-29:
[API metadata](https://3.basecampapi.com/.well-known/oauth-protected-resource),
[issuer metadata](https://app.basecamp.com/.well-known/oauth-authorization-server),
[identity and account binding](https://github.com/basecamp/bc-api/blob/master/sections/authentication.md),
[CLI read scope](https://github.com/basecamp/basecamp-cli#authentication),
[API rules](https://github.com/basecamp/bc-api),
[projects](https://github.com/basecamp/bc-api/blob/master/sections/projects.md),
[recordings](https://github.com/basecamp/bc-api/blob/master/sections/recordings.md),
[to-do fields](https://github.com/basecamp/bc-api/blob/master/sections/todos.md).
