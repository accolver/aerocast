# Airtable Records (`airtable.records`, v1)

`connector()` is an inactive adapter pending provider policy and broker wiring.
No live sign-in or OS callback tested. Official references checked 2026-12-29:

- AeroCast must [register](https://airtable.com/developers/web/guides/oauth-integrations.md)
  separate public clients per OS/build at `https://airtable.com/create/oauth`.
  Supply support email, privacy policy and terms for distribution; enterprise
  admins may block access. Confirm distribution review and exact registered
  loopback port before enabling (do not assume ephemeral ports match).
- [OAuth](https://airtable.com/developers/web/api/oauth-reference.md): system
  browser, state, S256, exact HTTP localhost redirect (`127.0.0.1` allowed),
  `https://airtable.com/oauth2/v1/{authorize,token}`. No secret or Basic auth;
  send client ID. Serialize refresh and atomically replace rotated tokens
  (access 60 minutes, refresh 60 days unused). Verify Airtable +
  [whoami](https://airtable.com/developers/web/api/get-user-id-scopes.md)
  `id` and scopes, no email. Users grant bases or workspaces; prefer individual
  bases. Delete locally on disconnect; [revoke manually](https://support.airtable.com/articles/6811769763-third-party-integrations-via-oauth-overview)
  under Integrations → Third-party integrations → Revoke access.
- Read-only `https://api.airtable.com`: `schema.bases:read` lists
  [bases](https://airtable.com/developers/web/api/list-bases.md) and
  [schema](https://airtable.com/developers/web/api/get-base-schema.md)
  (first 10 bases per page, stop on truncation, 500 picker choices).
  `data.records:read` permits **all records** in granted bases. Recheck
  primary ID before requesting [records](https://airtable.com/developers/web/api/list-records.md)
  with only that field. Search up to 50 nonempty titles locally per table;
  keep title, table name and [grid link](https://support.airtable.com/docs/finding-airtable-ids)
  in private memory until lock/disconnect. No grid means no open action.
- **Broker requirement:** persist the full `app…:tbl…:fld…` selection encrypted.
  Only for this definition's fetch operations, after exact grant and duplicate
  argument checks, insert `connector_airtable::bound_base(id, name, params)?`
  as `resource` instead of the composite ID. Pin the declared paths and query
  masks. Never allow arbitrary path splitting. Enforce [limits](https://airtable.com/developers/web/api/rate-limits.md):
  5 requests/s/base, pause at least 30 s on 429; plan quotas also apply.
