# Coda (Superhuman Docs) · Open in app

Local shortcut only. Include `shortcut.rs` outside the OAuth registry; `mod.rs`
would auto-register a connector. Call `shortcut(Target, local_title)` with a
selected document ID (after `_d`) or that ID and the page path segment
(`Launch-Status_sumnO`, not a `canvas-…` ID). Only ASCII letters, digits,
hyphens and underscores are supported in these components. No query or fragment.

Recheck the selection before explicit activation. The browser opens
`https://docs.superhuman.com/d/…` under its current session; AeroCast cannot
verify the account or workspace. No registration, scopes, API requests, quotas,
discovery, title sync or persistence. Remove the bookmark to disable it.

Official [API reference](https://coda.io/developers/apis/v1) and
[OpenAPI](https://docs.superhuman.com/apis/v1/openapi.json) checked 2026-12-29:
`Doc.browserLink` and `Page.browserLink` supply the URL formats. The API
declares bearer API tokens only. No verified public PKCE/loopback or device
grant, identity, read-only scopes or revocation contract for desktop OAuth.
