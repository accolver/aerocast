# Trello Cards (`trello.cards`) — inactive pending desktop verification

`connector()` needs only `read:board:trello` for both bearer GETs on
`https://api.trello.com`. This grants access to cards, lists and comments
even outside the selection. No writes or workspace scope.

- [Member boards](https://developer.atlassian.com/cloud/trello/rest/api-group-members/):
  `/1/members/me/boards` lists open board IDs and names for the picker.
- [Board cards](https://developer.atlassian.com/cloud/trello/rest/api-group-boards/):
  `/1/boards/{resource}/cards` requests one [bounded page](https://developer.atlassian.com/cloud/trello/guides/rest-api/nested-resources/)
  of up to 50 open cards per saved board. Match `idBoard`, search `name`
  locally and build `/c/` links from [shortLink](https://developer.atlassian.com/cloud/trello/guides/rest-api/object-definitions/).
  Private view only; rows and actions in memory, encrypted selections via broker.

## Release gates

AeroCast needs separate dev/release [public non-Power-Up clients](https://developer.atlassian.com/cloud/trello/guides/rest-api/oauth-2-client-configuration/)
per platform. Power-Ups **always grant board writes**. Public clients omit
secrets, but callbacks must match registration; ephemeral loopback support
is undocumented. The [S256 flow](https://developer.atlassian.com/cloud/trello/guides/rest-api/oauth-2-confidential-client-usage/)
at `https://auth.atlassian.com` (`/authorize`, `/oauth/token`, `offline_access`
for refresh) illustrates a confidential client. Verify public desktop eligibility,
callback, exchange, rotation, revocation/manual disconnect and provider review
before enabling on either OS. No relay or secret fallback.

Broker: verify issuer plus stable `/1/members/me` member ID across workspaces;
confirm identity scope separately (`read:member:trello` also exposes email and
memberships). Card links identify objects, not browser sessions; verify
multi-account opening. [Published limits](https://developer.atlassian.com/cloud/trello/guides/rest-api/rate-limits/):
300/10s per key, 100/10s per token, members 100/900s; confirm OAuth-specific
budgets and honor 429. Sources checked 2026-12-29; no live account verification.
