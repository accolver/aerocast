# Open in Webex · local calendar shortcut

Include `shortcut.rs` as a local module, not via `mod.rs` (automatic OAuth
registration). Call `next_meeting` on demand with an opaque calendar account
ID, independently approved exact Webex site hostname, Unix seconds and active
timed events from selected calendars. Supply only structured meeting links.
The earliest supported scheduled or Personal Room link within seven days wins.
Show the account, site and **Open in Webex**; recheck selection, lock and
revision before explicit HTTPS activation. Webex controls the browser session.

No additional permissions, registration, API requests, quotas, tokens or
storage. Discard results when the source is disabled or locked. No Webex
identity verification or grant to revoke. Calendar access alone does not
authorize a new site. Unsupported links are skipped.

Official references checked 2026-12-29:
[Login with Webex](https://developer.webex.com/docs/login-with-webex#access-token-endpoint)
and [Integrations](https://developer.webex.com/docs/integrations) require
client authentication with a secret (body or Basic); PKCE adds a verifier.
No verified secretless exchange and refresh, so direct sign-in is blocked.
[Scheduled webLink example](https://developer.webex.com/blog/read-meetings-via-the-webex-api-in-node)
and [Personal Room links](https://help.webex.com/en-us/article/ql4cve/Webex-App-Join-a-Personal-Room-meeting)
inform the strict URL subset. `tests.rs` uses offline synthetic occurrences.
