# Calendly · Open in app

Include `shortcut.rs` as a separate module in `cast-connections` and expose
`shortcut()` to the launcher. Open only on explicit activation. Do not add
`mod.rs`: discovery would register an account connector. The fixed **My Account**
link uses the browser's current session. Check the account there, then use
[Scheduling → Copy link](https://calendly.com/help/how-to-share-your-scheduling-link)
or [Meetings → Upcoming](https://calendly.com/help/how-to-manage-your-meetings).
Calendly's help site links **My Account** to `/event_types/user/me`.

No registration, scopes, account selection, API calls, clipboard access or
retained data. AeroCast cannot list bookings or copy links directly.

[Calendly's registration rules](https://developer.calendly.com/docs/authentication/creating-an-oauth-app.md)
require HTTPS redirects in production. Sandbox HTTP localhost does not cover
AeroCast's production HTTP loopback callback. [Issuer metadata](https://calendly.com/.well-known/oauth-authorization-server)
advertises S256 and public token exchange but no device endpoint. Revisit
OAuth only after verifying a supported public desktop return flow.
