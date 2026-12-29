# Spotify saved playlists (`spotify.playlists`, v1)

`connector()` requires `AEROCAST_SPOTIFY_DESKTOP_ID` and explicit
`spotify.playlists` opt-in after registration and review. Official
Spotify references checked independently, without an account:

- **Registration:** AeroCast release owner must register public client IDs per
  platform/environment. [Personal](https://developer.spotify.com/personal/documentation/web-api/concepts/access-tiers)
  is non-commercial, Premium owner plus up to five listed users. Distribution
  requires a verified business and Spotify approval; confirm Business API parity.
- **Desktop:** system browser [PKCE S256](https://developer.spotify.com/personal/documentation/web-api/concepts/authorization-code-pkce-flow)
  at `https://accounts.spotify.com/authorize`, exchange and
  [refresh](https://developer.spotify.com/personal/documentation/web-api/concepts/refresh-tokens)
  at `https://accounts.spotify.com/api/token`, no secret. Register
  `http://127.0.0.1:8000/oauth/spotify`; [PKCE permits a runtime port](https://developer.spotify.com/personal/documentation/web-api/concepts/redirect_uri).
  Dashboard refresh lifetime is 180 days from consent. Disconnect locally;
  [remove access in Spotify Apps](https://support.spotify.com/us/article/spotify-on-other-apps/).
- **Discovery:** `GET https://api.spotify.com/v1/me` with user authorization.
  Bind Spotify + immutable [`account_id`](https://developer.spotify.com/personal/documentation/web-api/reference/get-current-users-profile)
  (no tenant); display name labels the single optional `playlists` collection.
- **Fetch:** [GET /v1/me/playlists](https://developer.spotify.com/personal/documentation/web-api/reference/get-a-list-of-current-users-playlists)
  on the same API origin. Only [`playlist-read-private`](https://developer.spotify.com/personal/documentation/web-api/concepts/scopes);
  this permits reading private contents too. No track requests, collaborative
  scope or writes. Local search covers up to 50 owned/followed playlists.
  Keep names and [Spotify links](https://developer.spotify.com/personal/documentation/web-api/concepts/spotify-uris-ids)
  in private view memory only; clear on lock or disconnect. Only canonical
  links matching a 22-character base-62 playlist ID are accepted.
- [Quota buckets](https://developer.spotify.com/personal/documentation/web-api/concepts/rate-limits-personal)
  are unpublished; broker must honor 429 `Retry-After`. Desktop sign-in,
  account lifecycle and browser handoff still need integration testing.
