# Grafana dashboards · Open in app

Local bookmark only. Wire `shortcut.rs` outside the account registry; `mod.rs`
would auto-register an OAuth connector. Construct `ApprovedInstance::new`
from an independently approved canonical HTTPS origin (no trailing slash)
and positive organization ID. Pass the saved dashboard link to
`shortcut(&instance, bookmark)` and revalidate against current policy on
explicit activation. Example: `https://team.invalid/d/Ab_9-x/api-health?orgId=7`.
Root installations only; ASCII letters, digits, `_` and `-` in UID (1–40)
and slug (1–200). No time ranges, variables, short links or other parameters.

The browser session needs dashboard view access. Grafana determines the
signed-in user; the shortcut cannot verify identity or discover dashboards.
No app registration, scopes, API calls, quotas, credentials or cache.
Remove the local bookmark or instance approval to disable it.

Official sources checked 2026-12-29: [HTTP API authentication](https://grafana.com/docs/grafana/latest/developer-resources/api-reference/http-api/authentication/)
documents service-account tokens and on-prem basic auth; [Generic OAuth](https://grafana.com/docs/grafana/latest/setup-grafana/configure-access/configure-authentication/generic-oauth/)
uses an external provider for Grafana login. Neither documents a public
desktop grant for Grafana API access. [Dashboard links](https://grafana.com/docs/grafana/latest/visualizations/dashboards/build-dashboards/manage-dashboard-links/)
and [dashboard search examples](https://grafana.com/docs/grafana/latest/developer-resources/api-reference/http-api/api-legacy/folder_dashboard_search/)
show the dashboard route and organization parameter.
