# Google Calendar · `google.calendar` v1

`connector()` provides an on-demand, read-only agenda. Google permits reading
the **whole** subscribed calendar list and events on **all** calendars.
Selections limit requests locally. Both GETs use `https://www.googleapis.com`:

- [CalendarList.list](https://developers.google.com/workspace/calendar/api/v3/reference/calendarList/list)
  (`calendar.calendarlist.readonly`): reader or better, IDs and display names.
- [Events.list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list)
  (`calendar.events.readonly`): only saved IDs, next seven days, expanded
  instances, status, title and [start/end](https://developers.google.com/workspace/calendar/api/v3/reference/events).
  Timed rows use system time; all-day dates remain floating. Session limits:
  32 selections, 10 pages and 50 rows per selection. Rows and cursors stay in
  memory; only the broker stores selections and credentials. The launcher
  additionally reads location, description, response status and conference
  details for local search and verified meeting actions. Calendar IDs do not
  identify browser accounts, so no account-specific web links are constructed.

**Optional event creation (v2)** uses a separate, account-bound consent step.
Register `https://www.googleapis.com/auth/calendar.events` in addition to the
read-only scopes. The upgraded grant replaces `calendar.events.readonly` with
`calendar.events` and keeps `calendar.calendarlist.readonly`. The broker saves
names and IDs of selected owner/writer calendars in the encrypted vault, and
only the built-in event form can request an [Events.insert](https://developers.google.com/workspace/calendar/api/v3/reference/events/insert)
on one of those calendars. Meet still uses only the read adapter.

## Registration and release gates

AeroCast release owner: enable Calendar API, configure consent and complete
[scope review](https://developers.google.com/workspace/calendar/api/auth).
Use separate development/release **Desktop app** registrations per platform
(macOS, Windows, Linux). Set `AEROCAST_GOOGLE_DESKTOP_ID` and
`AEROCAST_GOOGLE_DESKTOP_SECRET` (Google Desktop OAuth requires its
non-confidential installed-app `client_secret` on `/token` exchange and refresh)
and opt in with `AEROCAST_CONNECTIONS=google.calendar`. [Native OAuth](https://developers.google.com/identity/protocols/oauth2/native-app):
system browser, PKCE S256, `http://127.0.0.1:<port>/oauth/google`, no relay. Confirm callback path, exchange and refresh per OS before release.
No incremental authorization. [Identity](https://developers.google.com/identity/openid-connect/openid-connect):
`openid email`, Google issuer + `sub`, desktop client audience, verified email
for display; personal or Workspace subject to admin policy.

[Quotas](https://developers.google.com/workspace/calendar/api/guides/quota):
check project limits (documented 10,000/min project, 600/min/user/project).
Throttling goes to the broker. Google revocation via
`https://oauth2.googleapis.com/revoke` can affect related grants; distinguish
from local disconnect. Official references checked 2026-12-29; no live sign-in.
