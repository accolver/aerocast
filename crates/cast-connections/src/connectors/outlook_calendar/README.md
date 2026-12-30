# Outlook Calendar · `microsoft.calendar`

Opt-in, single Entra workforce tenant. The release owner must register separate
public desktop clients per platform (Windows, macOS, Linux) and environment.
Use `AEROCAST_MICROSOFT_DESKTOP_ID`, `AEROCAST_MICROSOFT_TENANT` (UUID) and
include `microsoft.calendar` in `AEROCAST_CONNECTIONS` only after validation.
System browser, [authorization code + S256 PKCE](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow)
at `https://login.microsoftonline.com/{tenant}/oauth2/v2.0`, no secret.
Register `http://127.0.0.1:<ephemeral>/oauth/microsoft` as a public-client
[loopback redirect](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url)
via the manifest; verify dynamic port matching before enabling. Tenant consent
policy, Conditional Access and mailbox availability can block use.

Delegated `User.Read` for [Graph /me](https://learn.microsoft.com/en-us/graph/api/user-get)
(tenant issuer + user ID, UPN for display), `offline_access` for refresh,
and [Calendars.ReadBasic](https://learn.microsoft.com/en-us/graph/permissions-reference#calendarsreadbasic)
for both GETs. Selection filters reads locally; consent covers basic events
across calendars. No mail, bodies, attachments or writes.

- `https://graph.microsoft.com/v1.0` · [list calendars](https://learn.microsoft.com/en-us/graph/api/user-list-calendars)
  for ID/name choices; [calendarView](https://learn.microsoft.com/en-us/graph/api/calendar-list-calendarview)
  per selected ID for seven days of occurrences. Show subject and local start
  or all-day label, skip cancellations and declines. The launcher also uses
  location and `onlineMeeting.joinUrl` for search and verified join actions.
- Open the [original Outlook item](https://learn.microsoft.com/en-us/graph/api/resources/event#weblink)
  using its mailbox item ID from the private connection view. Browser
  sign-in may be necessary. The broker binds activation to the grant revision.
- [Paging](https://learn.microsoft.com/en-us/graph/paging): require unchanged
  route and query plus one continuation. Broker caps 10 pages, 50 rows per
  selection. [Outlook limits](https://learn.microsoft.com/en-us/graph/throttling-limits#outlook-service-limits):
  10,000 requests/10 minutes and four concurrent per app/mailbox; broker handles 429.
- Disconnect locally to stop reads and clear credentials/selections. Remove
  consent separately via [My Apps](https://myapplications.microsoft.com/) or
  [tenant admin](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/manage-application-permissions).

Microsoft references checked 2026-12-29. Synthetic fixtures only; platform
sign-in, refresh, live paging, browser account isolation and revocation unverified.
