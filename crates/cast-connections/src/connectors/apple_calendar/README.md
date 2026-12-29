# Calendars on this Mac — local only

Link the `LocalCalendar` Swift package into the signed macOS 14+ app.
No public desktop OAuth flow for iCloud Calendar was verified. Apple describes
[supported third-party apps](https://support.apple.com/en-us/102654), not a
public client registration. No OAuth registration, secrets, API origins,
network requests or remote quotas. No `mod.rs`: that would opt into automatic
OAuth discovery. This adapter reads the Mac's synced store, not a verified identity.

Before `CalendarsOnThisMac.requestAccess()` explain: **macOS grants read and
write access to all calendars. AeroCast only reads events from calendars you
select.** Never prompt on refresh. Set
[`NSCalendarsFullAccessUsageDescription`](https://developer.apple.com/documentation/bundleresources/information-property-list/nscalendarsfullaccessusagedescription)
and, for sandboxed builds, the
[Calendars entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.personal-information.calendars).
[EventKit has no read-only grant](https://developer.apple.com/documentation/eventkit/accessing-the-event-store).

On a cancellable worker, call `discover()` for labels and source/calendar
keys. Start unchecked; save up to 32 keys in encrypted local storage.
Call `fetch(selected:now:remaining:)` for the private agenda only. It sorts
up to 50 [enumerated occurrences](https://developer.apple.com/documentation/eventkit/ekeventstore/enumerateevents(matching:using:))
per calendar over seven days; enumeration order isn't guaranteed. Render
titles literally. No event actions, writes or persistent cache. Reselect
missing keys. On disconnect invalidate the revision, cancel work, discard
rows and delete selections. Revoke OS access in System Settings → Privacy &
Security → Calendars.

Host wiring and signed permission checks remain pending. On a Mac, run
`swift test` here under a heavy ticket; fixtures never instantiate EventKit.
