# Calendar

`builtin.calendar` aggregates events from macOS **EventKit** (Calendar.app), local
`.ics` files, and opt-in **HTTPS `.ics` feeds**, lets you create new local events
via a native Form, and joins verified meeting links directly from the launcher.

## Configuration (`~/.aerocast.toml`)

Configure sources, EventKit, and feeds under `[calendar]` (supports `[os.<family>.calendar]` overrides):

```toml
[calendar]
sources = ["~/Calendars/work.ics", "~/Calendars/personal.ics"]
eventkit = "auto" # "auto" | "always" | "off" (macOS only)
feeds = ["https://calendar.example.com/private/basic.ics"]

[plugins."builtin.calendar".preferences]
days = "30"       # lookahead window in days, clamped to 1–365
```

- **Local `.ics` files (`calendar.sources` or `plugins."builtin.calendar".preferences.sources`)**:
  absolute or `~/` paths to non-symlink regular UTF-8 `.ics` files (up to 8 MiB each,
  cached by inode/mtime/size).
- **macOS EventKit (`calendar.eventkit`)**: queries macOS Calendar.app via static JXA
  (`osascript`, 2 s timeout, 2 MiB max, up to 500 events, cached 60 s). `"auto"` enables
  it on macOS (falling back gracefully if unavailable when local sources/feeds exist),
  `"always"` surfaces errors directly, and `"off"` disables EventKit.
- **Opt-in HTTPS `.ics` feeds (`calendar.feeds`)**: fetched on demand via `curl`
  (`https://` only, no embedded credentials, 5 s timeout, 4 MiB max, cached for 5 minutes).
- Up to 16 combined local sources and HTTPS feeds may be configured.

## Commands

### Upcoming Calendar Events (`builtin.calendar:search`)

Lists ongoing and upcoming events ordered by start time in your system time zone,
with relative time badges (`Now`, `In Xm`, `In Xh`, `Tomorrow`, `In Xd`). Type words
to match title, location, or description (case-insensitive):

- Press **Enter** on a row with a verified meeting link to **Join Meeting** in your default browser.
- Press **Enter** on other rows to **Copy Event** (title, time, and location).

### Create Calendar Event (`builtin.calendar:create`)

Opens a native Form with:

- **Title** (required, 1–512 chars)
- **Date** (required, `YYYY-MM-DD`, defaults to today)
- **Start Time** (required, 24-hour `HH:MM`)
- **Duration** (`15`, `30`, `45`, `60`, `90`, or `120` min)
- **Location** (optional)
- **Notes** (optional)

Submitting appends a validated `VEVENT` atomically (`0600`, no-symlink) to the first
configured local `calendar.sources` file, or `~/.local/share/aerocast/calendar.ics`
when no local file is configured.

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
