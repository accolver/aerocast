# Bitbucket Cloud · Open in app

Include `shortcut.rs` outside the account registry. `shortcut("workspace/repo_slug")`
returns an optional display row and open action for a selected repository’s
[pull request list](https://bitbucket.org/atlassian/atlaskit-mk-2/pull-requests/).
Use configured slugs only, never launcher text. Open on explicit activation.
The browser chooses the account; Bitbucket checks repository access. No
registration, scopes, credentials, API requests, quotas, retention or revocation
in AeroCast. No in-launcher PR listing. `mod.rs` would trigger account discovery.

Atlassian’s [consumer setup](https://support.atlassian.com/bitbucket-cloud/docs/use-oauth-on-bitbucket-cloud/)
requires a workspace consumer, callback, key and secret. The
[OAuth exchange and scopes](https://developer.atlassian.com/cloud/bitbucket/rest/intro/#oauth-2-0)
document Basic client authentication with the secret, no verified public
PKCE or device flow. [Listing PRs](https://developer.atlassian.com/cloud/bitbucket/rest/api-group-pullrequests/)
on `https://api.bitbucket.org` requires OAuth `pullrequest`, which includes
repository reads, comments and task changes. Direct support needs both a
verified public desktop flow and a read-only grant.
