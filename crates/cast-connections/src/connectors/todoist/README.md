# Todoist Today · Open in app

Include `shortcut.rs` separately from account discovery (`mod.rs` would register
a connector). `shortcut()` returns a row and `OpenToday`. On explicit activation
only, dispatch `OpenToday::uri()` to the installed Todoist desktop app (9.2.0+).
If unavailable, report that Todoist is required. Keep broker HTTPS checks intact.

Today uses the app’s current account and project visibility. AeroCast cannot
select projects or read tasks here. No registration, scopes, tokens, API calls,
quotas, stored data or revocation. The existing personal-token plugin is separate.

Verified against Todoist’s [desktop URL schemes](https://developer.todoist.com/api/v1/#tag/Url-schemes/Desktop-app-URL-schemes)
and [authorization documentation](https://developer.todoist.com/api/v1/#tag/Authorization/Dynamic-Client-Registration).
Both dynamic registration and client ID metadata documents require HTTPS
redirects (localhost for testing only). [Issuer metadata](https://api.todoist.com/.well-known/oauth-authorization-server)
lists public clients and S256 but no device grant. A connected `data:read`
view needs a verified production desktop callback; AeroCast’s HTTP loopback
is not covered. Desktop dispatch still needs platform testing.
