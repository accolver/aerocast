# Asana My Tasks (local JSON export)

In the desired workspace, [export My Tasks as JSON](https://help.asana.com/s/article/project-importing-and-exporting).
The file picker grants read access to that whole file, which may contain notes
and other private fields. No registration, account, token, network or write
permission is needed. The file is a snapshot; its workspace, owner and current
assignments cannot be verified. Re-export to refresh.

Wire `local.rs` explicitly in a local-file view (`mod.rs` would auto-register
an account connector). Use `TITLE`, cap reads at `MAX_BYTES` plus one byte to
detect overflow, then `Snapshot::import(bytes)` and `snapshot.find(query)`.
Drop the input after parsing and clear the snapshot on replacement, lock or
view close. Display up to 50 names and optional completion flags as literal
text. No link actions, persistence or global search. Synthetic fixtures cover
task arrays and `{"data":[...]}`; Asana documents export availability, not
a stable schema. Real export compatibility remains untested.

**Direct access blocked.** [Asana OAuth](https://developers.asana.com/docs/oauth)
requires S256 PKCE for loopback but still lists `client_secret` as required
at `https://app.asana.com/-/oauth_token`. No verified secretless exchange
or refresh. Do not register this adapter. A future public client would need
reviewed desktop registration, account identity and revocation, plus
[scopes](https://developers.asana.com/docs/oauth-scopes) `workspaces:read`
for [workspace selection](https://developers.asana.com/reference/getworkspaces)
and `tasks:read` for [assigned tasks](https://developers.asana.com/reference/gettasks)
(`assignee=me`, selected workspace GID). Those grants extend beyond the filter.
