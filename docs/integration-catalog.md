# Proposed AeroCast integrations

These are **product proposals**, not a list of working integrations or verified
OAuth clients. Each row describes the smallest useful experience in the launcher.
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

## Candidate catalog

**First** means the initial implementation sequence above. **Next** means a
follow-on candidate. **Explore** means validate user value, access policy or
delivery method first. These priorities are not release commitments.

For every cloud service, first verify the provider accepts a public desktop
client without a confidential secret or hosted relay. Where that fails, offer
an explicitly labeled **Open in app** shortcut or a local adapter if useful.
Neither is a connected account. Apple system sources below are intentionally
native alternatives. No service gets an exception to the no-proxy rule.

### Calendar, email and scheduling

| Integration | First experience | Priority |
| --- | --- | --- |
| Google Calendar | See today's events from chosen calendars and join the next call | First |
| Gmail | Browse unread headers from selected labels and open the original thread | First |
| Outlook Calendar | See work meetings and join the next one under the right account | First |
| Outlook Mail | Browse recent senders and subjects in selected folders | First |
| Apple Calendar | Read calendars already synced to the Mac through native permission | Next |
| Fastmail | Find recent mail by sender or subject in a chosen mailbox | Explore |
| Calendly | Find upcoming bookings and copy a scheduling link | Next |
| Cal.com | Find and copy a personal or team booking link | Explore |

### Messaging and meetings

| Integration | First experience | Priority |
| --- | --- | --- |
| Slack | Jump to a favorite channel in the right workspace | Next |
| Microsoft Teams | Open a selected team or channel without searching across tenants | Next |
| Zoom | Find an upcoming hosted meeting and open its join link | Next |
| Google Meet | Join from an existing calendar event without a second grant | Next |
| Google Chat | Jump to a selected space | Explore |
| Discord | Open a favorite server or channel without reading chat history | Explore |
| Webex | Open the next scheduled meeting | Explore |

### Tasks and project management

| Integration | First experience | Priority |
| --- | --- | --- |
| Linear | Find assigned issues by identifier or title | Next |
| Todoist | View today's tasks across selected projects using a connected account | Next |
| Microsoft To Do | Browse due tasks from chosen lists | Next |
| Google Tasks | See overdue and upcoming items by list | Next |
| Apple Reminders | Show due reminders through native Mac permission | Next |
| Jira Cloud | Open a ticket by key or browse assigned work | Next |
| Asana | Find tasks assigned to me in a chosen workspace | Next |
| Trello | Find a card on a selected board and open it | Next |
| ClickUp | Browse assigned tasks by space | Explore |
| monday.com | Find items assigned to me on selected boards | Explore |
| Basecamp | Open a project's outstanding to-dos | Explore |
| Airtable | Find a record by its primary field in an approved table | Explore |

### Files, notes and knowledge

| Integration | First experience | Priority |
| --- | --- | --- |
| Google Drive | Reopen recent Docs, Sheets, Slides and other files by title | Next |
| OneDrive | Find recent work or personal files by name | Next |
| Dropbox | Jump to files in selected folders | Next |
| Notion | Open a shared page or database by title | Next |
| Confluence Cloud | Find pages in selected spaces | Next |
| SharePoint | Open a team site or document library | Next |
| OneNote | Find a page by notebook and section | Explore |
| Box | Browse recent documents from selected folders | Explore |
| Evernote | Reopen a note by title from a chosen notebook | Explore |
| Coda | Jump to a document or page | Explore |
| Nextcloud | Find files on a user-approved server | Explore |

### Engineering, deployments and incidents

| Integration | First experience | Priority |
| --- | --- | --- |
| GitHub | See pull requests awaiting my review and assigned issues | Next |
| GitLab | Open merge requests and inspect failed pipelines | Next |
| Bitbucket Cloud | Browse pull requests in selected repositories | Explore |
| Azure DevOps | Find assigned work items and review requests | Next |
| Vercel | Open the latest preview deployment for a branch | Next |
| Netlify | Check a site's latest deploy and open its preview | Explore |
| Cloudflare | Jump to a selected zone or Workers project | Explore |
| Sentry | Open unresolved issues in a selected project | Next |
| Datadog | Find a dashboard or inspect alerting monitors | Explore |
| Grafana | Jump to dashboards on an approved instance | Explore |
| PagerDuty | See current on-call shifts and active incidents | Explore |
| CircleCI | Inspect the last failed workflow for a branch | Explore |

### Design and collaboration

| Integration | First experience | Priority |
| --- | --- | --- |
| Figma | Open a design or FigJam file from a selected project | Next |
| Miro | Reopen a board by title | Explore |
| Canva | Find a recent design and open it in the editor | Explore |

### Customer support and sales

| Integration | First experience | Priority |
| --- | --- | --- |
| Salesforce | Look up an account or opportunity by name | Explore |
| HubSpot | Find a company or deal in the selected portal | Explore |
| Zendesk | Open a ticket by number or browse assigned tickets | Explore |
| Intercom | Jump to an assigned conversation without caching its transcript | Explore |
| Freshdesk | Find a support ticket by ID | Explore |

### Music, reading and fitness

| Integration | First experience | Priority |
| --- | --- | --- |
| Spotify | Find a saved playlist and open it in Spotify | Next |
| YouTube | Open a saved playlist or subscribed channel | Explore |
| Strava | Review the latest activity summary without displaying route maps | Explore |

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
