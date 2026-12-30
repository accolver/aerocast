# Google Tasks (`google.tasks`, v1)

`connector()` uses `google` and only [tasks.readonly](https://developers.google.com/workspace/tasks/auth).
Google grants all task data, including notes. The picker reads [list IDs and titles](https://developers.google.com/workspace/tasks/reference/rest/v1/tasklists/list).
On demand, GET [open tasks](https://developers.google.com/workspace/tasks/reference/rest/v1/tasks/list)
and [list label](https://developers.google.com/workspace/tasks/reference/rest/v1/tasklists/get)
only for saved IDs at `https://tasks.googleapis.com`. No writes, links, notes,
assigned tasks, background reads or indexing. Rows live in view memory only;
the broker keeps selections and credentials in the encrypted vault.

[Task fields](https://developers.google.com/workspace/tasks/reference/rest/v1/tasks):
prefer `deadline.date`; `due` is a scheduled day, not a deadline. Compare with
the computer's local day. Skip undated items. No `dueMin`/`dueMax` filter:
it could exclude deadline-only tasks. Sort each page, not the entire account.
Up to 50 rows or ten pages per list; results can be partial. Google documents
[50,000 queries/day](https://developers.google.com/workspace/tasks/limits).

**Activation pending.** AeroCast's registration owner must enable Tasks API,
review consent/verification and tenant policies, and allowlist the definition,
scope and API origin. Use separate dev/release Desktop IDs per platform
(`AEROCAST_GOOGLE_DESKTOP_ID` and `AEROCAST_GOOGLE_DESKTOP_SECRET`), `openid email` for verified Google issuer +
subject, personal or permitted Workspace accounts. [Google native OAuth](https://developers.google.com/identity/protocols/oauth2/native-app)
documents system browser, S256 PKCE, loopback on macOS/Linux/Windows and
non-confidential Desktop client secrets for `/token` exchange and refresh. Verify
the broker's ephemeral IPv4 `/oauth/google` redirect, exchange and refresh before enabling. No incremental
installed-app consent; re-consent for scope changes. Local disable clears
rows; Google token revocation affects all project scopes, including other tools.
No live account validation performed.
