# Google Meet via Calendar · `google.meet` v1

`connector()` is an on-demand Calendar view. With `google.calendar` and
`google.meet` enabled, choose **Find Meet links in selected calendars** under
the connected account. The view uses its existing grant and saved selections
with the same lock, revision and disconnect checks. No separate
sign-in, Meet API, write permission or second grant.

Verified Google references for the two GETs at `https://www.googleapis.com`:

- [CalendarList.list](https://developers.google.com/workspace/calendar/api/v3/reference/calendarList/list):
  `calendar.calendarlist.readonly` reads the subscribed list; show reader-or-better IDs/names.
- [Events.list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list):
  `calendar.events.readonly` can read events across **all** calendars. Locally
  request seven days of expanded events per selection: status, title, times,
  [hangoutLink and conference entry points](https://developers.google.com/workspace/calendar/api/v3/reference/events).
  Only canonical [Meet codes](https://developers.google.com/workspace/meet/api/reference/rest/v2/spaces)
  from the link or a video entry open `https://meet.google.com` on activation.
  The browser chooses the joining account; check it before joining. No auto-join.

Rows, codes and cursors are view-only in memory. Broker limits: 32 selections,
10 pages and 50 rows each; filtering may miss later meetings. Respect
[project and per-user minute quotas](https://developers.google.com/workspace/calendar/api/guides/quota).

AeroCast release owner: enable Calendar API and review consent/domain restrictions.
Reuse [Desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app)
(`AEROCAST_GOOGLE_DESKTOP_ID` and `AEROCAST_GOOGLE_DESKTOP_SECRET`, separate dev/release per OS, system browser,
S256 PKCE, `http://127.0.0.1:<port>/oauth/google`). Broker verifies
issuer, desktop audience and `sub` with `openid email`; Workspace policy applies.
Verify exchange, refresh and callback on macOS, Windows and Linux before release.
Disable clears local rows; provider revocation can invalidate the shared grant.
