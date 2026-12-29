# Netlify deploys — Open in app

Wire `shortcut.rs` separately from OAuth discovery (a `mod.rs` would register
a connector). Pass a locally selected lowercase project slug to
`shortcut(ProjectName::try_from(name)?)`. Only on explicit activation, open
`https://app.netlify.com/projects/{site_name}/deploys`. Check the latest
deploy and choose its preview there. The browser session determines access;
the shortcut cannot verify ownership or detect renamed or reassigned names.

No registration, credentials, scopes, API calls, quota use, storage or
revocation. No status fetch or direct links to project-controlled content.
Netlify documents OAuth app registration with a client ID and secret and
manual API tokens. A secretless native flow and deploy-only read permissions
remain unverified, so direct account access is blocked.

Official references checked 2026-12-29: [Applications](https://docs.netlify.com/manage/workspaces-and-account/personal-user-settings/overview/#applications),
[API authentication](https://docs.netlify.com/api-and-cli-guides/api-guides/get-started-with-api/#authentication),
[Deploys dashboard](https://docs.netlify.com/deploy/deploy-overview/),
[Deploy Previews](https://docs.netlify.com/deploy/deploy-types/deploy-previews/).
