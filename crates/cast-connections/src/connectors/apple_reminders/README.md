# Reminders on this Mac — local only

Link `LocalReminders` into the signed macOS 14+ app. No public desktop
OAuth flow verified; no registration, tokens, network origins or API quotas.
No `mod.rs`: the Rust build registers those as direct account adapters.

Set [NSRemindersFullAccessUsageDescription](https://developer.apple.com/documentation/bundleresources/information-property-list/nsremindersfullaccessusagedescription).
Before an explicit `RemindersOnThisMac.requestAccess()` explain:
**macOS grants read and write access to all reminders. AeroCast only reads
from lists you choose after showing available lists.** Never prompt on refresh.
Verify [EventKit sandbox requirements](https://developer.apple.com/documentation/eventkit/accessing-the-event-store)
and signed consent/denial on Mac before enabling. Revoke in System Settings →
Privacy & Security → Reminders.

Use `discover()` for source/list names; start unchecked. Encrypt up to 32
source/list ID pairs locally. These identify synced lists, not verified accounts.
Reselect missing lists. Call `fetch(selected:now:remaining:)` per selection
on a cancellable worker for the private view. Shows up to 50 incomplete
reminders due today through the next six local days, including floating and
all-day dates. Render titles literally; no actions, notes, logging or cache.
Cancel and invalidate late replies on lock or disable, clear rows and delete
selections on disconnect.

Apple references: [permission](https://developer.apple.com/documentation/eventkit/ekeventstore/requestfullaccesstoreminders(completion:)),
[predicate](https://developer.apple.com/documentation/eventkit/ekeventstore/predicateforincompletereminders(withduedatestarting:ending:calendars:)),
[dates](https://developer.apple.com/documentation/eventkit/ekreminder/duedatecomponents),
[single batch](https://developer.apple.com/documentation/eventkit/ekeventstore/fetchreminders(matching:completion:)),
[cancellation](https://developer.apple.com/documentation/eventkit/ekeventstore/cancelfetchrequest(_:)).
Run `swift test` here on macOS under a heavy ticket. Fixtures use no live store.
