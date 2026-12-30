# Google Chat spaces · `google.chat` v1

**Read-only list; jump blocked.** A shared space ID and Google's
[`spaceUri`](https://developers.google.com/workspace/chat/api/reference/rest/v1/spaces)
do not verify the browser account. Contract v1 supplies no account-bound
handoff. Request no URLs, return no open action, and keep the catalog jump
inactive until the broker can enforce the connected identity.

Both GETs on `https://chat.googleapis.com` require the sensitive user scope
[`https://www.googleapis.com/auth/chat.spaces.readonly`](https://developers.google.com/workspace/chat/authenticate-authorize).
It covers conversation and space metadata beyond selections, not messages.
[List](https://developers.google.com/workspace/chat/api/reference/rest/v1/spaces/list)
named member spaces only (10 × 50); [get](https://developers.google.com/workspace/chat/api/reference/rest/v1/spaces/get)
one per saved ID (up to 32). Only resource name, type and display name;
private view on demand, rows and cursors in memory. Broker stores selected
IDs and credentials. [Limits](https://developers.google.com/workspace/chat/limits):
3,000 space reads/min/project; get shares 15 reads/s/space.

Release owner: [enable and configure Chat](https://developers.google.com/workspace/chat/authenticate-authorize-chat-user)
(name, icon, description), Workspace Business/Enterprise with Chat enabled,
tenant policy permitting access, sensitive-scope review for external release.
Separate dev/release [Desktop clients](https://developers.google.com/identity/protocols/oauth2/native-app)
per macOS/Windows/Linux: `AEROCAST_GOOGLE_DESKTOP_ID` + `AEROCAST_GOOGLE_DESKTOP_SECRET`, browser PKCE S256,
`http://127.0.0.1:<port>/oauth/google`. Broker `openid email`,
Google issuer + `sub`, desktop audience, verified email. Local disconnect
purges data; `https://oauth2.googleapis.com/revoke` may revoke sibling grants.
Official docs checked 2026-12-29. Provider policy, opt-in, callback path,
exchange/refresh and multi-account testing still need integration
and verification before release.
