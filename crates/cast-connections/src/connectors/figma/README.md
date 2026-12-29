# Figma · Open in app

Wire `shortcut.rs` separately as a local command. A `mod.rs` would automatically
register an OAuth connector. Call `shortcut(File::Design(key), label)` or
`shortcut(File::FigJam(key), label)` for a bookmark in the selected local
project. Use the alphanumeric key after `/design/` or `/board/`, not a full
share link. Keep labels and keys private and local; delete them on removal.

Open only on explicit activation. Figma checks access using the browser
session, which may be a different account. No registration, scopes, tokens,
API calls, quotas or grants to revoke. No project discovery, membership
verification or remote file listing.

Official references checked 2026-12-29:
[file URL formats](https://developers.figma.com/docs/embeds/embed-figma-file/)
and [OAuth apps](https://developers.figma.com/docs/rest-api/oauth-apps/).
Even with S256 PKCE, exchange and refresh require HTTP Basic client ID and
secret. Direct integration needs a verified secretless desktop flow and
redirect before registration.
