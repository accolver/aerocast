# Outlook Mail (`microsoft.mail`, v1)

On-demand, read-only Microsoft Graph (`https://graph.microsoft.com/v1.0`).
Delegated [Mail.ReadBasic](https://learn.microsoft.com/en-us/graph/permissions-reference#mailreadbasic)
is sufficient for **both** operations. It covers the whole signed-in mailbox
except bodies, previews, attachments and extended properties. Selection is a
local restriction. Consent separately from Calendar.

- [GET /me/mailFolders](https://learn.microsoft.com/en-us/graph/api/user-list-mailfolders?view=graph-rest-1.0):
  visible top-level folder IDs and names for the picker; no child traversal.
- [GET /me/mailFolders/{resource}/messages](https://learn.microsoft.com/en-us/graph/api/mailfolder-list-messages?view=graph-rest-1.0):
  newest 50 [headers](https://learn.microsoft.com/en-us/graph/api/resources/message?view=graph-rest-1.0)
  per saved folder (sender, subject, UTC receipt time, read state). Private view
  only, in memory; the broker owns saved selections and credentials. No open
  action: a browser account cannot be verified from `webLink`.

## Registration and release gates

AeroCast release owners must provision separate development/release Entra
public desktop registrations per OS (macOS/Linux). Set
`AEROCAST_MICROSOFT_DESKTOP_ID`, `AEROCAST_MICROSOFT_TENANT` (one organization
UUID), and include `microsoft.mail` in `AEROCAST_CONNECTIONS` only after review.
Broker: `login.microsoftonline.com`, tenant-specific [authorization code +
PKCE S256](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow),
system browser, no secret. Register the [loopback redirect](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url)
`http://127.0.0.1:<ephemeral>/oauth/microsoft` via the manifest; verify port
matching, refresh and tenant consent policy before release. Baseline `User.Read`
for Graph `/me` (tenant + object ID, not UPN), `offline_access` for refresh.
Local disconnect does not [revoke Entra consent](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/manage-application-permissions);
removal may affect other features sharing the registration.

[Outlook limits](https://learn.microsoft.com/en-us/graph/throttling-limits#outlook-service-limits):
10,000 requests per 10 minutes and four concurrent per app/mailbox. No adapter
retries. Check [paging](https://learn.microsoft.com/en-us/graph/api/user-list-messages?view=graph-rest-1.0)
at integration: only exact endpoint and matching query shapes are accepted;
the broker replays the opaque skip value and caps `$top` by remaining rows.
Microsoft recommends the complete next URL; other URL shapes fail closed.
Offline fixtures only; registration, account isolation and OS sign-in unverified.
