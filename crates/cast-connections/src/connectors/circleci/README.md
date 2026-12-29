# CircleCI · `circleci.failures` (inactive pending provider integration)

`connector()` lists followed projects by organization/name. Save project UUIDs
per account. GET `https://circleci.com/api/v3/runs` for each selected project
and show the most recently completed failed workflow per VCS branch within
the first two pages (at most 40 runs). Uses individual outcomes, including
failures later rerun successfully. Skips non-branch runs; rejects truncated
workflow lists. Local inspection only. Keep rows and cursors in session memory;
discard commit content, URLs and other metadata. No logs or job requests.
Honor broker budgets and 429 Retry-After; no fixed request quota assumed.

**Registration gate:** [CircleCI DCR](https://circleci.com/docs/oauth-dynamic-client-registration/)
uses `https://app.circleci.com/oauth/{register,authorize,token}`. Register a
public client dynamically with the exact `http://127.0.0.1:<1025–65535>/oauth/circleci`
redirect (no query), PKCE S256, state and token auth `none`. Use Bearer only
at `https://circleci.com`; bind identity to `/api/v2/me` user ID, not login.
Reauthorize after 90 days (no refresh); revoke manually in Personal API Tokens.

`Read` is a local policy requirement, **not** an OAuth scope parameter.
Consent covers all readable resources in authorized organizations, including
separately approved SSO organizations. Project selection only limits local use.
The documented token response does not attest the chosen Read/Write/Admin
level. Keep disabled until the broker can verify Read and reject broader or
unknown grants, handle DCR and expiry, and pass account/redirect review.

Official references checked 2026-12-29, without live accounts:
[v3 projects, runs and cursors](https://circleci.com/docs/api/v3),
[embedded workflow schema](https://circleci.com/fullopenapi.json),
[v2 identity](https://circleci.com/docs/api/v2/#operation/getCurrentUser).
