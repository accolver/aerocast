# Gmail headers (`google.gmail`, v1)

`connector()` exposes on-demand, read-only mail for the dedicated inbox.
Google grants **mailbox-wide** [gmail.metadata](https://developers.google.com/workspace/gmail/api/auth/scopes)
access; selected labels are AeroCast filters. No bodies, snippets, attachments,
writes or remote search (`q` is unavailable). All calls are GETs to
`https://gmail.googleapis.com/gmail/v1/users/me`:

- [labels.list](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.labels/list)
  returns selector IDs and names. The session owns saved selections.
- [messages.list](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list)
  pages IDs for one selected label. The session caps reads at 50 rows/10 pages
  per label. Gmail excludes spam and trash by default.
- [messages.get](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/get)
  requests metadata only for listed IDs. Verify ID and label membership;
  retain only From, Subject, unread state and [internalDate](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages)
  in memory for the view. Discard thread IDs. No thread action until the broker
  can bind a Gmail destination to the verified browser account.

## Registration gate

The release owner must enable Gmail API and configure separate development
and release [Desktop clients](https://developers.google.com/identity/protocols/oauth2/native-app)
per OS (Windows, macOS, Linux). Use system browser, S256 PKCE, ephemeral
`http://127.0.0.1:<port>/oauth/google`, no relay. Verify exchange,
refresh and callback on each OS before enabling `AEROCAST_GOOGLE_DESKTOP_ID` +
`AEROCAST_GOOGLE_DESKTOP_SECRET` and adding `google.gmail` to `AEROCAST_CONNECTIONS`. Request `openid email`
for [Google identity](https://developers.google.com/identity/openid-connect/openid-connect)
(issuer + `sub`, verified email for display) and separately consent Gmail
from Calendar. Workspace admins may block access. Complete [restricted-scope
review](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification)
and confirm assessment obligations before distribution.

[Quotas](https://developers.google.com/workspace/gmail/api/reference/quota):
1,200,000 units/min/project, 6,000/min/user/project; label list 1, message
list 5, metadata get 20. Propagate throttling to the broker. On disconnect,
clear local credentials and rows and attempt Google token revocation
(`https://oauth2.googleapis.com/revoke`); shared project grants may also
lose Calendar access. Official references checked without live sign-in.
