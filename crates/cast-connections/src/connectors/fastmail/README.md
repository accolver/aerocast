# Fastmail mail (`fastmail.mail`, inactive)

`connector()` lists primary-account mailboxes and reads up to 50 recent
senders and subjects per saved mailbox. Search locally in the private view.
Keep rows and cursors in memory only; purge on lock, disable or disconnect.
No verified account-specific message link, so no open action.

**Consent gate:** `urn:ietf:params:jmap:core` enables session discovery;
`urn:ietf:params:jmap:mail` enables both reads **and management of all mail**,
including bodies. Fastmail documents no metadata-only grant. Do not activate
under a metadata-only grant policy. No submission, calendar or write operations.

**Registration:** AeroCast needs separate public native registrations per
platform/environment via dynamic registration or client-ID metadata. Fastmail
documents no manual review for native loopback. Register `http://localhost/oauth/fastmail`;
use `http://127.0.0.1:<port>/oauth/fastmail` with browser code + S256 PKCE
and state. On `https://api.fastmail.com` use `/oauth/authorize`, `/oauth/refresh`
(exchange and refresh) and `/oauth/revoke`. Authorize each device separately;
serialize and atomically replace single-use refresh tokens. Never replay one.

**Broker gate:** v1 is GET-only. Both session operations need GET `/jmap/session`
bound to the verified Fastmail primary mail account ID, not username or shared
accounts. Confirm stable identity and the pinned `/jmap/api/` path before enabling.
Dispatch `mailboxes`/`headers` only as JSON POST via `jmap_request` with the
broker-bound account, saved mailbox (none for discovery) and ordered position,
limit parameters. Never forward raw bodies or put parameters in URLs. Each
page uses two method calls and respects `maxObjectsInGet`; honor broker budgets
and throttling. No live account, plan eligibility or OS flow verified.

Verified against [Fastmail OAuth and scopes](https://www.fastmail.com/dev/),
[Fastmail's query example](https://github.com/fastmail/JMAP-Samples/blob/main/javascript/top-ten.js),
[JMAP Core](https://www.rfc-editor.org/rfc/rfc8620) and
[JMAP Mail](https://www.rfc-editor.org/rfc/rfc8621).
