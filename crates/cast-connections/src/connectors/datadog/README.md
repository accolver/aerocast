# Datadog · Open in app

Include `shortcut.rs` outside the account registry (`mod.rs` triggers automatic
registration). Call `shortcut(site, View::Dashboards)` or use
`View::TriggeredMonitors` with an explicitly selected [site code](https://docs.datadoghq.com/getting_started/site/).
Open only on activation. Search the [dashboard list](https://docs.datadoghq.com/dashboards/list/)
or inspect [triggered monitors](https://docs.datadoghq.com/monitors/manage/)
(Alert, Warn or No Data) in Datadog. The browser session determines the account,
organization and permissions; the site alone cannot bind them.

No registration, scopes, keys, API calls, quotas, stored records or grants to
revoke in AeroCast. No launcher-side results. Datadog [requires an approved
Technology Partner integration](https://docs.datadoghq.com/extend/integrations/api_integration/)
and excludes standalone OAuth clients. [PKCE](https://docs.datadoghq.com/extend/authorization/oauth2_endpoints/)
does not remove the secret requirement for confidential clients. No verified
public desktop registration. Official references checked 2026-12-29.
