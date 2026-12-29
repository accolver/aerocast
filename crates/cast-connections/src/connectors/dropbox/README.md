# Dropbox Files — inactive pending broker integration

`connector()` → `dropbox.files`. On demand, list the user's home root to
offer top-level folder IDs. Root file metadata is returned too and discarded.
Show names and server modification times for up to 50 direct files per
selection in provider order (not guaranteed newest). No recursion, team-root
override, search or downloads. Rows and cursors are private and memory-only;
save selected IDs encrypted per account. No open action: optional `preview_url`
does not verify browser account and a path alone can target another account.

**Registration.** AeroCast needs separate scoped Full Dropbox public app keys
per platform/environment, production approval and an exact registered callback.
App Folder cannot see existing folders. Verify loopback registration before
enabling; don't assume ephemeral ports match. Use system-browser
`https://www.dropbox.com/oauth2/authorize`, state, code + S256 PKCE,
`token_access_type=offline`, and `https://api.dropboxapi.com/oauth2/token`
with public client ID and no secret. Broker identity: `account_info.read`
for `/2/users/get_current_account`, bind Dropbox `account_id` to the grant
and verify on reconnect. No team delegation. Feature: `files.metadata.read`
across the account, not just selections. Revoke via `/2/auth/token/revoke`
(also invalidates the corresponding refresh token); fallback: Dropbox Settings
→ Connected apps. Respect 429 `Retry-After` per authorization.

**Broker gap.** Both listing routes require authenticated JSON POST to
`https://api.dropboxapi.com`. Keep out of provider policy until supported.
Dispatch declared `Client::get` reads by exact provider, phase and operation
**before** GET URL construction. Use `rpc_body` with broker-selected resource,
raw adapter pairs and the previous `has_more` cursor from this scoped client.
Consume that cursor once; never send query parameters. Handle cursor reset by
discarding the listing. Identity/revoke are also RPCs. No live verification.

Official references: [OAuth](https://docs.dropboxapi.com/dropbox-api/docs/oauth),
[App Console](https://docs.dropboxapi.com/dropbox-api/docs/get-started/tutorial/app-console),
[limits](https://docs.dropboxapi.com/dropbox-api/docs/performance),
[files](https://github.com/dropbox/dropbox-api-spec/blob/main/files.stone),
[identity](https://github.com/dropbox/dropbox-api-spec/blob/main/users.stone),
[revocation](https://github.com/dropbox/dropbox-api-spec/blob/main/auth.stone),
[RPC transport](https://github.com/dropbox/dropbox-sdk-js/blob/main/src/dropbox.js).
