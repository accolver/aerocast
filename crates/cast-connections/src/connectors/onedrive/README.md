# OneDrive files · `microsoft.onedrive` v1

`connector()` uses the Microsoft broker. Pending tenant registration and
desktop verification; no live accounts tested. Microsoft retired
[`/recent`](https://learn.microsoft.com/graph/api/drive-recent?view=graph-rest-1.0)
after November 2026. Business drives [limit sorting](https://learn.microsoft.com/onedrive/developer/rest-api/concepts/optional-query-parameters?view=odsp-graph-online)
to name and URL. This is **modified time within a sample**, not access history
or the newest files across a drive.

* Read-only `https://graph.microsoft.com/v1.0/me/drive`:
  [get item](https://learn.microsoft.com/graph/api/driveitem-get?view=graph-rest-1.0)
  and [list children](https://learn.microsoft.com/graph/api/driveitem-list-children?view=graph-rest-1.0).
  `root`/`folders` discover the root ID and top-level folder choices (root
  listing includes file names). `folder`/`files` check the saved folder and
  sort direct files from its first 50 entries, up to ten pages. Skip remote
  items. Filter loaded names locally in the dedicated view. Only names,
  timestamps and validated links survive mapping, in memory until cleared;
  broker encrypts selections. No content requests. Respect Graph
  [429 Retry-After](https://learn.microsoft.com/graph/throttling) via broker.
* Delegated [Files.Read](https://learn.microsoft.com/graph/permissions-reference#filesread)
  allows reading all the user's files **including contents**, beyond selections.
  Tenant policy can require approval. Broker adds `User.Read` for tenant-bound
  `/me` ID and `offline_access` for refresh. Work/school only; personal
  accounts need separate issuer review.
* AeroCast release owner: register separate public desktop clients per OS
  (macOS/Linux) and environment. Set `AEROCAST_MICROSOFT_DESKTOP_ID`,
  `AEROCAST_MICROSOFT_TENANT` (UUID); verify system-browser
  [code + S256 PKCE](https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow)
  without a secret and [manifest loopback](https://learn.microsoft.com/entra/identity-platform/reply-url)
  `http://127.0.0.1:<ephemeral>/oauth/microsoft` before enabling.
  For opening originals, pin and independently allowlist the exact
  [tenant origin](https://learn.microsoft.com/sharepoint/list-onedrive-urls)
  `AEROCAST_ONEDRIVE_ORIGIN=https://<tenant>-my.sharepoint.com`.
  Without it, or for indirect/Office viewer URLs, rows are display only.
  Disconnect deletes local credentials; review shared consent in
  [My Apps](https://myapplications.microsoft.com/) or request
  [administrator revocation](https://learn.microsoft.com/entra/identity/enterprise-apps/manage-application-permissions).
