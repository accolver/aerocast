# Sentry Issues (`sentry.issues`, inactive)

Sentry Cloud only. Pin one organization slug per build with `AEROCAST_SENTRY_ORG`
(lowercase DNS label containing a letter). This is a local filter, **not** a
grant restriction. Bind the account to `https://sentry.io` + token response
`user.id`, and selections to that account, organization and numeric project ID.
Require reselection if the organization changes.

- [List projects](https://docs.sentry.io/api/organizations/list-an-organizations-projects/)
  needs `org:read`. Show accessible project slugs only.
- [List issues](https://docs.sentry.io/api/events/list-an-organizations-issues/)
  needs `event:read`. The grant can read organization data and events outside
  selected projects. Fetch up to 50 unresolved issues per selection by last seen.
  Keep titles, project labels and IDs in memory for the view only. Construct
  [issue links](https://github.com/getsentry/sentry/blob/master/src/sentry/models/group.py)
  from the pinned slug and numeric issue ID. API and action origin: `https://sentry.io`.

**Registration gates:** AeroCast needs reviewed public client IDs per platform
and environment. [Device authorization](https://docs.sentry.io/api/auth/) shows
`POST /oauth/device/code/` with client ID and explicit scopes, browser approval,
then `/oauth/token/` polling without a secret. Verify registration eligibility,
exact granted scopes and desktop flow before activation. Refresh examples use a
secret: reauthorize on expiry. Delete credentials and selections on disconnect;
verify provider-side revocation and manual removal before release.

The integrator must add device flow and provider policy, and support the
documented terminal `/` in both broker validation and request construction.
No redirects. [Pagination](https://docs.sentry.io/api/pagination/) uses `Link`
headers unavailable to `Client::get`; discovery stops at 100 projects and fetch
at one page. Only pass validated opaque cursors. Respect per-caller/endpoint
[request and concurrency limits](https://docs.sentry.io/api/ratelimits/) and
broker throttling. No live verification.
