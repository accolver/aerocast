# Implementing a direct connector (contract v1)

Work only in `crates/cast-connections/src/connectors/<slug>/`. Use a unique
snake_case directory, a `mod.rs` with `pub fn connector() -> impl Connector`,
and colocated synthetic fixtures, tests and provider notes. Use `use crate::*;`
inside the module. `build.rs` discovers candidates for offline unit tests.
Only entries in `REVIEWED` enter the account registry; Meet is a separate
Calendar view. No credentials or account are needed for fixtures. Do not edit
shared files. A module is trusted native code, not a plugin or a sandbox.

## Example

This compile-tested example uses fictional endpoints and cannot pass production
registration. In `mod.rs` replace the example's external import with `use crate::*;`.

```rust
use cast_connections::*;

struct Issues;
pub fn connector() -> impl Connector { Issues }

impl Connector for Issues {
    type Record = (String, String);

    fn definition(&self) -> Definition {
        Definition {
            id: "example.issues", version: 1, provider: "example",
            title: "My Issues", permission: "Read issue titles in selected projects.",
            scopes: &["issues.read"], links: &["https://app.example.invalid"],
            operations: &[
                Operation { name: "projects", phase: Phase::Discover,
                    origin: "https://api.example.invalid", path: "/projects",
                    query: &["fields=id,name"] },
                Operation { name: "issues", phase: Phase::Fetch,
                    origin: "https://api.example.invalid",
                    path: "/projects/{resource}/issues",
                    query: &["fields=title,webUrl", "limit", "cursor"] },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, _: Option<&str>) -> Result<Page<Resource>> {
        let data = c.get("projects", &[])?;
        let items = data.as_array().ok_or(Error::Invalid)?.iter().map(|p| {
            Ok(Resource {
                id: p["id"].as_str().ok_or(Error::Invalid)?.into(),
                label: p["name"].as_str().ok_or(Error::Invalid)?.into(),
            })
        }).collect::<Result<Vec<_>>>()?;
        Ok(Page { items, next: None })
    }

    fn fetch(&self, c: &mut dyn Client, _resource: &str, bounds: Bounds,
             cursor: Option<&str>) -> Result<Page<Self::Record>> {
        let limit = bounds.remaining.to_string();
        let mut args = vec![("limit", limit.as_str())];
        if let Some(value) = cursor { args.push(("cursor", value)); }
        let data = c.get("issues", &args)?;
        let items = data["items"].as_array().ok_or(Error::Invalid)?.iter()
            .take(bounds.remaining).map(|i| Ok((
                i["title"].as_str().ok_or(Error::Invalid)?.to_owned(),
                i["webUrl"].as_str().ok_or(Error::Invalid)?.to_owned(),
            ))).collect::<Result<Vec<_>>>()?;
        Ok(Page { items, next: data["next"].as_str().map(str::to_owned) })
    }

    fn present(&self, r: &Self::Record) -> Display {
        Display { title: r.0.clone(), detail: "Assigned to me".into() }
    }
    fn act(&self, r: &Self::Record) -> Action { Action::Open(r.1.clone()) }
}
```

## Contract

- One definition = one independently consented, read-only feature. Use an
  immutable ID and bump `version` for changes in what is requested or exposed.
  No background reads, writes, global search, AI, widgets or notifications
  by default. Selected Google and Microsoft calendars also feed the visible
  launcher and My Schedule via the daemon's calendar lane. Only verified
  meeting URLs become join actions; queries never leave the launcher.
  `permission` must state the real scope, including access beyond local filters.
- `discover` lists choices only. `fetch` runs separately for each saved ID.
  `Bounds.now` is Unix seconds; calendar windows are seven days, mail at most
  50 headers per folder. Respect `remaining`, bounded pagination (10 pages,
  50 rows per selection, 32 selections), and `c.check()?` between expensive
  steps. Return opaque cursors only. If a provider returns a next URL, validate
  its exact origin, path and fixed parameters and extract only its cursor.
- `Client::get` is the only network API. Supply a declared operation name,
  raw path parameter values and allowed query pairs. `{resource}` is supplied
  by the broker, either as a whole path segment or `key={resource}` in `query`.
  Other `{name}` path segments consume a parameter. `key=value` in `query`
  is fixed; `key` is optional and dynamic. No user-supplied URLs, headers,
  redirects, raw HTTP, remote previews or launcher query text. Never persist,
  print or log responses. Return only `Error` classes. No dependencies on
  other connectors or daemon internals.
- `present` returns literal text. `act` **describes** an action without executing
  it; it runs while mapping the page. Use `Action::None` or `Action::Open`
  with a validated account-specific HTTPS link. Reject login/redirect links,
  wrong accounts, unknown paths and untrusted meeting destinations in the
  adapter. The daemon additionally checks origin, grant, revision and explicit
  activation. Keep record bodies, attachments and image URLs out of rows.
- Unit-test the concrete adapter with a local `Client` implementation returning
  `serde_json::json!` fixtures. Assert operations, parameters, empty, malformed,
  paginated, expired, throttled, offline and cancelled cases. Include two
  accounts and hostile links. Add a local README with official references,
  verified public flow, minimum scopes, identity/tenant, selectors, retention,
  quotas, revocation, API origins and any review blockers. See
  [acceptance](oauth-connectors.md#8-delivery-and-acceptance).

## Shared registrations (final integrator only)

`providers.rs` owns trusted issuers, identity endpoints, audiences, permissions
and origins. `oauth.rs` owns PKCE, callback and exchange. `session.rs` owns
consent, selection, vault transactions, budgets and opaque actions. Only the
daemon's private worker calls `Session::run`. Discovery does not authorize
anything. Unknown definitions stay inactive; duplicate IDs or invalid known
definitions fail registry validation. Merge policies and
modules together. Never relax minimum scopes to make an adapter work.

| Slug | Definition ID | Provider | Allowed feature scopes |
| --- | --- | --- | --- |
| `google_calendar` | `google.calendar` | `google` | `https://www.googleapis.com/auth/calendar.calendarlist.readonly`, `https://www.googleapis.com/auth/calendar.events.readonly` |
| `google_calendar` (optional event creation) | `google.calendar` v2 | `google` | `https://www.googleapis.com/auth/calendar.calendarlist.readonly`, `https://www.googleapis.com/auth/calendar.events` |
| `gmail` | `google.gmail` | `google` | `https://www.googleapis.com/auth/gmail.metadata` |
| `outlook_calendar` | `microsoft.calendar` | `microsoft` | `Calendars.ReadBasic` |
| `outlook_mail` | `microsoft.mail` | `microsoft` | `Mail.ReadBasic` |
| `google_tasks` | `google.tasks` | `google` | `https://www.googleapis.com/auth/tasks.readonly` |
| `google_drive` | `google.drive` | `google` | `https://www.googleapis.com/auth/drive.metadata.readonly` |
| `youtube` | `google.youtube` | `google` | `https://www.googleapis.com/auth/youtube.readonly` |
| `google_meet` | `google.meet` | `google` | Requires enabled `google.calendar`, uses its grant and saved selections on explicit request |
| `microsoft_to_do` | `microsoft.todo` | `microsoft` | `Tasks.Read` |
| `microsoft_teams` | `microsoft.teams` | `microsoft` | `Team.ReadBasic.All`, `Channel.ReadBasic.All` |
| `onenote` | `microsoft.onenote` | `microsoft` | `Notes.Read` |
| `onedrive` | `microsoft.onedrive` | `microsoft` | `Files.Read` |
| `sharepoint` | `microsoft.sharepoint` | `microsoft` | `Sites.Read.All` |
| `spotify` | `spotify.playlists` | `spotify` | `playlist-read-private` |

For Gmail use the exact operations and field masks in `providers.rs`. A
`{message}` must come from the current selected label page. Never use `q`.
Other providers need a reviewed public flow, provider-specific identity and
policy added by integration before activation. Unsupported providers stay off.

Select reviewed IDs at build time with `AEROCAST_CONNECTIONS` (comma-separated,
empty by default, for example `google.calendar` without Gmail). Also supply
public build-time identifiers: `AEROCAST_GOOGLE_DESKTOP_ID` and
`AEROCAST_GOOGLE_DESKTOP_SECRET` (Google Desktop OAuth requires its
non-confidential installed-app `client_secret` on `/token` exchange and refresh
alongside PKCE S256; `openid email` for verified subject), or
`AEROCAST_MICROSOFT_DESKTOP_ID` and `AEROCAST_MICROSOFT_TENANT` (one tenant
UUID, Graph `User.Read` and `offline_access`). Use distinct development and
release registrations per platform. Redirect:
`http://127.0.0.1:<ephemeral>/oauth/<provider>`. No confidential server secret,
password, token, configurable endpoint or relay. Leave identifiers unset until
issuer rules, redirect, refresh, provider review and platform behavior are
verified. Gmail and Drive need independent restricted-scope
review. Pin `AEROCAST_SHAREPOINT_ORIGIN=https://TENANT.sharepoint.com`
for SharePoint and optionally `AEROCAST_ONEDRIVE_ORIGIN=https://TENANT-my.sharepoint.com`
to allow original OneDrive links (replace TENANT with the approved lowercase slug).
Spotify requires `AEROCAST_SPOTIFY_DESKTOP_ID`, PKCE, immutable `account_id`
and distribution approval. See each [catalog entry](integration-catalog.md)
for provider-specific requirements. Browser handoffs use the current browser session.

## Local inputs (optional, runtime)

Set `AEROCAST_LOCAL_SHORTCUTS` to the absolute path of a trusted private JSON
file (256 KiB, up to 100 entries). Open **Manage Connections → Local shortcuts**.
An entry is an array of strings, e.g.
`[["canva"], ["jira","example","ABC-42"], ["datadog","EU1","monitors"]]`.
The daemon reads the file on demand and rechecks the target on activation.
Use only your own approved sites and bookmarks, never credentials or share tokens.
Malformed entries reject the file. Supported argument order:

```text
calendly / canva / strava / todoist (no arguments)
jira site key                 clickup workspace space
monday account viewURL        notion-page / notion-database title id
confluence site space id title
box-file / box-folder id label
coda docID [pageSegment] title
evernote notebook title noteURL
nextcloud approvedHost        bitbucket workspace/repo
netlify project               vercel project branchSlug scope previewURL
datadog site dashboards|monitors
grafana approvedOrigin orgID dashboardURL
figma / figjam key label      miro title boardID
zendesk site ticket           freshdesk site ticket
intercom workspace conversation
webex selectedAccount approvedHost eventAccount unixSeconds meetingURL [more triples...]
```

Webex uses supplied occurrences only. Todoist requires a registered desktop
handler. For Asana, set `AEROCAST_ASANA_EXPORT` to an absolute My Tasks JSON
path (8 MiB maximum). The first 50 tasks appear in the same private view.
These files remain user-managed outside the vault. Unset the variables and
restart the daemon to remove access.

## Verification

Run offline from the repository root. On OpenChamber reserve a heavy slot
for **each** build/test and use its returned ticket:

```sh
node /home/openchamber/packages/web/build/bin/heavy.cjs wait connector-tests
node /home/openchamber/packages/web/build/bin/heavy.cjs claim TICKET -- cargo test --offline -j 3 -p cast-connections
```

Filter module tests with `connector_<slug>` after the package name. Final
integration also runs `cast-storage`, `cast-core`, `cast-plugins-builtin` and
`cast-daemon` tests. No live sign-in in automated tests.
