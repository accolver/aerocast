# GitHub public work queues (`github.work`, v1)

`connector()` is an inactive adapter pending shared provider and device-flow
review. GitHub.com only; no Enterprise Server or private repositories.

* **Registration:** AeroCast release maintainers need dedicated OAuth Apps
  per platform/environment, public client IDs and device flow enabled. No
  callback during this flow. POST to `https://github.com/login/device/code`,
  use the system browser at `https://github.com/login/device`, then poll
  `/login/oauth/access_token` on the same origin. Respect expiry, interval
  and `slow_down` (+5 seconds). No secret. Web exchange requires a secret.
* **Grant:** request no scopes (read-only public data, including profiles,
  repositories and gists). Reject inherited or additional scopes; never add
  `public_repo` or `repo` for reads. Bind `https://github.com` plus numeric
  `GET https://api.github.com/user` ID, not mutable login, on every sign-in.
  No tenant selector. Confirm device policy, token lifetime/rotation, grant
  validation and OS behavior before enabling. Delete local credentials on
  disconnect; manual revocation: Settings → Applications → Authorized OAuth Apps.
* **Reads:** local choices map exactly to the two fixed `@me` filters in
  `mod.rs`. Allow only those saved values as `q` on `GET /search/issues`
  at `https://api.github.com`. No launcher input. Up to five pages of ten
  per queue, newest updated first. Authenticated search: 30 requests/minute;
  account for shared and secondary limits. Responses include bodies; discard
  them immediately. Dedicated view only, memory-only title, repo, number,
  queue and validated public `https://github.com` link. No writes.

Official references checked against GitHub documentation (no live sign-in):
[device flow](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#device-flow),
[scopes](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/scopes-for-oauth-apps),
[identity](https://docs.github.com/en/rest/users/users#get-the-authenticated-user),
[search and limits](https://docs.github.com/en/rest/search/search#search-issues-and-pull-requests),
[filters](https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests),
[revocation](https://docs.github.com/en/apps/oauth-apps/using-oauth-apps/reviewing-your-authorized-oauth-apps).
