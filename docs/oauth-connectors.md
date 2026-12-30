# Direct OAuth connectors for AeroCast

**Status:** Proposed · **Decision:** Use direct desktop OAuth as the default for cloud services.
**Companion:** [Connections settings and launcher experience](connections.md).

Users should be able to connect a work calendar, a personal inbox and a team
task tracker without creating an AeroCast account, registering their own OAuth
apps or trusting an AeroCast server with their data. AeroCast registers a public
desktop client with each supported provider. The installed app handles sign-in,
token renewal, API requests, search and disconnect on the user's machine.

The architectural test: **with all AeroCast-operated domains blocked, an installed
build can connect, refresh, read, act and disconnect** using only the provider,
its identity service and the user's existing sign-in infrastructure.

## 1. Trust and compatibility

```mermaid
flowchart LR
    UI[Settings and launcher] -->|Typed intents| D
    subgraph Device
        D[Daemon: account and consent manager] --> B[OAuth broker]
        D --> C[Calendar, mail, tasks, other connectors]
        C -->|Named operation| H[Authorized HTTP client]
        B --> V[Encrypted local vault]
        H -->|Request access for grant| B
        C --> R[Private in-memory results]
    end
    R -->|Display fields only| UI
    B -->|Open sign-in| W[System browser]
    W <-->|Sign in and consent| P[Provider identity service]
    W -->|One-use loopback callback| B
    B <-->|Exchange, refresh, revoke| P
    H <-->|HTTPS| A[Provider API]
```

The browser sends the authorization response to a temporary listener on the
same device. It is not a public service. No callback relay, hosted token vault,
remote index, hosted webhook receiver or AeroCast analytics endpoint participates.
The provider still knows the client ID, account, network address and API activity.
The user trusts their installed build, OS, browser and provider. Local encryption
does not protect a compromised, unlocked desktop.

Assess each provider **before** promising a connector:

| Provider supports | Decision |
| --- | --- |
| Public native client, authorization code + PKCE S256, loopback redirect | Preferred. Open the system browser and bind locally. |
| Public native client, PKCE and a verified app redirect | Allow after platform-specific ownership and callback routing tests. |
| Public device authorization grant only | Optional reviewed adapter. Show the official verification URL and code; honor expiry, polling interval, cancellation and `slow_down`. |
| Confidential client secret, hosted callback or hosted webhook required for the feature | Do not ship that flow. Offer a documented local alternative if available, or mark the feature unsupported. |

A shipped desktop binary cannot keep an OAuth client secret confidential. Public
registration values are not proof of client identity. Never embed a confidential
server secret, silently proxy a request or ask users for their provider passwords.
Where a provider's native desktop registration requires a non-confidential
installed-app `client_secret` alongside PKCE S256 (such as Google Desktop OAuth
clients at `oauth2.googleapis.com/token`), treat it strictly as a non-secret
build-time identifier and send it only in the HTTPS token POST body, never in
authorize URLs, logs, UI or the local vault.
Native OS accounts, files and manually supplied tokens remain separate adapters.
Bring-your-own registration may be useful for enterprise deployments, but is
not a prerequisite for ordinary users.

## 2. One identity provider, many connectors

Separate **authentication** from **what a tool does**. Google is a provider;
Calendar and Gmail are connectors. Two Google accounts are separate identities.
One account can have multiple grants, and a grant can cover multiple connectors.
Never assume either one token per tool or one token per provider.

| Component | Owns | Does not own |
| --- | --- | --- |
| Provider adapter | Trusted issuer rules, public client registrations by platform, supported flows, identity lookup, scope mapping, refresh and revocation semantics | Launcher rows or product settings |
| Account manager | Account identities, consent, enabled features, selected resources, revisions and lifecycle | Provider-specific payload parsing |
| OAuth broker and vault | Pending flows, token exchange, scoped credential lookup, renewal, deletion and revocation | Raw access by UI, scripts or extensions |
| Authorized HTTP client | Origin and method checks, token attachment, timeouts, response limits, rate budgets and redaction | Arbitrary URLs supplied by UI or provider content |
| Connector | Resource discovery, typed operations, pagination, mapping to display models, typed actions and freshness policy | Credentials, browser callbacks or global account state |
| Private views | Scoped search, explicit display choices, account identity on every result | Persistent catalog entries or authority to perform arbitrary requests |

### Fit with the current repository

- Introduce a proposed `cast-connections` library owned by `cast-daemon`.
  Run browser, keychain and network work on cancellable workers. Deliver typed
  completions to the Brain; never hold the catalog lock across I/O.
- `cast-ext-host/src/oauth.rs` already has PKCE, callback and token helpers.
  Extract reusable flow primitives behind compatibility tests; prefer maintained
  OAuth/OIDC libraries for protocol validation. Keep `cast-daemon/src/extensions.rs`
  extension callbacks, `HostBridge` credentials and plugin storage isolated.
  A plugin ID or an extension's `oauth_hosts` capability never grants access to
  a built-in account. Existing extensions continue to own their own grants.
- Build a private namespace in `cast-storage` backed by `cast-platform` keychain
  facilities. Reuse the key protection pattern documented for [Todoist](todoist.md),
  not its personal-token configuration. No new account credentials in TOML,
  environment variables, CLI arguments or exportable plugin preferences.
- Keep `cast-plugins-builtin` responsible for commands and presentation, `cast-core`
  for view state and ticket validation, `cast-protocol` for display-safe intents
  and `cast-ui` for rendering. Reuse agenda and meeting-link validation from
  [Calendar](calendar.md). Generalize the private-list lifecycle without sharing
  clipboard-specific types, filters or persistence.
- Start with reviewed, compiled-in Rust adapters. A catalog entry cannot define
  token endpoints or execute network code. A future third-party connector SDK
  requires its own isolation and consent design.

## 3. Connector contract

Each connector contributes a versioned definition reviewed with its implementation.
Example, **illustrative, not a user-editable configuration**:

```yaml
id: google.calendar
version: 1
provider: google
resources: calendar
features:
  agenda:
    operations: [list_calendars, list_events]
    scopes:
      - https://www.googleapis.com/auth/calendar.calendarlist.readonly
      - https://www.googleapis.com/auth/calendar.events.readonly
    surfaces: [calendar_view, widget, global_search]
    default_surfaces: [calendar_view]
    cache: memory
operations:
  list_calendars: {method: GET, origin: https://www.googleapis.com, path: /calendar/v3/users/me/calendarList}
  list_events: {method: GET, origin: https://www.googleapis.com, path: "/calendar/v3/calendars/{calendar_id}/events"}
```

The registry rejects duplicate IDs, unknown operations, unsupported scope sets
and undeclared origins. Register separate API audiences when required. Adding a
permission, write operation or display surface never opts existing accounts in.
The provider owns authentication endpoints separately from API routes.

Implement four operations for a connector. These are conceptual interfaces,
not a dependency on a particular OAuth SDK:

| Operation | Input → output |
| --- | --- |
| `discover` | Verified account → selectable calendars, folders, projects or repositories |
| `fetch` | Account, feature, selected resources, bounds and opaque cursor → page of typed records, next cursor and freshness |
| `present` | Typed record and allowed surface → minimal row, detail and permitted action IDs |
| `act` | Explicit intent, account-bound record handle and validated fields → result or recoverable error |

The worker passes a capability-limited client and cancellation context. A connector
requests a named operation with structured parameters. The client encodes path
segments, validates resource ownership and attaches a token only to the approved
HTTPS origin. Reject cross-origin redirects, untrusted pagination URLs and
unbounded responses. Treat titles, HTML, links and attachments as untrusted
content. Render text, never active HTML. Do not automatically fetch remote images.

Use shared models where useful (`Event`, `MessageHeader`, `Task`, `Issue`),
but do not require every service to fit an inbox. A new read-only connector
should need a definition, mapping code, fixtures and command registration, not
another callback handler, account database or settings screen.

## 4. Account and permission model

| Record | Key and contents | Lifetime |
| --- | --- | --- |
| Account | Local opaque ID; verified issuer, stable provider subject and tenant/workspace when applicable; display label | Encrypted, local only |
| Grant | Opaque ID bound to account, registration, audience and provider consent boundary; actual granted scopes, expiry and refresh credential reference | Encrypted, local only |
| Subscription | Account + connector + feature; selected resource IDs, surfaces, refresh preference and revision | Encrypted, local only |
| Pending authorization | Provider, registration, expected account if reconnecting, exact redirect, state, verifier, optional OIDC nonce and deadline | Memory until completion, cancel, lock or timeout |
| Session | Access token, in-flight requests, private records, cursors and action handles | Memory; purge on lock, disconnect or exit |

Identify accounts by verified provider identity, not a mutable email address.
Use validated OIDC issuer and subject where available, otherwise an authenticated
identity endpoint with a documented stable ID. Bind workspace and tenant explicitly.
Show account labels to humans, opaque handles to the UI. Never merge accounts
across registrations by email.

**Effective access is the intersection of provider grants, enabled features,
selected resources and allowed surfaces.** Resource discovery is permitted only
for the setup picker after consent. No resources selected means no content reads.
Explain the difference between the provider's actual grant and AeroCast's local
filters. A checked calendar does not narrow Google's grant to that calendar.

Example: Alex connects Google Calendar for work, then enables Gmail. Request
mail metadata only at that second step, using the provider's supported consent
flow. If denied, retain the calendar connection where still authorized. If
Google returns a combined grant, record exactly what it granted. Turning Gmail
off stops all mail requests and purges mail immediately, even if the grant still
includes mail. Show **Remove access at Google** and the impact on Calendar if
revocation is shared. Never describe local disablement as remote revocation.

## 5. Sign-in and lifecycle

1. **Start from a user action.** Show the provider, requested features, read/write
   access and destination of data. Use the registered desktop client for this
   build and OS. Keep development and production registrations separate.
2. **Bind before opening the browser.** For loopback, listen on a literal
   loopback address with an ephemeral port where supported. Use the exact
   registered redirect rules. Generate fresh unpredictable state and a PKCE
   verifier, send its S256 challenge and, for OIDC, a nonce. No embedded webview.
3. **Validate the response.** Limit request size and lifetime. Check method,
   host, port, path, single-use state, expected provider and issuer binding.
   Reject ambiguous parameters, expired attempts, replay and provider mix-ups.
   Use distinct callbacks per issuer where issuer identification is unavailable.
   Return a static, no-store browser completion page without codes or external
   assets. Close the listener and discard pending material.
4. **Exchange directly.** Send the code, exact redirect and verifier to the
   registered token endpoint. Validate identity, audience, expiry and granted
   scopes. Reconnecting the wrong account must not replace the original. Reject
   missing required scopes for that feature. Never log raw OAuth responses.
5. **Commit and select.** Store the credential and account binding consistently.
   If storage fails, discard the session and offer retry; never fall back to
   plaintext. Present resource choices. Save enables only the selected features.
   A canceled new setup removes provisional local state without revoking an
   unrelated existing grant.
6. **Refresh on demand.** Share one in-flight refresh per grant. Replace rotated
   refresh tokens atomically; retain the current one if the provider omits a
   replacement and its contract allows reuse. Never let an older completion
   overwrite a newer grant. If the provider invalidates a token before its
   replacement can be saved, require reconnection.

| Condition | User experience and recovery |
| --- | --- |
| Offline or provider outage | Show stale results with last successful update; retry with bounded backoff and jitter. |
| 401 or expired access | Refresh once and retry a safe read once. On invalid grant, stop jobs and show Reconnect. |
| 403 or missing permission | Explain the missing permission or administrator restriction. Never open consent automatically. |
| 429 | Respect `Retry-After` and the provider/account budget; coalesce refreshes. |
| Lock or keychain unavailable | Cancel flows and work, purge memory and hide private views. Unlock does not open a browser. |
| Disconnect | Invalidate the account revision first, cancel jobs and delete local state. Attempt bounded provider revocation with the captured credential where supported. If offline, discard it and show the provider's manual revocation path. |

Keep **Disable feature**, **Disconnect account** and **Revoke provider access**
distinct. If revocation would affect other active grants or devices, disclose
the scope before the action. Never retain a disconnected credential for later
retry. A provider that does not support offline access must show its actual
session lifetime rather than promising background refresh.

## 6. Data, search and actions

- Fetch on opening a stale view. Use bounded pagination and per-account quotas;
  refresh in the background only for explicitly enabled surfaces. No polling
  while locked. Use provider delta cursors when supported; reset an expired
  cursor with a bounded reread of selected resources.
- Tag work with lock epoch, account ID, grant revision, subscription revision
  and view ticket. Check before dispatch and before committing. A late page
  cannot restore removed data or overwrite a newer search. A disconnected
  account cannot silently fall back to another one.
- Search locally over loaded records. Never transmit launcher keystrokes.
  Provider-side search, if added, must be a separate explicit action naming
  the destination. Global search is off by default; when enabled, merge
  transient results at display time without persisting private rows or queries.
- Keep records out of frecency, search history, public IPC, crash attachments,
  backups, [sync](sync.md), extension storage and AI context. Log only connector
  ID, operation, coarse failure class and timing. No account labels, callback
  URLs, authorization headers, subjects, resource IDs or response bodies.
- Open provider links only on activation; validate the destination and account.
  Mutation features need separate opt-in, declared write scopes and an explicit
  action showing the target account. Never retry a timed-out mutation without
  provider-supported idempotency or reconciliation. Do not duplicate the
  existing one-off Calendar handoff with a second API write.

## 7. First connectors and expansion

See the [proposed integration catalog](integration-catalog.md) for named candidates,
the first useful action for each, and the order in which to evaluate them.

| Connector | First useful slice | What it proves |
| --- | --- | --- |
| Google Calendar | Choose calendars, show seven days of events, open original or join a verified meeting | Browser sign-in, resource selection, time zones, recurring events and private views |
| Gmail | Opt in separately; latest 50 message headers per selected label, unread state, open in Gmail | Shared grants, privacy controls, pagination and bounded metadata reads |
| Microsoft Graph | Read selected Outlook calendars, then mail in a separate permission step | Second issuer, tenant policy, audience isolation and independent registrations |
| Developer tools | Read assigned issues or review requests from a compatible provider | Repository selection, workspace identity and non-calendar result types |
| Tasks and collaboration | Selected project tasks or channel mentions where native OAuth is supported | Incremental refresh, provider-specific quotas and later explicit writes |

Google Calendar starts with the two read scopes in the example. Gmail requests
`https://www.googleapis.com/auth/gmail.metadata` separately. List IDs by label,
then fetch only required metadata and selected headers; never request bodies,
snippets or attachments. Filter locally rather than using Gmail's `q` with this
scope. Gmail metadata is a **restricted scope**. Confirm provider verification,
data-use and assessment obligations before public distribution. Local-only
operation is not a blanket exemption. Gate Gmail independently so its review
does not require requesting mail access from calendar users.

For Google development, create a desktop OAuth registration, enable only the
APIs under test, configure consent branding and test accounts, and exercise
expiry and reconnect. Production release needs owned registrations, support
and privacy URLs, reviewed scopes and a plan for registration changes. A public
website for disclosures is not an authorization relay.

## 8. Delivery and acceptance

1. **Foundation:** implement the broker, vault, registry and typed HTTP boundary
   against a local fake provider. Test callback replay, two concurrent accounts,
   refresh rotation, cancellation, lock and denied keychain access.
2. **Vertical slice:** ship Google Calendar behind an opt-in flag. Verify setup,
   picker, launcher, agenda, offline state, reconnect and disconnect on macOS
   and Linux. Keep native calendar reading and `.ics` imports independent.
3. **Second connector:** add Gmail without a second auth implementation. Verify
   no mail requests before consent, no body fields in responses or caches, and
   no calendar disruption on denied mail authorization.
4. **Second provider:** add Microsoft calendar reading. Move only demonstrated
   common behavior into the framework. Verify tenant isolation and different
   provider revocation behavior before expanding the catalog.

### Required for every new connector

- [ ] Record provider docs, registration owner, supported desktop flows per OS,
      identity key, tenant rules, API audiences and revocation behavior.
- [ ] Map every operation to minimum scopes, read/write classification, resource
      selector, display surfaces, returned fields and retention policy.
- [ ] Supply synthetic fixtures for empty, paginated, malformed, expired,
      throttled and offline responses. Never commit real account data.
- [ ] Test two accounts, consent denial, scope reduction, lock during refresh,
      stale view replies, disconnect during pagination and credential deletion.
- [ ] Inspect outbound destinations with AeroCast domains blocked. Verify no
      private values reach logs, exports, search history, plugins or AI.
- [ ] Complete provider review, document setup and limitations, and provide a
      local disable switch that stops requests without a software update.

**References:** [OAuth for Native Apps (RFC 8252)](https://www.rfc-editor.org/rfc/rfc8252),
[OAuth Security BCP (RFC 9700)](https://www.rfc-editor.org/rfc/rfc9700),
[Device Authorization (RFC 8628)](https://www.rfc-editor.org/rfc/rfc8628),
[Google native OAuth](https://developers.google.com/identity/protocols/oauth2/native-app),
[Calendar scopes](https://developers.google.com/workspace/calendar/api/auth),
[Gmail scopes](https://developers.google.com/workspace/gmail/api/auth/scopes),
[Gmail message listing](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list),
[Microsoft desktop authentication](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-configuration).
