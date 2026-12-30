# YouTube · `google.youtube` (disabled by default)

`connector()` uses Google's verified issuer + `sub` (`openid email`), with no
tenant. Separately consent to `https://www.googleapis.com/auth/youtube.readonly`
for all three GETs. This grants **View your YouTube account**, including private
data beyond the picker. A Google identity is not a YouTube channel ID.

* [channels.list](https://developers.google.com/youtube/v3/docs/channels/list)
  with `mine=true` discovers owned channel IDs and titles. Select none by default.
* [playlists.list](https://developers.google.com/youtube/v3/docs/playlists/list)
  and [subscriptions.list](https://developers.google.com/youtube/v3/docs/subscriptions/list)
  bind `channelId` to the selection. Check publisher/subscriber IDs; open the
  playlist or [target channel](https://developers.google.com/youtube/v3/docs/subscriptions)
  on `https://www.youtube.com`. **Owned playlists only**, not other creators'
  saved playlists. Browser sign-in may differ. Up to 50 combined private rows
  per selection; titles, targets and cursors stay in memory.

Integration: allow only the declared routes at `https://youtube.googleapis.com`
([API schema](https://youtube.googleapis.com/$discovery/rest?version=v3)).
[Quota](https://developers.google.com/youtube/v3/determine_quota_cost): one
unit per request/page, shared default 10,000/day. No search or polling.

AeroCast must enable YouTube Data API v3, register separate development/release
Google Desktop clients per OS (`AEROCAST_GOOGLE_DESKTOP_ID` and `AEROCAST_GOOGLE_DESKTOP_SECRET`), complete consent
and scope verification, and review [YouTube policies](https://developers.google.com/youtube/terms/developer-policies)
including attribution and refresh/deletion of encrypted channel selections.
[Native OAuth](https://developers.google.com/identity/protocols/oauth2/native-app):
system browser, code + PKCE S256, `http://127.0.0.1:<port>/oauth/google`.
Google Desktop OAuth requires its non-confidential `client_secret` on `/token`;
verify exchange, refresh, exact callback and Brand Account behavior on macOS/Linux before activation.
Disconnect purges local data; broker revocation at `https://oauth2.googleapis.com/revoke`
may affect shared Google grants ([manual removal](https://myaccount.google.com/connections)).
Documentation checked; synthetic fixtures only, no live verification.
