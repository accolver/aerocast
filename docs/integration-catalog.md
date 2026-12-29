# AeroCast integration catalog

The first experience is the product goal. **Current slice or gate** describes
what exists now. Status links lead to provider notes and sources. No live
account, production registration or platform approval has been verified.
The [connector architecture](oauth-connectors.md) defines the technical acceptance
criteria. [Connections](connections.md) describes how users opt in.

## Where to start

1. **Google Calendar → Gmail.** Give people today's schedule and an optional
   inbox. Prove that two tools can share one identity without bundling consent.
   Release Calendar independently of Gmail's restricted-scope review.
2. **Outlook Calendar → Outlook Mail.** Test the same experiences with a second
   provider, work accounts and administrator policies.
3. **GitHub → Linear → Todoist.** Build a daily queue of reviews, issues and
   tasks. Preserve the [existing Todoist token setup](todoist.md) while evaluating
   a simpler sign-in option.
4. **Google Drive → OneDrive → Dropbox.** Start with recent files and open the
   original. Avoid downloading or indexing file contents.
5. **Slack → Teams → Notion.** Prioritize navigation to selected workspaces,
   conversations and pages. Evaluate provider restrictions before promising
   message access.

The order reflects everyday launcher utility and reuse of existing work, not
market share. A tool can move up if it fits an existing provider and needs no
additional permissions. Never enable another service just because it shares a login.

## Implementation status · 61 integrations

- **Implemented (14):** offline-tested and wired behind build flags. Thirteen
  account connectors plus a Calendar-backed Meet view. All default off.
- **Unverified (11):** fixture-tested candidates without a complete reviewed
  provider or transport configuration. Test builds only, no registration.
- **Local-only (27):** 25 local file/shortcut adapters in the private launcher
  and two standalone Apple packages awaiting host integration. No OAuth.
- **Blocked (9):** missing a safe permission, required operation or supported
  sign-in flow. Any prototype is test-only; HubSpot has documentation only.

See [build and local input setup](connector-implementation.md#shared-registrations-final-integrator-only).
The status here supersedes pre-integration wiring notes in module READMEs.

**First** means the initial implementation sequence above. **Next** means a
follow-on candidate. **Explore** means validate user value, access policy or
delivery method first. These priorities are not release commitments.

For every cloud service, first verify the provider accepts a public desktop
client without a confidential secret or hosted relay. Where that fails, offer
an explicitly labeled **Open in app** shortcut or a local adapter if useful.
Neither is a connected account. Apple system sources below are intentionally
native alternatives. No service gets an exception to the no-proxy rule.

### Calendar, email and scheduling

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Google Calendar | See today's events from chosen calendars and join the next call | First | [Implemented](../crates/cast-connections/src/connectors/google_calendar/README.md) | `google.calendar` · Seven days; display only |
| Gmail | Browse unread headers from selected labels and open the original thread | First | [Implemented](../crates/cast-connections/src/connectors/gmail/README.md) | `google.gmail` · Headers only; restricted scope, no thread opening |
| Outlook Calendar | See work meetings and join the next one under the right account | First | [Implemented](../crates/cast-connections/src/connectors/outlook_calendar/README.md) | `microsoft.calendar` · Seven days; join through Outlook |
| Outlook Mail | Browse recent senders and subjects in selected folders | First | [Implemented](../crates/cast-connections/src/connectors/outlook_mail/README.md) | `microsoft.mail` · Headers only, no browser handoff |
| Apple Calendar | Read calendars already synced to the Mac through native permission | Next | [Local-only](../crates/cast-connections/src/connectors/apple_calendar/README.md) | EventKit package; signed macOS host and consent pending |
| Fastmail | Find recent mail by sender or subject in a chosen mailbox | Explore | [Blocked](../crates/cast-connections/src/connectors/fastmail/README.md) | JMAP POST unavailable; mail grant includes writes |
| Calendly | Find upcoming bookings and copy a scheduling link | Next | [Local-only](../crates/cast-connections/src/connectors/calendly/README.md) | Bookings in browser; production OAuth requires HTTPS |
| Cal.com | Find and copy a personal or team booking link | Explore | [Unverified](../crates/cast-connections/src/connectors/cal_com/README.md) | Personal links; exact callback, identity and version header pending |

### Messaging and meetings

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Slack | Jump to a favorite channel in the right workspace | Next | [Unverified](../crates/cast-connections/src/connectors/slack/README.md) | Public channels; user-token rotation and workspace binding pending |
| Microsoft Teams | Open a selected team or channel without searching across tenants | Next | [Implemented](../crates/cast-connections/src/connectors/microsoft_teams/README.md) | `microsoft.teams` · Joined teams and channels, no messages |
| Zoom | Find an upcoming hosted meeting and open its join link | Next | [Unverified](../crates/cast-connections/src/connectors/zoom/README.md) | Hosted meetings; identity, lifecycle and Marketplace approval pending |
| Google Meet | Join from an existing calendar event without a second grant | Next | [Implemented](../crates/cast-connections/src/connectors/google_meet/README.md) | `google.meet` · Explicit view of saved Google Calendar selections only |
| Google Chat | Jump to a selected space | Explore | [Blocked](../crates/cast-connections/src/connectors/google_chat/README.md) | Space list prototype; no account-bound jump |
| Discord | Open a favorite server or channel without reading chat history | Explore | [Unverified](../crates/cast-connections/src/connectors/discord/README.md) | Servers only; callback, account routing and revocation pending |
| Webex | Open the next scheduled meeting | Explore | [Local-only](../crates/cast-connections/src/connectors/webex/README.md) | Next meeting in supplied local occurrences; no calendar sync |

### Tasks and project management

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Linear | Find assigned issues by identifier or title | Next | [Blocked](../crates/cast-connections/src/connectors/linear/README.md) | Fixed GraphQL POST unsupported |
| Todoist | View today's tasks across selected projects using a connected account | Next | [Local-only](../crates/cast-connections/src/connectors/todoist/README.md) | Today in desktop app; production OAuth requires HTTPS |
| Microsoft To Do | Browse due tasks from chosen lists | Next | [Implemented](../crates/cast-connections/src/connectors/microsoft_to_do/README.md) | `microsoft.todo` · Due tasks, display only |
| Google Tasks | See overdue and upcoming items by list | Next | [Implemented](../crates/cast-connections/src/connectors/google_tasks/README.md) | `google.tasks` · Selected lists, display only |
| Apple Reminders | Show due reminders through native Mac permission | Next | [Local-only](../crates/cast-connections/src/connectors/apple_reminders/README.md) | EventKit package; signed macOS host and consent pending |
| Jira Cloud | Open a ticket by key or browse assigned work | Next | [Local-only](../crates/cast-connections/src/connectors/jira_cloud/README.md) | Site and ticket key; no assigned-work discovery |
| Asana | Find tasks assigned to me in a chosen workspace | Next | [Local-only](../crates/cast-connections/src/connectors/asana/README.md) | Selected My Tasks JSON export, first 50 rows |
| Trello | Find a card on a selected board and open it | Next | [Unverified](../crates/cast-connections/src/connectors/trello/README.md) | Board reads; non-Power-Up public flow and identity pending |
| ClickUp | Browse assigned tasks by space | Explore | [Local-only](../crates/cast-connections/src/connectors/clickup/README.md) | Workspace and space; use Me Mode in ClickUp |
| monday.com | Find items assigned to me on selected boards | Explore | [Local-only](../crates/cast-connections/src/connectors/monday_com/README.md) | Saved board view; configure Me filter in monday.com |
| Basecamp | Open a project's outstanding to-dos | Explore | [Unverified](../crates/cast-connections/src/connectors/basecamp/README.md) | First page; account binding, registration and User-Agent pending |
| Airtable | Find a record by its primary field in an approved table | Explore | [Unverified](../crates/cast-connections/src/connectors/airtable/README.md) | Composite selectors, rate enforcement and callback pending |

### Files, notes and knowledge

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Google Drive | Reopen recent Docs, Sheets, Slides and other files by title | Next | [Implemented](../crates/cast-connections/src/connectors/google_drive/README.md) | `google.drive` · Recent metadata; restricted scope |
| OneDrive | Find recent work or personal files by name | Next | [Implemented](../crates/cast-connections/src/connectors/onedrive/README.md) | `microsoft.onedrive` · Work folders only; optional pinned original links |
| Dropbox | Jump to files in selected folders | Next | [Blocked](../crates/cast-connections/src/connectors/dropbox/README.md) | JSON POST unsupported; full-account metadata review needed |
| Notion | Open a shared page or database by title | Next | [Local-only](../crates/cast-connections/src/connectors/notion/README.md) | Saved page or database ID |
| Confluence Cloud | Find pages in selected spaces | Next | [Local-only](../crates/cast-connections/src/connectors/confluence_cloud/README.md) | Saved site, space and page bookmark |
| SharePoint | Open a team site or document library | Next | [Implemented](../crates/cast-connections/src/connectors/sharepoint/README.md) | `microsoft.sharepoint` · Followed sites; pinned tenant origin required |
| OneNote | Find a page by notebook and section | Explore | [Implemented](../crates/cast-connections/src/connectors/onenote/README.md) | `microsoft.onenote` · Page titles in selected sections |
| Box | Browse recent documents from selected folders | Explore | [Local-only](../crates/cast-connections/src/connectors/box/README.md) | Saved file or folder ID; no recents |
| Evernote | Reopen a note by title from a chosen notebook | Explore | [Local-only](../crates/cast-connections/src/connectors/evernote/README.md) | Private note bookmarks; no sync |
| Coda | Jump to a document or page | Explore | [Local-only](../crates/cast-connections/src/connectors/coda/README.md) | Saved document or page |
| Nextcloud | Find files on a user-approved server | Explore | [Local-only](../crates/cast-connections/src/connectors/nextcloud/README.md) | Approved host, root installation only |

### Engineering, deployments and incidents

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| GitHub | See pull requests awaiting my review and assigned issues | Next | [Blocked](../crates/cast-connections/src/connectors/github/README.md) | Device grant unsupported; prototype covers public work only |
| GitLab | Open merge requests and inspect failed pipelines | Next | [Unverified](../crates/cast-connections/src/connectors/gitlab/README.md) | GitLab.com only; public callback, refresh and revoke pending |
| Bitbucket Cloud | Browse pull requests in selected repositories | Explore | [Local-only](../crates/cast-connections/src/connectors/bitbucket_cloud/README.md) | Repository pull request list |
| Azure DevOps | Find assigned work items and review requests | Next | [Unverified](../crates/cast-connections/src/connectors/azure_devops/README.md) | Separate grants, saved query and reviewer mapping pending |
| Vercel | Open the latest preview deployment for a branch | Next | [Local-only](../crates/cast-connections/src/connectors/vercel/README.md) | Validated stable preview alias, no deployment reads |
| Netlify | Check a site's latest deploy and open its preview | Explore | [Local-only](../crates/cast-connections/src/connectors/netlify/README.md) | Project dashboard only |
| Cloudflare | Jump to a selected zone or Workers project | Explore | [Unverified](../crates/cast-connections/src/connectors/cloudflare/README.md) | Zones only; scope mapping, identity and callback pending |
| Sentry | Open unresolved issues in a selected project | Next | [Blocked](../crates/cast-connections/src/connectors/sentry/README.md) | Device grant and trailing-slash operations unsupported |
| Datadog | Find a dashboard or inspect alerting monitors | Explore | [Local-only](../crates/cast-connections/src/connectors/datadog/README.md) | Site-specific dashboards or triggered monitors |
| Grafana | Jump to dashboards on an approved instance | Explore | [Local-only](../crates/cast-connections/src/connectors/grafana/README.md) | Approved instance, organization and dashboard bookmark |
| PagerDuty | See current on-call shifts and active incidents | Explore | [Unverified](../crates/cast-connections/src/connectors/pagerduty/README.md) | US responders; tenant binding and revocation pending |
| CircleCI | Inspect the last failed workflow for a branch | Explore | [Blocked](../crates/cast-connections/src/connectors/circleci/README.md) | Cannot attest read-only grant from token response |

### Design and collaboration

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Figma | Open a design or FigJam file from a selected project | Next | [Local-only](../crates/cast-connections/src/connectors/figma/README.md) | Design or FigJam key; no project discovery |
| Miro | Reopen a board by title | Explore | [Local-only](../crates/cast-connections/src/connectors/miro/README.md) | Saved board ID and title |
| Canva | Find a recent design and open it in the editor | Explore | [Local-only](../crates/cast-connections/src/connectors/canva/README.md) | Home only; browse recents in Canva |

### Customer support and sales

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Salesforce | Look up an account or opportunity by name | Explore | [Blocked](../crates/cast-connections/src/connectors/salesforce/README.md) | Broad API permission; no approved read-only boundary |
| HubSpot | Find a company or deal in the selected portal | Explore | [Blocked](../crates/cast-connections/src/connectors/hubspot/README.md) | Confidential secret and production redirect requirement; no adapter |
| Zendesk | Open a ticket by number or browse assigned tickets | Explore | [Local-only](../crates/cast-connections/src/connectors/zendesk/README.md) | Known ticket in selected workspace |
| Intercom | Jump to an assigned conversation without caching its transcript | Explore | [Local-only](../crates/cast-connections/src/connectors/intercom/README.md) | Known conversation, no assignment discovery |
| Freshdesk | Find a support ticket by ID | Explore | [Local-only](../crates/cast-connections/src/connectors/freshdesk/README.md) | Selected site and ticket ID |

### Music, reading and fitness

| Integration | First experience | Priority | Status | Current slice or gate |
| --- | --- | --- | --- | --- |
| Spotify | Find a saved playlist and open it in Spotify | Next | [Implemented](../crates/cast-connections/src/connectors/spotify/README.md) | `spotify.playlists` · Playlist names and links; business approval for distribution |
| YouTube | Open a saved playlist or subscribed channel | Explore | [Implemented](../crates/cast-connections/src/connectors/youtube/README.md) | `google.youtube` · Owned playlists and subscriptions |
| Strava | Review the latest activity summary without displaying route maps | Explore | [Local-only](../crates/cast-connections/src/connectors/strava/README.md) | My Activities in browser; no in-launcher summary |

## What to verify before scheduling a connector

- **Can existing data do the job?** A Meet link from a calendar event needs no
  separate account. A shortcut to a known channel may need no API at all.
- **Is the permission proportionate?** Compare the provider's real grant with
  the promised feature. If listing titles also grants access to contents, say
  so before sign-in. Do not request message bodies just to show unread counts.
- **Will direct desktop access work?** Record current registration requirements,
  callback support, review or plan restrictions, tenant approval, API quotas and
  revocation behavior. Test with a non-developer account. For self-hosted
  services, bind credentials to the exact approved instance.
- **What remains private?** Start with on-demand reads in a dedicated view.
  Keep global search, widgets, notifications, AI and write actions off. Verify
  that logs, exports and sync contain no private records or credentials.
- **How will we know it works?** Demonstrate connect, select, find, open and
  disconnect on each supported OS. Repeat with two accounts and with all
  AeroCast-operated domains blocked. Record the tested path and date before
  changing a proposal into a supported integration.
