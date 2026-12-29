# Microsoft To Do (`microsoft.todo`, v1)

On demand, discover [lists](https://learn.microsoft.com/graph/api/todo-list-lists)
by ID and name. Read [tasks](https://learn.microsoft.com/graph/api/todotasklist-list-tasks)
only from saved lists at `https://graph.microsoft.com/v1.0/me/todo/lists/{resource}/tasks`.
Both GETs require delegated [Tasks.Read](https://learn.microsoft.com/graph/permissions-reference#tasksread),
including shared tasks and lists, not just selected ones. No writes.

Select title, status and dueDateTime. Filter locally to unfinished, dated tasks
(past and future); preserve the task's calendar day. Private rows and cursors
are memory-only; the broker stores encrypted selections. No open action:
[todoTask](https://learn.microsoft.com/graph/api/resources/todotask) has no
documented account-bound task URL. Ignore linked resources.

## Before activation

- Integrator: allow `microsoft.todo` for `microsoft`, Graph only, `Tasks.Read`,
  no link origins. AeroCast needs separate dev/release Entra public desktop
  registrations per OS, `AEROCAST_MICROSOFT_DESKTOP_ID` and one organization
  UUID in `AEROCAST_MICROSOFT_TENANT`. Shared baseline: `User.Read` for `/me`
  (tenant + stable ID, not UPN), `offline_access` for refresh.
- [System browser code flow with PKCE S256](https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow),
  no secret. [Register the loopback](https://learn.microsoft.com/entra/identity-platform/reply-url)
  `http://127.0.0.1:<ephemeral>/oauth/microsoft` via manifest. Verify variable
  port matching for the literal address per OS before enabling. Tenant consent
  policy may require administrator approval. No live verification.
- Broker limits: 10 pages, 50 displayed tasks per list. Verify projections and
  [paging](https://learn.microsoft.com/graph/paging) in integration: only exact
  route and fixed query plus `$skip` or `$skiptoken` accepted. To Do quota
  unconfirmed; honor [429 Retry-After](https://learn.microsoft.com/graph/throttling).
- Disconnect clears local credentials and rows. Revoke shared consent manually
  in [My Apps](https://myapplications.microsoft.com/) or via the
  [tenant administrator](https://learn.microsoft.com/entra/identity/enterprise-apps/manage-application-permissions);
  this can affect other Microsoft features.
