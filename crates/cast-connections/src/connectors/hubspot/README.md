# HubSpot — blocked (no connected account)

**Catalog goal:** find a company or deal in a selected HubSpot portal.
No permissions are requested, no records are retained, and there is no
registration or entry point.

HubSpot's [current OAuth guide](https://developers.hubspot.com/docs/apps/developer-platform/build-apps/authentication/oauth/working-with-oauth)
requires a client secret for code exchange and a production HTTPS redirect
on a domain. IP literals are unsupported; HTTP localhost is for testing.
The [versioned token API](https://developers.hubspot.com/docs/api-reference/latest/authentication/manage-oauth-tokens)
also requires the secret for exchange and refresh. Neither documents a
secretless public desktop flow with PKCE S256.

Revisit when HubSpot supports that flow and a compatible redirect. Verify
user and portal identity before enabling portal selection. Request only
[`crm.objects.companies.read` or `crm.objects.deals.read`](https://developers.hubspot.com/docs/apps/developer-platform/build-apps/authentication/scopes)
for the corresponding choice. Both allow more than reading names. Filter
loaded names locally; never send launcher text to HubSpot.

Contract v1 has no local import or standalone **Open in app** registration.
`build.rs` registers every `mod.rs` as a connector, so this directory
intentionally contains no adapter or fixture tests.
