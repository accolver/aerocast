# Open in Evernote (web) — local shortcuts only

`local.rs` is a standalone handoff, deliberately outside `mod.rs` auto-registration.
Wire `Shortcut::new` to explicitly saved private [Note Links](https://dev.evernote.com/legacy/doc/articles/note_links)
and user-entered titles and notebook labels. Call `find` on the current profile's
shortcuts for one selected label. Show `title()` and `ACTION_LABEL`; open
`target()` only on activation. The browser's Evernote session determines access.
Labels are local groups, not verified membership or synced titles.

No registration, scopes, tokens, API calls, quotas or persistence. Remove the
bookmark to forget it. The only destination is `https://www.evernote.com`
with a shard, owner and note GUID; public share links are rejected.

**Account access blocked.** [EDAM is deprecated](https://dev.evernote.com/legacy)
and uses [signed OAuth 1 requests](https://dev.evernote.com/legacy/doc/articles/authentication),
not public PKCE. [MCP OAuth](https://dev.evernote.com/mcp/authentication)
supports loopback but requires dynamic registration and documents account-wide
[read and write tools](https://dev.evernote.com/mcp/tools), not a read-only
title grant. The GET-only broker cannot invoke MCP. Revisit with a reviewed
public flow, verified identity and read-only notebook metadata access.
