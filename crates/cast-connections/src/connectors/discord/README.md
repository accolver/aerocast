# Favorite Discord Servers (`discord.guilds`, inactive pending integration)

Read-only. The broker needs `identify` for `GET /api/v10/users/@me` (issuer
`https://discord.com` + user `id`, no tenant or email). Feature scope `guilds`
reveals basic information about **all** joined servers, including ownership,
permissions and features. No bot, channels, messages or member lookup.

Both operations use `GET https://discord.com/api/v10/users/@me/guilds`.
Discovery shows names. The opaque selection is the server snowflake minus one:
`after` is exclusive. Fetch once per selection with that bound and `limit=200`
(Discord's user membership cap; no ordering dependency). Only an exact current
membership yields a row. Keep selections encrypted per account; names and
numeric destinations stay in memory until lock/disconnect. Respect route/global
buckets and 429 `Retry-After`. No retries here.

**Release gates:** AeroCast maintainers need separate desktop registrations
per platform/environment, Public Client enabled, system browser code + S256,
state and exact `iss` checks. Use `client_id` without a secret for exchange and
refresh. Discord documents `http://127.0.0.1/callback` for its Social SDK;
confirm AeroCast's ephemeral port and `/oauth/discord` path on each OS before
activation. Verify distribution approval, server-only `/channels/{id}` routing
and browser account behavior (the URL cannot select a Discord login).
`POST /api/oauth2/token/revoke` invalidates the entire authorization; verify
public-client revocation or direct users to User Settings → Authorized Apps
after local deletion. No live checks performed.

Official references: [OAuth2](https://docs.discord.com/developers/topics/oauth2),
[desktop redirect](https://docs.discord.com/developers/discord-social-sdk/development-guides/account-linking-with-discord),
[user and guild endpoints](https://docs.discord.com/developers/resources/user#get-current-user-guilds),
[snowflake pagination](https://docs.discord.com/developers/reference#snowflake-ids-in-pagination),
[limits](https://docs.discord.com/developers/topics/rate-limits).
