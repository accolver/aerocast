# Google Drive · recently modified files

`connector()` → `google.drive` v1, disabled pending registration and review.
One opt-in `drive` space per broker-verified Google issuer/subject (`openid email`).
On `https://www.googleapis.com`, discovery checks only `GET /drive/v3/about`
(`user.me`); `GET /drive/v3/files` lists up to 50 non-trashed files in the
user corpus, newest modification by anyone first. Excludes folders and
shortcuts. No remote title search, content reads, writes or local file index.
Rows and actions are session-only. Only exact Docs, Sheets, Slides and Drive
viewer paths matching the grant's file ID open; other rows are display-only.
Google controls browser sign-in and access; the viewer cannot force the OAuth
account. No browser account index or identity hint is forwarded.

**Release gate:** enable Drive API, register Desktop clients per platform and
environment (`AEROCAST_GOOGLE_DESKTOP_ID` and `AEROCAST_GOOGLE_DESKTOP_SECRET`),
and review the broker policy, API and viewer origins before enabling
`AEROCAST_CONNECTIONS=google.drive`. Use system-browser authorization code,
S256 PKCE and ephemeral IPv4 loopback. Google Desktop OAuth requires its
non-confidential `client_secret` for `/token` exchange and refresh; verify
exchange, refresh and `/oauth/google` callback before release.
Request only `https://www.googleapis.com/auth/drive.metadata.readonly` for
this feature. It covers metadata across Drive, beyond displayed results.
`drive.file` cannot list arbitrary recent files. Require restricted-scope
verification and security assessment per Drive terms; Workspace policy may
also block access. Revocation affects all grants for that user and project.
Quota: 1,000,000 units/min/project and 325,000/min/user/project. Propagate
limits without retrying. Synthetic fixtures only; no live verification.

Official sources checked 2026-12-29:
[native OAuth and revocation](https://developers.google.com/identity/protocols/oauth2/native-app),
[scopes](https://developers.google.com/workspace/drive/api/guides/api-specific-auth),
[terms](https://developers.google.com/workspace/drive/api/terms),
[about.get](https://developers.google.com/workspace/drive/api/reference/rest/v3/about/get),
[User](https://developers.google.com/workspace/drive/api/reference/rest/v3/User),
[files.list](https://developers.google.com/workspace/drive/api/reference/rest/v3/files/list),
[File](https://developers.google.com/workspace/drive/api/reference/rest/v3/files),
[limits](https://developers.google.com/workspace/drive/api/guides/limits).
