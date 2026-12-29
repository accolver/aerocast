# OneNote Pages (`microsoft.onenote`, v1)

`connector()` is a read-only Microsoft Graph adapter. Delegated `Notes.Read`
allows reading notebook contents beyond selected sections. Selection is local,
not a narrower grant. No writes, `Notes.Read.All`, site access or app-only flow.

On demand at `https://graph.microsoft.com/v1.0`:

- `sections`: GET `/me/onenote/sections` lists section IDs and names with
  notebook names, including nested sections. Save only selected section IDs
  in the broker's protected account grant.
- `pages`: GET `/me/onenote/sections/{resource}/pages` returns titles with
  parent names and section ID for validation. Find locally in loaded rows
  (up to 50 per section, 10 requests per selection). No body, link or search
  requests. Rows are view-only and memory-only; clear on lock or disconnect.
  Tenant-specific web links cannot be bound to an account by this adapter.

Release owner: register separate Entra public desktop clients per platform
and environment. Set `AEROCAST_MICROSOFT_DESKTOP_ID` and
`AEROCAST_MICROSOFT_TENANT` (one tenant UUID). Use system-browser code +
PKCE S256, no secret. Register `http://127.0.0.1:<port>/oauth/microsoft`
via the manifest; verify ephemeral port matching on Linux and macOS before
enabling. Broker identity: tenant issuer + Graph `/me` ID (`User.Read`,
`offline_access`). Tenant policy may require approval. Disconnect locally;
revoke shared consent separately in Entra, accounting for other features.

Before release, confirm tenant
consent, IDs, expansions and exact `$skip` next-link format with a test
tenant. Other pagination forms fail closed. Delegated limits per app/user:
120 requests/minute, 400/hour, five concurrent. Propagate throttling, no retries.

Microsoft references checked 2026-12-29:
[PKCE](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow),
[loopback](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url),
[permissions](https://learn.microsoft.com/en-us/graph/permissions-reference#notesread),
[sections](https://learn.microsoft.com/en-us/graph/api/onenote-list-sections?view=graph-rest-1.0),
[pages](https://learn.microsoft.com/en-us/graph/api/onenote-list-pages?view=graph-rest-1.0),
[paths and queries](https://learn.microsoft.com/en-us/graph/onenote-get-content),
[limits](https://learn.microsoft.com/en-us/graph/throttling-limits#onenote-service-limits),
[revocation](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/manage-application-permissions).
