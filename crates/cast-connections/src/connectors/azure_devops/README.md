# Azure DevOps Services · inactive until provider review

One Entra-backed organization and project per build. Pin public build values
`AEROCAST_AZURE_DEVOPS_ORG` (slug) and `AEROCAST_AZURE_DEVOPS_PROJECT` (GUID).
Bind both to the registration/grant; require reselection if either changes.

* `connector()` → `azure_devops.assigned` (`vso.work`, including other accessible
  work items, queries and boards). Set `AEROCAST_AZURE_DEVOPS_QUERY` to an
  admin-maintained, read-only shared flat query GUID. Discovery checks its
  definition and offers the project. Fetch rechecks before execution (separate
  GETs, so restrict query editors), then reads titles and states for up to 50 IDs
  at the query snapshot. Use this WIQL, matching tokens except case/whitespace:

  ```sql
  SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = @Me ORDER BY [System.ChangedDate] DESC
  ```

* `reviews()` → `azure_devops.reviews` needs separate wiring and consent:
  `vso.profile` (profile and organization metadata) for the signed-in reviewer
  selector, `vso.code` (includes repository contents/history) for active PRs.
  Only direct, unvoted, non-draft requests; no team expansion. Keep title,
  repository and PR number. Discard descriptions and provider links.

Both use on-demand GETs, memory-only rows and constructed `https://dev.azure.com`
actions. Only profile discovery uses `https://app.vssps.visualstudio.com`.
Respect [throttling](https://learn.microsoft.com/azure/devops/integrate/concepts/rate-limits)
(200 TSTUs/user/sliding five minutes; honor Retry-After).

## Registration gates

Release owner: register tenant-specific [Entra desktop public clients](https://learn.microsoft.com/entra/identity-platform/scenario-desktop-app-configuration)
per platform/environment and grant. Use [browser PKCE S256](https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow),
`openid profile offline_access`, verified tenant issuer + `tid`/`oid`, and
[Azure DevOps](https://learn.microsoft.com/azure/devops/integrate/get-started/authentication/entra-oauth)
audience `499b84ac-1321-427f-aa17-267ca6975798`. Prove exact delegated
[permissions](https://learn.microsoft.com/azure/devops/integrate/get-started/authentication/oauth#available-scopes)
in issued grants before enabling. `.default` requests all configured grants;
reject broader access, including `user_impersonation`. Verify tenant consent,
[loopback](https://learn.microsoft.com/entra/identity-platform/reply-url)
`http://127.0.0.1:<ephemeral>/oauth/azure_devops` (manifest required), refresh,
profile/reviewer ID correspondence and web routes on each OS. No live tests.
Disconnect purges local data; [revoke Entra permissions](https://learn.microsoft.com/entra/identity/enterprise-apps/manage-application-permissions)
separately, with administrator help for shared consent.

Microsoft REST 7.1 references checked: [saved query](https://learn.microsoft.com/rest/api/azure/devops/wit/queries/get?view=azure-devops-rest-7.1),
[WIQL](https://learn.microsoft.com/azure/devops/boards/queries/wiql-syntax),
[execute by ID](https://learn.microsoft.com/rest/api/azure/devops/wit/wiql/query-by-id?view=azure-devops-rest-7.1),
[work items](https://learn.microsoft.com/rest/api/azure/devops/wit/work-items/list?view=azure-devops-rest-7.1),
[profile](https://learn.microsoft.com/rest/api/azure/devops/profile/profiles/get?view=azure-devops-rest-7.1),
[project PRs](https://learn.microsoft.com/rest/api/azure/devops/git/pull-requests/get-pull-requests-by-project?view=azure-devops-rest-7.1).
