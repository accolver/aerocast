# Strava · Open in app

Wire `shortcut.rs::shortcut()` as a local command on explicit activation.
It opens [My Activities](https://www.strava.com/athlete/training) for the
browser session. Review the latest entry there. Strava may prompt for sign-in
and controls what its site displays. AeroCast reads or retains no activities,
routes or credentials. No permissions, registration, API quota or revocation
apply to this shortcut. No `mod.rs`: that would register an OAuth adapter.

[Strava authentication](https://developers.strava.com/docs/authentication/)
requires a registered app's confidential secret for code exchange and refresh.
No secretless PKCE flow is documented. The [activity list API](https://developers.strava.com/docs/reference/#api-Activities-getLoggedInAthleteActivities)
would require `activity:read` for Everyone and Followers activities, beyond
just the latest summary. Do not enable direct access.

[Strava Help](https://support.strava.com/en-us/articles/15401840-sharing-your-strava-activities)
identifies Training → My Activities. The signed-out URL redirected to Strava
login; the signed-in destination was not tested.
