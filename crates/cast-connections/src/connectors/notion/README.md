# Notion · Open in app (local shortcut)

Include `shortcut.rs` outside the OAuth registry (`mod.rs` auto-registers).
Call `shortcut(Kind::Page | Kind::Database, local_title, compact_id)` for
each selected bookmark. Use the 32 hex digits at the end of the copied
page path or database path before `?`, not a view ID. Filter titles locally.
Recheck selection and revision before explicit activation. Only the object
ID goes to `https://www.notion.so`; Notion checks the current browser
account's access. No verified account, title sync, discovery or view selection.

No registration, permissions, API calls, quotas, credentials or persistence.
Remove the local bookmark to disable it; this does not change Notion sharing.
Public REST OAuth requires a confidential client secret at token exchange;
no documented secretless exchange. Internal tokens are not a substitute.

Official sources checked 2026-12-29: [OAuth](https://developers.notion.com/guides/authorization/overview),
[page IDs](https://developers.notion.com/guides/data-apis/working-with-page-content),
[database IDs](https://developers.notion.com/reference/retrieve-a-database),
[canonical URLs](https://developers.notion.com/guides/mcp/tools-pages-reference).
