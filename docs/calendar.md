# Calendar

`builtin.calendar` aggregates events from selected Google and Outlook calendars,
macOS **EventKit** (Calendar.app), local
`.ics` files, and opt-in **HTTPS `.ics` feeds**, lets you create new local events
via a native Form, and joins verified meeting links directly from the launcher.

In a build with Google Calendar or Outlook Calendar enabled, open **Manage
Connections**, sign in, select calendars and save. Existing selections work
without signing in again. Search by event title or location directly in the
launcher, or open **My Schedule** for the combined agenda. Connected calendars
cover the next seven days, up to 50 events per selected calendar. Search runs
locally; your query is never sent to the calendar provider.

With the search box empty, **Up Next** highlights the next timed meeting within
15 minutes, or the most recently started meeting still in progress. Press
**Enter** to open its verified link. Browser and confirmation preferences apply.
This does not enable unattended auto-join. Calendar reads run while using the
launcher, with connected results cached in memory and cleared on session lock.
Turn off **Calendar in Launcher** in Settings to keep events in My Schedule only.

## Configuration (`~/.aerocast.toml`)

Configure sources, EventKit, and feeds under `[calendar]` (supports `[os.<family>.calendar]` overrides):

```toml
[calendar]
sources = ["~/Calendars/work.ics", "~/Calendars/personal.ics"]
eventkit = "auto" # "auto" | "always" | "off" (macOS only)
feeds = ["https://calendar.example.com/private/basic.ics"]

[plugins."builtin.calendar".preferences]
days = "30"       # lookahead window in days, clamped to 1–365
disable-local = "false"
disable-feeds = "false"
hide-all-day = "false"
hide-ongoing = "false"
meetings-only = "false"
confirm-join = "false"
auto-join = "false"
join-before = "0" # minutes, 0–15
browser = "default" # or the exact name or app ID of an installed browser
```

- **Local `.ics` files (`calendar.sources` or `plugins."builtin.calendar".preferences.sources`)**:
  absolute or `~/` paths to non-symlink regular UTF-8 `.ics` files (up to 8 MiB each,
  cached by inode/mtime/size).
- **macOS EventKit (`calendar.eventkit`)**: queries macOS Calendar.app via static JXA
  (`osascript`, 2 s timeout, 2 MiB max, up to 500 events, cached 60 s). `"auto"` enables
  it on macOS (falling back gracefully if unavailable when local sources/feeds exist),
  `"always"` surfaces errors directly, and `"off"` disables EventKit. Both enabled
  modes skip Calendar.app when it is closed so refreshing an agenda does not launch it.
- **Opt-in HTTPS `.ics` feeds (`calendar.feeds`)**: fetched on demand via `curl`
  (`https://` only, no embedded credentials, 5 s timeout, 4 MiB max, cached for 5 minutes).
- Up to 16 combined local sources and HTTPS feeds may be configured.

## Commands

### My Schedule (`builtin.calendar:search`)

Lists ongoing and upcoming events ordered by start time in your system time zone,
with relative time badges (`Now`, `In Xm`, `In Xh`, `Tomorrow`, `In Xd`). Type words
to match title, location, or description (case-insensitive):

- Press **Enter** on a meeting starting within 15 minutes (or already in progress) to **Join Meeting** in your selected browser. An unavailable or ambiguous browser prompts you to change the setting.
- Press **Enter** on other events (including meetings more than 15 minutes away) to open them in their main calendar app (**Google Calendar** at `calendar.google.com`, **Outlook Calendar**, or macOS **Calendar.app**), or **View Event** in AeroCast for local `.ics` files and generic feeds.
- Open **Actions (`⌘K` / `Ctrl+K`)** for secondary actions: **Join Meeting** (for later calls), **Open in Calendar**, **View Event** (full notes and metadata), **Open Link** (non-meeting HTTPS links in notes/URL), **Open in Maps** (physical locations), **Duplicate Event**, and **Copy Event / Meeting Link / Location / Notes**.

In **Settings → Calendar**, switch individual files or feeds on and off, pause
all remote feeds, hide local files, change the
lookahead, or filter out ongoing and all-day events. On macOS the Apple Calendar
setting overrides `calendar.eventkit` through the plugin preference `eventkit`.
**Confirm Before Joining** shows the verified host and waits for another Enter.
**Hide Local Calendars** only affects reading; Create Calendar Event keeps its
configured destination.

### Auto-Join Meetings

Enable **Settings → Calendar → Auto-Join Meetings** and set **Auto-Join Lead
Time**. AeroCast opens the verified link in your meeting browser. The meeting
service may still ask you to enter the call. **Confirm Before Joining** takes
priority and leaves joining manual.

While unlocked, AeroCast checks enabled My Schedule sources every 15 seconds.
It rechecks the invitation before opening it and skips all-day events, ended
calls, conflicting links, and meetings more than a minute past the requested
join time. Each start time gets at most one automatic attempt per daemon run,
even across a settings reload. Assign **Toggle Auto-Join Meetings** under the
AeroCast Settings command in Shortcuts.

### Desktop Widgets and Widget Previews (`builtin.widgets:preview`)

Open **Widget Previews** from the launcher. Use **Settings → Widgets** to
enable each preview. Under **Widget Order**, move any widget to the top;
the others keep their relative order, even when disabled. If no widgets are
available, the launcher hides the command. Widget data stays out of root search.

- **Next Event** shows the first matching event, including an ongoing event
  until its hide time. **My Schedule** shows the remaining matches, or all
  matches when Next Event is off. Together they show up to ten events. Both
  require **Calendar → My Schedule**. Widget filters narrow Calendar settings.
- **Today for Todoist** is off by default. Enable Todoist, connect your account,
  and keep **My Tasks** enabled. Opening the preview uses My Tasks to load up
  to 500 active tasks from Todoist, then shows up to ten due on today's local
  date. Filtering by text or `@label` is local. Enter opens the task in Todoist.
  Use **My Tasks** to complete or reschedule it.
- **Now Playing** is off by default. It needs **System → Play/Pause Media** and
  `playerctl` on Linux or `nowplaying-cli` on macOS. Windows reads the active
  system media session directly. The player must publish track metadata.
  Enter toggles playback on the active player.

Turn on **Settings → Widgets → Show Desktop Widgets** to keep an independent
panel visible when the launcher closes. Drag the AeroCast heading to move it.
**Widget Refresh** sets the desktop update interval and how long previews reuse
calendar data. The panel's **Refresh** button (`R`) refreshes immediately;
**Open Widgets** (`Enter`) opens the interactive previews. Locking the session
clears the panel and stops updates until unlock. Closing the window pauses
updates until a manual refresh, settings reload or unlock.

In **Shortcuts**, bind **Toggle Desktop Widgets** under AeroCast Settings and
**Refresh Desktop Widgets** under Widget Previews. With the desktop panel off,
reopen Widget Previews to refresh tasks and media.

```toml
[plugins."builtin.widgets".preferences]
desktop = "false"
next-event = "true"
schedule = "true"
today = "false"
now-playing = "false"
order = "next-event,schedule,today,now-playing"
refresh = "5"        # minutes
show-before = "1440" # minutes before start
hide-after = "15"    # minutes after start, or sooner if the event ends
show-all-day = "false"
meetings-only = "false"
```

### Create Calendar Event (`builtin.calendar:create`)

Opens a native Form with:

- **Title** (required, 1–512 chars)
- **Calendar** (local file, connected Google calendar, Calendar import, or Google browser draft)
- **Date** (required, `YYYY-MM-DD`, defaults to today)
- **Start Time** (12- or 24-hour time, or All Day)
- **Duration** (`15`, `30`, `45`, `60`, `90`, or `120` min)
- **Attendees** (optional, comma-separated email addresses)
- **Location** (optional)
- **Notes** (optional)

**Local .ics** appends a validated `VEVENT` atomically (`0600`, no-symlink) to the first
configured local `calendar.sources` file, or `~/.local/share/aerocast/calendar.ics`
when no local file is configured.

**Open in Calendar** writes a single-event `.ics` in AeroCast's calendar cache
and opens the system handler (normally Apple Calendar on macOS). Choose the calendar
and confirm the import there. **Google Calendar** sends the event fields in a
prefilled browser URL. Check the signed-in account and click Save in Google Calendar.
Neither handoff appends a second copy to the local calendar or grants read access.

**Direct Google creation:** In a build with Google Calendar configured, open
**Manage Connections**, connect Google Calendar, then choose **Enable event creation**
on that account. Approve Google's event access and select the calendars to use.
Only selected calendars with owner or writer access appear in the form. Choose
the account and calendar and press **Create Event** to save and send invitations.
Existing read-only connections still work without the upgrade. Local `.ics`
files include attendees but do not send invitations.

## Recognized Meeting Links

AeroCast extracts HTTPS meeting links from `CONFERENCE`, `X-GOOGLE-CONFERENCE`,
`URL`, location, and description, re-validating every URL on activation (rejecting
non-HTTPS schemes, embedded credentials, nonstandard ports, and unrecognized hosts):

- **Google Meet**: `meet.google.com/xxx-xxxx-xxx`
- **Zoom**: `zoom.us`, `*.zoom.us`, `zoom.com`, `*.zoom.com` (`/j/<digits>`, `/my/...`)
- **Microsoft Teams**: `teams.microsoft.com`, `teams.live.com` (`/l/meetup-join/...`, `/meet/...`)
- **Webex**: `*.webex.com` (`/meet/`, `/join/`, `/e/`, `/wbxmjs/joinservice/`)
- **Jitsi**: `meet.jit.si/<room>`
- **Whereby**: `whereby.com/<room>`
- **Slack Huddles**: `app.slack.com/huddle/...`
- **Discord**: `discord.gg/<invite>`, `discord.com/channels/...`
- **FaceTime**: `facetime.apple.com/join`

## Calendar Coverage & Security

- Supports UTC (`Z`), IANA `TZID` values (e.g. `America/New_York`), floating local
  times, all-day dates, `DTEND`, and `DURATION`. Unknown `TZID`s are skipped; custom
  `VTIMEZONE` definitions are not interpreted.
- Daily and weekly recurrence (`BYDAY`, `WKST`) plus monthly and yearly recurrence
  on the original calendar day, with `INTERVAL`, `COUNT`, inclusive `UNTIL`, `EXDATE`,
  `RDATE`, `RECURRENCE-ID`, and `STATUS:CANCELLED` (wall-clock preserved across DST;
  capped at 1,000,000 day checks per search).
- All caches clear and search/create/join actions fail closed whenever the session is locked.
