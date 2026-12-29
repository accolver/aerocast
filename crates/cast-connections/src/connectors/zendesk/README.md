# Zendesk · Open in app

Wire `shortcut.rs` as a local command, outside OAuth discovery (`mod.rs`).
Call `shortcut(selected_subdomain, ticket)` with a saved workspace label
such as `north-1` and a positive ticket number (`42` or `#42`). Show the
destination and open only on explicit activation. Zendesk checks agent
access using the browser session; AeroCast cannot verify the signed-in user.
Keep ticket input and actions in memory only. Remove the local workspace to
disable. No registration, scopes, tokens, API calls, quotas or grants to revoke.

Official sources checked 2026-12-29: [agent ticket links](https://support.zendesk.com/hc/en-us/articles/4408839123226)
and [public PKCE S256](https://developer.zendesk.com/documentation/authentication/oauth-pkce/).
Assigned-ticket browsing is unavailable: AeroCast needs a
[Zendesk-issued global OAuth client](https://developer.zendesk.com/documentation/marketplace/building-a-marketplace-app/set-up-a-global-oauth-client/)
for multi-customer API access. Verify secretless global registration, loopback
redirects, tenant identity, minimum read scopes, refresh and revocation before enabling.
