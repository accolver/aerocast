# ClickUp · Open in app

Wire `shortcut.rs` separately as a local command. `mod.rs` would register an
OAuth connector. Pass `shortcut(workspace, space)` the two positive decimal
IDs from a selected internal Space link (`https://app.clickup.com/{workspace}/v/o/s/{space}`).
Keep IDs out of logs and history. Open only on activation. ClickUp checks the
browser account's access. In the Space, choose List view and enable Me Mode
to see assigned tasks. AeroCast cannot verify identity or list tasks.

No registration, scopes, credentials, API requests, quotas, retained records
or grants to revoke. Remove the shortcut to disable it.

Official references checked 2026-12-29:

- [Authentication](https://developer.clickup.com/docs/authentication) and
  [Get Access Token](https://developer.clickup.com/reference/getaccesstoken):
  registered OAuth apps must send `client_secret` to `POST https://api.clickup.com/api/v2/oauth/token`.
  No documented secretless desktop exchange verified. Direct access stays blocked.
- [Internal Space links](https://help.clickup.com/hc/en-us/articles/41521317138455-What-s-the-difference-between-public-and-internal-links)
  and [Me Mode](https://help.clickup.com/hc/en-us/articles/6308948062871-Intro-to-Me-Mode-and-the-assignee-sidebar).
