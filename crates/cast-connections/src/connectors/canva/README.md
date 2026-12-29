# Canva · Open in app

Wire `shortcut.rs::shortcut()` into local shortcuts only. Activate the returned
`Action::Open` explicitly. On [Canva Home](https://www.canva.com/), choose
**Continue designing → See all** to [find recent designs](https://www.canva.com/en_in/help/filter-sort-homepage)
and select one to edit. Canva uses the current browser session and team.

No registration, permissions, API calls, storage or account selection in
AeroCast. No design titles are synced or launcher queries sent to Canva.

**Direct access blocked.** [Canva Connect authentication](https://www.canva.dev/docs/connect/authentication/)
requires a registered integration with a client ID and confidential secret
for code exchange and refresh, even with PKCE S256. Canva requires a backend.
Omit `mod.rs` to avoid OAuth discovery. [List designs](https://www.canva.dev/docs/connect/api-reference/designs/list-designs/)
would require `design:meta:read` across the user's designs, not just recents
(`GET https://api.canva.com/rest/v1/designs`, 100 requests/minute/user).
