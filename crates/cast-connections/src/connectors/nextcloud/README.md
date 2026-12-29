# Nextcloud Files · Open in app

Include `shortcut.rs` outside the OAuth registry. Call `shortcut(approved_host)`
only for a separately approved, current server selection. Show the exact host
and open only on activation. Host syntax checks do not establish approval.
Supports root installations on HTTPS port 443 with lowercase ASCII DNS names
(no IDNs). The browser chooses the account; search by name in **Files**.
No launcher query, API requests, credentials, scopes, registration, stored rows
or API quota. Remove the selection to disable; browser sessions are separate.

No `mod.rs`: the build registers every such module as a connector. Nextcloud
requires an administrator-registered confidential client per instance, has no
PKCE or scope negotiation, and grants file writes too. Login Flow v2 issues
an app password, not a public OAuth device grant.

Official references checked 2026-12-29:
[OAuth](https://docs.nextcloud.com/server/latest/admin_manual/configuration_server/oauth2.html),
[Login Flow](https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/index.html),
[Files root route](https://github.com/nextcloud/server/blob/stable33/apps/files/appinfo/routes.php),
[Files search](https://docs.nextcloud.com/server/latest/user_manual/en/files/access_webgui.html#searching-and-filtering).
