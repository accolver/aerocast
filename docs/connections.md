# Connections · design proposal

**Default: direct OAuth from the desktop.** See the [connector architecture](oauth-connectors.md)
for the implementation plan, provider requirements and privacy guarantees.
The [integration catalog](integration-catalog.md) lists proposed services and launcher commands.

**Settings → Connections** answers “What can AeroCast see, and where will it appear?”
The launcher command **Manage Connections** opens the same view. This is a design
for future account access. Today's `.ics` files, subscribed feeds and one-off event
handoffs work independently.

## Connect a tool

The left column lists accounts and their state, with **Add account** at the bottom.
The right column shows the selected account, the last successful refresh, and one
row per permission. Use the same split view and keyboard traversal as Clipboard
History. Never show event titles or mail in Settings.

1. Pick **Calendars on this Mac**, **Google**, or **Microsoft**. Explain the source
   before opening an OS prompt or the system browser. A calendar already synced to
   macOS can be used without a second provider login.
2. Choose what to read. All switches start off. For Google, choosing Calendar
   shows “Read events from calendars you select. No Gmail access.” Mail has a
   separate switch, consent request and explanation. Show the actual provider
   grant, including when it covers more data than the display filter.
3. After consent, show the verified address and a checklist of calendars or mail
   folders. Select none initially. **Save** enables scoped commands. Global search,
   desktop widgets and notifications each require an additional explicit choice.
4. Show **Connected · Updated just now**, **Refresh**, and **Disconnect**.
   If access is denied, preserve existing grants and return to the requesting row.
   Expired credentials show **Reconnect** beside only the affected account.

## In the launcher

- **My Calendar** (`cal`) groups events by local day with time, calendar color
  and account. Select for location, organizer and meeting actions. Enter opens
  the original event. Show all-day events first. Deduplicate a subscribed calendar
  and a connected copy by iCalendar UID and occurrence start; keep account context.
- **My Inbox** (`mail`) opens a focused list of sender, subject, unread state and
  received time. Enter opens the message in its provider. Start with metadata
  only; no bodies, attachments, sending or marking as read. Local filtering
  searches only the loaded headers. No mail widget by default.
- Empty search: “No matching messages.” Empty account: “Choose folders.”
  Offline: show the last refresh time and the current in-memory results.
  Never substitute a different account when an action fails.

## Implementation boundary

Use a daemon-owned account registry keyed by issuer and stable account ID.
Keep selected calendar/folder IDs and credentials in local encrypted storage
protected by the OS keychain. Optionally connect native macOS calendars through EventKit
in the signed app, without scripting Calendar.app. Explain that native full
calendar access may allow writing even though this connector only reads.
Use system-browser OAuth with PKCE and a single-use state for cloud providers.
Request only calendar list/event read or mail metadata permissions as needed;
do not assume two features on the same account have independent provider tokens.

Fetch only selected sources, initially seven days of events and the latest 50
message headers per folder. Refresh on opening a stale view; background refresh
requires an enabled widget or notification. Never block typing on network I/O.
Use account-scoped cancellation and revision checks to reject late replies.
Keep private rows out of the root catalog, history, logs, extension APIs and AI
context. Clear rows on lock. Turning a feature off stops its jobs and purges
its data. If grants are shared, explain how to revoke the provider grant and
reconnect with fewer permissions. Disconnect removes local credentials and
caches immediately and attempts provider revocation; show a manual revocation
link on failure.

First release: direct Google Calendar access. Next: separately consented Gmail
headers, then Microsoft accounts. Native calendars are an independent option.
Verify that a
calendar-only account never requests mail, an interrupted sign-in adds no
account, and disconnect during refresh cannot repopulate results.
