# Vercel previews — Open in app

Wire `shortcut.rs` outside the account registry (`mod.rs` auto-registers).
Call `shortcut(project, branch_slug, scope, preview_url)` with locally saved
URL components and the **Visit Preview** link copied from a trusted PR.
Show the destination before explicit activation. Vercel's [Git branch
URL](https://vercel.com/docs/deployments/generated-urls) tracks the latest
deployment. Only standard, unshortened `vercel.app` branch aliases work.
Use the slug as displayed, not a raw Git ref. Matching the URL cannot prove
ownership, preview environment or deployment status.

No registration, API calls, quotas, credentials or account permissions.
The browser handles deployment protection. Delete the shortcut to forget it.

**Direct access blocked:** [Integration OAuth](https://vercel.com/docs/integrations/create-integration/vercel-api-integrations)
requires a secret. Sign in with Vercel supports [public clients (`none`)](https://vercel.com/docs/sign-in-with-vercel/manage-from-dashboard)
and [PKCE](https://vercel.com/docs/sign-in-with-vercel/authorization-server-api),
but [Deployments → Read Only](https://vercel.com/docs/sign-in-with-vercel/scopes-and-permissions)
is a private-beta project permission. Before enabling [deployment reads](https://vercel.com/docs/rest-api/deployments/list-deployments),
verify beta access, ephemeral loopback registration, subject/team/project
binding, refresh and revocation. Identity scopes alone are insufficient.
