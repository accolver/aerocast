# SharePoint sites and libraries

`connector()` → `microsoft.sharepoint` v1. The three GET operations require
an enabled registration and **one exact** approved link origin.

## Registration

The release owner needs separate Entra public desktop registrations per OS
and environment. Set `AEROCAST_MICROSOFT_DESKTOP_ID`, `AEROCAST_MICROSOFT_TENANT`
(single tenant UUID) and `AEROCAST_SHAREPOINT_ORIGIN` (e.g.
`https://contoso.sharepoint.com`, no trailing slash, verified for that tenant).
Use the system browser, [authorization code + PKCE S256](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow),
no secret. Register `http://127.0.0.1:<ephemeral>/oauth/microsoft` as a native
[loopback redirect](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url)
via the manifest; verify dynamic port matching before enablement.

Work/school accounts with OneDrive for Business only. Bind the tenant issuer
to Graph `/me` ID (`User.Read`, `offline_access`). Request delegated
[`Sites.Read.All`](https://learn.microsoft.com/en-us/graph/permissions-reference#sitesreadall)
separately: it permits reading documents and list items across all accessible
sites, beyond local selections. Tenant consent and Conditional Access can block it.

## Graph v1.0 · `https://graph.microsoft.com`

- [Followed sites](https://learn.microsoft.com/en-us/graph/api/sites-list-followed):
  choose by site ID, display name and URL. Microsoft warns the list can be out
  of sync. Only single-segment `/sites/` and `/teams/` sites on the pinned host.
- [Get site](https://learn.microsoft.com/en-us/graph/api/site-get) and
  [list drives](https://learn.microsoft.com/en-us/graph/api/drive-list):
  recheck selected ID, show site and direct document library names and links.
  Conservative ASCII paths only; no file reads, arbitrary site search or multi-geo.
  `Sites.Read.All` covers all three operations; no extra Files grant.
- On demand, 10 pages and 50 rows per selection. Propagate
  [429 / Retry-After](https://learn.microsoft.com/en-us/graph/throttling) to
  shared handling. Account-scoped selections in encrypted storage; rows and
  actions in memory only. Disconnect clears local access; remove consent in
  [My Apps](https://myapplications.microsoft.com/) or through the administrator
  ([token revocation](https://learn.microsoft.com/en-us/entra/identity-platform/refresh-tokens)).

Microsoft references checked 2026-12-29. Synthetic fixtures only. Registration,
provider review, per-OS sign-in and account lifecycle checks remain pending.
