# GitLab.com project activity (`gitlab.activity`, v1)

Pending broker registration and desktop verification. GitLab.com only; no
self-managed hosts. The release owner needs separate non-confidential OAuth
applications per environment/platform, with **only `read_api`** enabled.
This permits reading the entire accessible API, including groups, projects
and container/package registries. Project selection limits local reads, not
the grant. Bind `https://gitlab.com` to the numeric `GET /api/v4/user` ID.

[GitLab OAuth](https://docs.gitlab.com/api/oauth2/) documents browser PKCE
S256 (`/oauth/authorize`, `/oauth/token`, client ID and verifier, no secret).
Do not enable until the registered callback works with the broker's ephemeral
`http://127.0.0.1:<port>/oauth/gitlab` on each OS; arbitrary ports unverified.
Device authorization needs separate broker review. Verify public refresh,
rotation and `/oauth/revoke` before release. Disconnect clears local access;
manual fallback: [Applications → Authorized applications → Revoke](https://docs.gitlab.com/integration/oauth_provider/).

All operations are on-demand GETs at `https://gitlab.com/api/v4`:

- [Projects](https://docs.gitlab.com/api/projects/): discover membership
  IDs and paths ([10 × 50 maximum](https://docs.gitlab.com/api/rest/)).
  Resolve each saved ID again to validate exact project links after moves.
- [Merge requests](https://docs.gitlab.com/api/merge_requests/): latest
  25 updated open titles and project-local numbers.
- [Pipelines](https://docs.gitlab.com/api/pipelines/): latest 25 failed
  pipelines by ID, with Git ref. Open originals only on activation. Browser
  session identity is controlled by GitLab.

Dedicated view only; discard extra fields including descriptions immediately.
No connector cache. Broker owns encrypted selections, credentials, cancellation
and row lifetime. [Limits](https://docs.gitlab.com/user/gitlab_com/rate_limits/):
2,000 authenticated API requests/minute/user, project listing 2,000/10 min;
lower burst limits may apply. Propagate throttling without retrying.
[Identity reference](https://docs.gitlab.com/api/users/). Synthetic fixtures
only; no live account, provider approval or OS sign-in verified.
