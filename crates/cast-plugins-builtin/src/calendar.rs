use super::*;
use cast_platform::OsProfile;
use cast_protocol::{FormField, FormFieldKind};
use jiff::{
    RoundMode, Timestamp, ToSpan, Unit, Zoned, ZonedRound,
    civil::{Date, Time},
    tz::TimeZone,
};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::Url;

pub(super) mod auto_join;
mod ics;
#[cfg(test)]
mod tests;
pub(super) mod widgets;

const ID: &str = "builtin.calendar";
const TITLE: &str = "My Schedule";
const CREATE_TITLE: &str = "Create Calendar Event";
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;
#[cfg(target_os = "macos")]
const MAX_EVENTKIT_BYTES: usize = 2 * 1024 * 1024;
const FEED_CACHE_TTL: Duration = Duration::from_secs(300);
const EVENTKIT_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKitMode {
    Off,
    Auto,
    Always,
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
    ino: u64,
}

fn file_stamp(meta: &std::fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let ino = 0;
    FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        ino,
    }
}

struct CachedCalendar {
    stamp: FileStamp,
    local: TimeZone,
    events: Arc<Vec<ics::Event>>,
}

struct CachedFeed {
    fetched_at: Instant,
    local: TimeZone,
    events: Arc<Vec<ics::Event>>,
}

struct CachedEventKit {
    fetched_at: Instant,
    local: TimeZone,
    events: Arc<Vec<ics::Event>>,
}

struct Calendar {
    display: DisplayOptions,
    sources: Vec<PathBuf>,
    feeds: Vec<String>,
    eventkit: EventKitMode,
    days: i64,
    backend: Arc<dyn PlatformBackend>,
    cache: Mutex<HashMap<PathBuf, CachedCalendar>>,
    feed_cache: Mutex<HashMap<String, CachedFeed>>,
    eventkit_cache: Mutex<Option<CachedEventKit>>,
}

#[derive(Default)]
struct DisplayOptions {
    browser: Option<String>,
    hidden_sources: Vec<PathBuf>,
    feeds_paused: bool,
    hide_all_day: bool,
    hide_ongoing: bool,
    confirm_join: bool,
    meetings_only: bool,
    local_disabled: bool,
    menu: Option<widgets::Menu>,
    desktop: bool,
    auto_lead: Option<i64>,
}

// Keep private feed URLs out of settings payloads and preserve selections
// across reordering. A newly added calendar is visible by default.
pub(super) fn source_key(raw: &str) -> String {
    format!("source-{}", blake3::hash(raw.trim().as_bytes()).to_hex())
}

fn expand_source_path(raw: &str) -> PathBuf {
    raw.strip_prefix("~/")
        .and_then(|p| dirs::home_dir().map(|h| h.join(p)))
        .unwrap_or_else(|| PathBuf::from(raw))
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(configured(config, backend))
}

fn configured(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Calendar {
    let pref = |name: &str| config.plugin_overrides.get(ID)?.preferences.get(name);
    let enabled = |name: &str| pref(name).is_some_and(|v| v == "true");
    let hidden = |raw: &str| pref(&source_key(raw)).is_some_and(|s| s == "false");
    let mut sources = Vec::new();
    let mut hidden_sources = Vec::new();
    for raw in config
        .calendar
        .sources
        .iter()
        .map(String::as_str)
        .chain(pref("sources").into_iter().flat_map(|s| s.lines()))
    {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = expand_source_path(trimmed);
        if hidden(trimmed) {
            hidden_sources.push(path.clone());
        }
        if !sources.contains(&path) {
            sources.push(path);
        }
    }
    let feeds = config
        .calendar
        .feeds
        .iter()
        .filter(|raw| !enabled("disable-feeds") && !hidden(raw))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let eventkit = match pref("eventkit").map_or(config.calendar.eventkit.as_str(), String::as_str)
    {
        "always" => EventKitMode::Always,
        "off" => EventKitMode::Off,
        _ => EventKitMode::Auto,
    };
    let days = pref("days")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 365);
    Calendar {
        display: DisplayOptions {
            browser: pref("browser")
                .filter(|s| !s.is_empty() && *s != "default")
                .cloned(),
            hidden_sources,
            feeds_paused: !config.calendar.feeds.is_empty() && feeds.is_empty(),
            hide_all_day: enabled("hide-all-day"),
            hide_ongoing: enabled("hide-ongoing"),
            confirm_join: enabled("confirm-join"),
            meetings_only: enabled("meetings-only"),
            local_disabled: enabled("disable-local"),
            menu: None,
            desktop: false,
            auto_lead: None,
        },
        sources,
        feeds,
        eventkit,
        days,
        backend,
        cache: Mutex::default(),
        feed_cache: Mutex::default(),
        eventkit_cache: Mutex::default(),
    }
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }
}

fn secondary_action(id: &str, title: impl Into<String>, section: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: None,
        destructive: false,
        section: section.map(str::to_owned),
    }
}

fn assign_action_shortcuts(actions: &mut [ActionNode]) {
    for (idx, item) in actions.iter_mut().enumerate() {
        item.shortcut = match idx {
            0 => Some("Enter".into()),
            1 => Some("Mod+Enter".into()),
            _ => None,
        };
    }
}

fn command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Search events and join meetings".into()),
        keywords: vec![
            "upcoming calendar events".into(),
            "agenda".into(),
            "schedule".into(),
            "meeting".into(),
            "join".into(),
        ],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("calendar".into()),
        actions: vec![action("search", TITLE)],
        payload: BTreeMap::new(),
    }
}

fn create_command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "create"),
        title: CREATE_TITLE.into(),
        subtitle: Some("Local .ics, Apple Calendar or Google Calendar".into()),
        keywords: vec![
            "calendar".into(),
            "event".into(),
            "schedule".into(),
            "new".into(),
            "create".into(),
            "meeting".into(),
        ],
        category: "Command".into(),
        priority: 9,
        icon: IconSpec::Symbol("calendar-plus".into()),
        actions: vec![action("create", CREATE_TITLE)],
        payload: BTreeMap::new(),
    }
}

fn format_time_12h(hour: i8, minute: i8) -> String {
    let (h12, suffix) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{h12}:{minute:02} {suffix}")
}

fn default_event_date_time(now: &Zoned) -> (String, String) {
    let rounded = now
        .round(
            ZonedRound::new()
                .smallest(Unit::Minute)
                .increment(30)
                .mode(RoundMode::Ceil),
        )
        .unwrap_or_else(|_| now.clone());
    (
        rounded.strftime("%Y-%m-%d").to_string(),
        format_time_12h(rounded.hour(), rounded.minute()),
    )
}

fn nearest_duration_option(minutes: i64) -> &'static str {
    const OPTIONS: [(i64, &str); 6] = [
        (15, "15"),
        (30, "30"),
        (45, "45"),
        (60, "60"),
        (90, "90"),
        (120, "120"),
    ];
    OPTIONS
        .iter()
        .min_by_key(|(m, _)| (minutes - m).abs())
        .map_or("30", |(_, label)| *label)
}

fn create_event_form(default_date: &str, default_time: &str) -> PluginActionOutcome {
    event_form(CREATE_TITLE, "", default_date, default_time, "30", "", "")
}

fn event_form(
    form_title: &str,
    title: &str,
    default_date: &str,
    default_time: &str,
    duration: &str,
    location: &str,
    notes: &str,
) -> PluginActionOutcome {
    PluginActionOutcome::PushForm {
        title: form_title.into(),
        submit_label: "Create Event".into(),
        fields: vec![
            FormField {
                id: "title".into(),
                label: "Title".into(),
                placeholder: "Event title".into(),
                kind: FormFieldKind::Text,
                value: title.to_string(),
                required: true,
            },
            FormField {
                id: "destination".into(),
                label: "Calendar".into(),
                placeholder: String::new(),
                kind: FormFieldKind::Dropdown {
                    options: vec![
                        ("local".into(), "Local calendar (.ics)".into()),
                        ("ical".into(), "Open in Calendar".into()),
                        ("google".into(), "Google Calendar (browser draft)".into()),
                    ],
                },
                value: "local".into(),
                required: true,
            },
            FormField {
                id: "date".into(),
                label: "Date".into(),
                placeholder: "YYYY-MM-DD".into(),
                kind: FormFieldKind::DatePicker,
                value: default_date.to_string(),
                required: true,
            },
            FormField {
                id: "time".into(),
                label: "Start".into(),
                placeholder: "9:30 AM".into(),
                kind: FormFieldKind::TimePicker,
                value: default_time.to_string(),
                required: true,
            },
            FormField {
                id: "duration".into(),
                label: "Duration".into(),
                placeholder: "30".into(),
                kind: FormFieldKind::Dropdown {
                    options: vec![
                        ("15".into(), "15 min".into()),
                        ("30".into(), "30 min".into()),
                        ("45".into(), "45 min".into()),
                        ("60".into(), "1 hour".into()),
                        ("90".into(), "1 hour 30 min".into()),
                        ("120".into(), "2 hours".into()),
                    ],
                },
                value: duration.to_string(),
                required: true,
            },
            FormField {
                id: "attendees".into(),
                label: "Attendees".into(),
                placeholder: "Add email addresses, separated by commas".into(),
                kind: FormFieldKind::Text,
                value: String::new(),
                required: false,
            },
            FormField {
                id: "location".into(),
                label: "Location".into(),
                placeholder: "Add location or meeting link".into(),
                kind: FormFieldKind::Text,
                value: location.to_string(),
                required: false,
            },
            FormField {
                id: "notes".into(),
                label: "Notes".into(),
                placeholder: "Agenda or notes".into(),
                kind: FormFieldKind::TextArea,
                value: notes.to_string(),
                required: false,
            },
        ],
    }
}

pub(super) fn safe_https_url(raw: &str) -> Option<Url> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !scheme.eq_ignore_ascii_case("https") || authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.domain()?;
    if !host.contains('.') {
        return None;
    }
    Some(url)
}

fn validate_open_calendar_url(raw: &str) -> Option<Url> {
    let url = safe_https_url(raw)?;
    let host = url.domain()?;
    let path = url.path();
    let allowed = match host {
        "calendar.google.com" => {
            if path == "/calendar/event" {
                url.query_pairs().any(|(k, v)| {
                    k == "eid"
                        && !v.is_empty()
                        && v.len() <= 1024
                        && v.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_+=/".contains(&b))
                })
            } else if let Some(rest) = path.strip_prefix("/calendar/r/day/") {
                let mut parts = rest.split('/');
                matches!(
                    (parts.next(), parts.next(), parts.next(), parts.next()),
                    (Some(y), Some(m), Some(d), None)
                        if y.len() == 4
                            && (1..=2).contains(&m.len())
                            && (1..=2).contains(&d.len())
                            && y.bytes().all(|b| b.is_ascii_digit())
                            && m.bytes().all(|b| b.is_ascii_digit())
                            && d.bytes().all(|b| b.is_ascii_digit())
                )
            } else {
                false
            }
        }
        "outlook.office365.com" | "outlook.office.com" | "outlook.live.com" => {
            path == "/calendar/view/day"
                || path.strip_prefix("/calendar/item/").is_some_and(|rest| {
                    !rest.is_empty()
                        && rest.len() <= 2048
                        && !rest.contains('/')
                        && !matches!(rest, "." | "..")
                })
        }
        _ => false,
    };
    allowed.then_some(url)
}

fn feed_open_app(feed_url: &str) -> Option<ics::OpenApp> {
    let url = validate_feed_url(feed_url).ok()?;
    match url.domain()? {
        "calendar.google.com" => Some(ics::OpenApp::Web {
            app_name: "Google Calendar".into(),
            url: None,
            kind: Some(ics::WebCalendarKind::Google),
        }),
        "outlook.office365.com" | "outlook.office.com" | "outlook.live.com" => {
            Some(ics::OpenApp::Web {
                app_name: "Outlook Calendar".into(),
                url: None,
                kind: Some(ics::WebCalendarKind::Outlook),
            })
        }
        _ => None,
    }
}

fn maps_url(location: &str, profile: OsProfile) -> Option<String> {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 4096
        || trimmed.chars().any(char::is_control)
        || trimmed.contains("://")
    {
        return None;
    }
    let encoded = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect::<String>();
    Some(match profile {
        OsProfile::Macos => format!("https://maps.apple.com/?q={encoded}"),
        _ => format!("https://www.google.com/maps/search/?api=1&query={encoded}"),
    })
}

const EVENT_FIELDS: &[(&str, &str, &str)] = &[
    ("copy-title", "title", "Event Title"),
    ("copy-date", "date", "Start Date"),
    ("copy-time", "time", "Start Time"),
    ("copy-calendar", "calendar", "Calendar Name"),
    ("copy-link", "web_link", "Web Link"),
];

fn copyable_field<'a>(payload: &'a BTreeMap<String, String>, field: &str) -> Option<&'a str> {
    let value = payload.get(field)?.trim();
    if value.is_empty() || (field == "time" && value == "All Day") {
        return None;
    }
    if field == "web_link" {
        safe_https_url(value)?.domain()?;
    }
    Some(value)
}

fn build_event_actions(
    payload: &BTreeMap<String, String>,
    imminent_meeting: bool,
    include_detail: bool,
) -> Vec<ActionNode> {
    let has_meeting = payload
        .get("meeting")
        .and_then(|s| meeting(s))
        .is_some();
    let open_title = payload
        .get("open_app")
        .filter(|s| !s.is_empty())
        .map(|app| {
            if app == "apple-calendar" {
                "Open in Calendar".to_string()
            } else {
                format!("Open in {app}")
            }
        });
    let web_link_host = payload
        .get("web_link")
        .and_then(|s| safe_https_url(s))
        .and_then(|u| u.domain().map(str::to_owned));
    let location = payload.get("location").map(String::as_str).unwrap_or("");
    let has_physical_location = !location.is_empty() && !location.contains("://");
    let has_copyable_location =
        !location.is_empty() && payload.get("meeting").map(String::as_str) != Some(location);
    let has_notes = payload.get("notes").is_some_and(|s| !s.trim().is_empty());

    let mut actions = Vec::new();
    if imminent_meeting && has_meeting {
        actions.push(secondary_action("join", "Join Meeting", None));
        if let Some(title) = open_title {
            actions.push(secondary_action("open", title, None));
        }
        if include_detail {
            actions.push(secondary_action("detail", "View Event", None));
        }
    } else if let Some(title) = open_title {
        actions.push(secondary_action("open", title, None));
        if has_meeting {
            actions.push(secondary_action("join", "Join Meeting", None));
        }
        if include_detail {
            actions.push(secondary_action("detail", "View Event", None));
        }
    } else {
        if include_detail {
            actions.push(secondary_action("detail", "View Event", None));
        }
        if has_meeting {
            actions.push(secondary_action("join", "Join Meeting", None));
        }
    }

    if let Some(host) = web_link_host {
        actions.push(secondary_action(
            "open-link",
            format!("Open Link ({host})"),
            Some("Links & Location"),
        ));
    }
    if has_physical_location {
        actions.push(secondary_action(
            "open-maps",
            "Open in Maps",
            Some("Links & Location"),
        ));
    }

    actions.push(secondary_action(
        "duplicate",
        "Duplicate Event",
        Some("Event"),
    ));

    // In Detail views, cast-core intercepts action_id "copy" to copy raw markdown.
    let copy_id = if include_detail { "copy" } else { "copy-event" };
    actions.push(secondary_action(copy_id, "Copy Event", Some("Copy")));
    if has_meeting {
        actions.push(secondary_action(
            "copy-meeting",
            "Copy Meeting Link",
            Some("Copy"),
        ));
    }
    if has_copyable_location {
        actions.push(secondary_action(
            "copy-location",
            "Copy Location",
            Some("Copy"),
        ));
    }
    if has_notes {
        actions.push(secondary_action("copy-notes", "Copy Notes", Some("Copy")));
    }
    for &(id, field, label) in EVENT_FIELDS {
        if copyable_field(payload, field).is_some() {
            actions.push(secondary_action(id, format!("Copy {label}"), Some("Copy")));
        }
    }

    assign_action_shortcuts(&mut actions);
    actions
}

// Invitations can contain arbitrary links, including unrelated links to provider sites.
fn meeting(raw: &str) -> Option<Url> {
    if raw.len() > 4096
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if !scheme.eq_ignore_ascii_case("https") || authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.domain()?;
    let path = url.path();
    let valid = match host {
        "meet.google.com" => {
            path.trim_matches('/')
                .split('-')
                .map(str::len)
                .eq([3, 4, 3])
                && path
                    .trim_matches('/')
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'-')
        }
        "teams.microsoft.com" | "teams.live.com" => {
            path.starts_with("/l/meetup-join/") || path.starts_with("/meet/")
        }
        h if h == "zoom.us"
            || h.ends_with(".zoom.us")
            || h == "zoom.com"
            || h.ends_with(".zoom.com") =>
        {
            path.strip_prefix("/j/")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                || path.starts_with("/my/")
        }
        h if h.ends_with(".webex.com") => {
            path.starts_with("/meet/")
                || path.starts_with("/join/")
                || path.starts_with("/e/")
                || path.starts_with("/wbxmjs/joinservice/")
        }
        "meet.jit.si" => path.len() > 1 && !path[1..].contains('/'),
        "whereby.com" => {
            let trimmed = path.trim_matches('/');
            !trimmed.is_empty() && !trimmed.contains('/')
        }
        "app.slack.com" => path
            .strip_prefix("/huddle/")
            .is_some_and(|rest| !rest.trim_matches('/').is_empty()),
        "discord.gg" => {
            let trimmed = path.trim_matches('/');
            !trimmed.is_empty() && !trimmed.contains('/')
        }
        "discord.com" => path
            .strip_prefix("/channels/")
            .is_some_and(|rest| !rest.trim_matches('/').is_empty()),
        "facetime.apple.com" => path == "/join" || path.starts_with("/join/"),
        _ => false,
    };
    valid.then_some(url)
}

fn validate_feed_url(raw: &str) -> Result<Url, String> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Invalid HTTPS calendar feed URL".into());
    }
    let (scheme, rest) = raw
        .split_once("://")
        .ok_or_else(|| "Calendar feeds must use https://".to_string())?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if !scheme.eq_ignore_ascii_case("https") || authority.is_empty() || authority.contains('@') {
        return Err("Calendar feeds must use https:// without embedded credentials".into());
    }
    let url = Url::parse(raw).map_err(|_| "Invalid HTTPS calendar feed URL".to_string())?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.has_host()
    {
        return Err("Calendar feeds must use https:// without embedded credentials".into());
    }
    Ok(url)
}

fn relative_time_badge(now: Timestamp, start: Timestamp, local: &TimeZone) -> String {
    if start <= now {
        return "Now".into();
    }
    let secs = start.as_second().saturating_sub(now.as_second());
    if secs < 3600 {
        let mins = (secs / 60).max(1);
        return format!("In {mins}m");
    }
    let now_date = now.to_zoned(local.clone()).date();
    let start_date = start.to_zoned(local.clone()).date();
    if start_date == now_date {
        return format!("In {}h", secs / 3600);
    }
    if now_date.tomorrow().ok() == Some(start_date) {
        if secs < 6 * 3600 {
            return format!("In {}h", secs / 3600);
        }
        return "Tomorrow".into();
    }
    let days = (start_date.duration_since(now_date).as_secs() / 86400).max(1);
    format!("In {days}d")
}

fn bounded_read(reader: impl Read, max: usize, label: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(io::Error::other(format!("{label} exceeds size limit")));
    }
    Ok(bytes)
}

fn fetch_feed_ics(raw_url: &str, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let url = validate_feed_url(raw_url)?;
    let mut cmd = curl_command();
    cmd.args([
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--connect-timeout",
        "3",
        "--max-time",
        "5",
        "--globoff",
        "--max-filesize",
        &MAX_FEED_BYTES.to_string(),
        "--",
        url.as_str(),
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .stdout(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| "Install curl to subscribe to HTTPS calendar feeds".to_string())?;
    #[cfg(unix)]
    let group = rustix::process::Pid::from_raw(child.id() as i32);
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || bounded_read(stdout, MAX_FEED_BYTES, "Calendar feed"));
    let start = Instant::now();
    let failure = "HTTPS calendar feed download failed (5 s, 4 MiB max)";
    let wait_result = loop {
        if cancelled() {
            break Err("Cancelled".to_string());
        }
        if start.elapsed() > Duration::from_secs(5) {
            break Err(failure.to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break Err(failure.to_string()),
        }
    };
    let status = match wait_result {
        Ok(status) => status,
        Err(error) => {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(error);
        }
    };
    let read_result = reader.join().map_err(|_| failure.to_string())?;
    if !status.success() {
        return Err(failure.into());
    }
    let bytes = read_result.map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "Calendar feed is not valid UTF-8".into())
}

#[cfg(target_os = "macos")]
const EVENTKIT_JXA: &str = r#"
function run(argv) {
  var nowMs = Number(argv[0]);
  var untilMs = Number(argv[1]);
  if (!isFinite(nowMs) || !isFinite(untilMs) || untilMs <= nowMs) {
    return "[]";
  }
  var app = Application("Calendar");
  // Apple events such as calendars() implicitly launch their target.
  if (!app.running()) return "[]";
  var startDate = new Date(nowMs);
  var endDate = new Date(untilMs);
  var out = [];
  var cals = app.calendars();
  for (var i = 0; i < cals.length && out.length < 500; i++) {
    try {
      var calName = "";
      try { calName = String(cals[i].name() || ""); } catch (_) {}
      var evs = cals[i].events.whose({
        _and: [
          { endDate: { _greaterThan: startDate } },
          { startDate: { _lessThan: endDate } }
        ]
      })();
      for (var j = 0; j < evs.length && out.length < 500; j++) {
        var e = evs[j];
        if (typeof e.status === "function" && /^cancell?ed$/i.test(String(e.status()))) continue;
        var s = e.startDate();
        var d = e.endDate();
        if (!s || !d) continue;
        var uid = "";
        var evUrl = "";
        try { uid = String(e.uid() || ""); } catch (_) {}
        try { evUrl = String(e.url() || ""); } catch (_) {}
        out.push({
          title: String(e.summary() || ""),
          start: s.getTime(),
          end: d.getTime(),
          all_day: Boolean(e.alldayEvent()),
          location: String(e.location() || ""),
          description: String(e.description() || ""),
          uid: uid,
          url: evUrl,
          calendar: calName
        });
      }
    } catch (_) {}
  }
  return JSON.stringify(out);
}
"#;

#[cfg(target_os = "macos")]
const OPEN_EVENTKIT_JXA: &str = r#"
function run(argv) {
  var startMs = Number(argv[0]);
  var uid = String(argv[1] || "");
  var app = Application("Calendar");
  app.activate();
  if (uid) {
    var cals = app.calendars();
    for (var i = 0; i < cals.length; i++) {
      try {
        var evs = cals[i].events.whose({ uid: uid })();
        if (evs.length > 0) {
          app.show(evs[0]);
          return "ok";
        }
      } catch (_) {}
    }
  }
  if (isFinite(startMs)) {
    app.viewCalendar({ at: new Date(startMs) });
  }
  return "ok";
}
"#;

#[cfg(any(target_os = "macos", test))]
#[derive(serde::Deserialize)]
struct RawEventKitEvent {
    #[serde(default)]
    title: String,
    start: i64,
    end: i64,
    #[serde(default)]
    all_day: bool,
    #[serde(default)]
    location: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    uid: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    calendar: String,
}

#[cfg(any(target_os = "macos", test))]
fn parse_eventkit_json(raw: &str, local: &TimeZone) -> Result<Vec<ics::Event>, String> {
    let parsed: Vec<RawEventKitEvent> =
        serde_json::from_str(raw).map_err(|_| "Invalid Calendar.app event response".to_string())?;
    let mut events = Vec::new();
    for item in parsed.into_iter().take(500) {
        let Ok(start_ts) = Timestamp::from_millisecond(item.start) else {
            continue;
        };
        let Ok(end_ts) = Timestamp::from_millisecond(item.end) else {
            continue;
        };
        let start = start_ts.to_zoned(local.clone());
        let end = end_ts.to_zoned(local.clone());
        if let Some(mut event) = ics::Event::from_external(
            item.title,
            item.location,
            item.description,
            item.all_day,
            start,
            end,
        ) {
            if let Some(link) = meeting(&item.url) {
                event.link = Some(link);
            } else if let Some(web) = safe_https_url(&item.url)
                && event.link.as_ref() != Some(&web)
            {
                event.web_link = Some(web);
            }
            let uid = cast_core::sanitize_bidi_and_controls(&item.uid)
                .trim()
                .chars()
                .take(512)
                .collect::<String>();
            if !uid.is_empty() {
                event.uid = Some(uid);
            }
            let cal = cast_core::sanitize_bidi_and_controls(&item.calendar)
                .trim()
                .chars()
                .take(256)
                .collect::<String>();
            if !cal.is_empty() {
                event.calendar_name = Some(cal);
            }
            event.open_app = Some(ics::OpenApp::AppleCalendar);
            events.push(event);
        }
    }
    Ok(events)
}

#[cfg(target_os = "macos")]
fn open_eventkit_event(
    start_ms: i64,
    uid: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let start_arg = start_ms.to_string();
    let uid_arg = uid.unwrap_or("");
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args([
        "-l",
        "JavaScript",
        "-e",
        OPEN_EVENTKIT_JXA,
        "--",
        &start_arg,
        uid_arg,
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .stdout(Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| "Cannot open macOS Calendar.app".to_string())?;
    let group = rustix::process::Pid::from_raw(child.id() as i32);
    let start = Instant::now();
    let failure = "Could not open event in macOS Calendar.app";
    let wait_result = loop {
        if cancelled() {
            break Err("Cancelled".to_string());
        }
        if start.elapsed() > Duration::from_secs(3) {
            break Err(failure.to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break Err(failure.to_string()),
        }
    };
    let status = match wait_result {
        Ok(status) => status,
        Err(error) => {
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    if !status.success() {
        return Err(failure.into());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn open_eventkit_event(
    _start_ms: i64,
    _uid: Option<&str>,
    _cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    Err("Apple Calendar requires macOS".into())
}

#[cfg(target_os = "macos")]
fn fetch_eventkit_events(
    now: Timestamp,
    until: Timestamp,
    local: &TimeZone,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<ics::Event>, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let now_ms = now.as_millisecond().to_string();
    let until_ms = until.as_millisecond().to_string();
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args([
        "-l",
        "JavaScript",
        "-e",
        EVENTKIT_JXA,
        "--",
        &now_ms,
        &until_ms,
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .stdout(Stdio::piped());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| "Cannot query macOS Calendar.app via osascript".to_string())?;
    let group = rustix::process::Pid::from_raw(child.id() as i32);
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || bounded_read(stdout, MAX_EVENTKIT_BYTES, "EventKit"));
    let start = Instant::now();
    let failure = "macOS Calendar query failed or timed out";
    let wait_result = loop {
        if cancelled() {
            break Err("Cancelled".to_string());
        }
        if start.elapsed() > Duration::from_secs(2) {
            break Err(failure.to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break Err(failure.to_string()),
        }
    };
    let status = match wait_result {
        Ok(status) => status,
        Err(error) => {
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(error);
        }
    };
    let read_result = reader.join().map_err(|_| failure.to_string())?;
    if !status.success() {
        return Err(failure.into());
    }
    let bytes = read_result.map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| failure.to_string())?;
    parse_eventkit_json(&text, local)
}

#[cfg(not(target_os = "macos"))]
fn fetch_eventkit_events(
    _now: Timestamp,
    _until: Timestamp,
    _local: &TimeZone,
    _cancelled: &dyn Fn() -> bool,
) -> Result<Vec<ics::Event>, String> {
    Err("EventKit requires macOS".into())
}

fn default_calendar_file() -> Result<PathBuf, String> {
    dirs::home_dir()
        .map(|h| h.join(".local/share/aerocast/calendar.ics"))
        .ok_or_else(|| "Cannot determine home directory for local calendar".into())
}

fn read_existing_calendar_file(path: &Path) -> Result<Option<String>, String> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        match open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => std::fs::File::from(fd),
            Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
            Err(e) if e == rustix::io::Errno::LOOP => {
                return Err("Refusing to modify symlink calendar file".into());
            }
            Err(e) => return Err(format!("Cannot read calendar file: {}", io::Error::from(e))),
        }
    };
    #[cfg(not(unix))]
    let file = {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(m) if m.file_type().is_symlink() || !m.is_file() => {
                return Err("Refusing to modify symlink or non-regular calendar file".into());
            }
            Ok(_) => fs::File::open(path).map_err(|e| format!("Cannot read calendar file: {e}"))?,
            Err(e) => return Err(format!("Cannot read calendar file: {e}")),
        }
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("Cannot stat calendar file: {e}"))?;
    if !meta.is_file() {
        return Err("Calendar target must be a regular file".into());
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("Cannot read calendar file: {e}"))?;
    if text.len() as u64 > MAX_BYTES {
        return Err("Calendar exceeds 8 MiB".into());
    }
    Ok(Some(text))
}

fn write_calendar_atomic(path: &Path, content: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Calendar target path must be absolute".into());
    }
    if let Ok(meta) = path.symlink_metadata()
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err("Refusing to overwrite symlink or non-regular calendar file".into());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid calendar file path".to_string())?;
    let mut dir_builder = fs::DirBuilder::new();
    dir_builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }
    dir_builder
        .create(parent)
        .map_err(|e| format!("Cannot create calendar directory: {e}"))?;

    let mut rand = [0u8; 8];
    getrandom::fill(&mut rand).map_err(|e| format!("Cannot allocate temp file: {e}"))?;
    let mut suffix = String::with_capacity(16);
    for b in rand {
        let _ = write!(&mut suffix, "{b:02x}");
    }
    let tmp = parent.join(format!(".aerocast-cal-{suffix}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
        opts.custom_flags((OFlags::NOFOLLOW | OFlags::CLOEXEC).bits() as i32);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("Cannot create temporary calendar file: {e}"))?;
    if let Err(e) = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot write calendar file: {e}"));
    }
    drop(file);
    if let Ok(meta) = path.symlink_metadata()
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        let _ = fs::remove_file(&tmp);
        return Err("Refusing to overwrite symlink calendar file".into());
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot save calendar file: {e}"));
    }
    Ok(())
}

impl BuiltinPlugin for Calendar {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Calendar",
            "Search local calendars, subscribe to feeds, create events, and join meetings",
            vec![
                CommandContribution {
                    id: "search".into(),
                    title: TITLE.into(),
                    subtitle: None,
                    mode: CommandMode::View,
                    keywords: command().keywords,
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
                CommandContribution {
                    id: "create".into(),
                    title: CREATE_TITLE.into(),
                    subtitle: Some("Local .ics, Apple Calendar or Google Calendar".into()),
                    mode: CommandMode::View,
                    keywords: create_command().keywords,
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
            ],
        );
        manifest.capabilities.clipboard_write = true;
        if self.eventkit_active() {
            manifest.capabilities.exec_binaries.push("osascript".into());
        }
        if !self.feeds.is_empty() {
            manifest.capabilities.exec_binaries.push("curl".into());
        }
        manifest.capabilities.filesystem_read = self
            .sources
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        if let Ok(target) = self.target_write_path() {
            let path = target.display().to_string();
            if self.sources.is_empty() {
                manifest.capabilities.filesystem_read.push(path.clone());
            }
            manifest.capabilities.filesystem_write.push(path);
        }
        manifest.capabilities.network_domains = self
            .feeds
            .iter()
            .filter_map(|raw| validate_feed_url(raw).ok()?.domain().map(str::to_owned))
            .collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![command(), create_command()]
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
        if let Ok(mut feeds) = self.feed_cache.lock() {
            feeds.clear();
        }
        if let Ok(mut ek) = self.eventkit_cache.lock() {
            *ek = None;
        }
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.calendar:search" && action == "search")
            .then_some("Search upcoming events…")
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        self.agenda(
            query,
            limit,
            cancelled,
            Timestamp::now(),
            TimeZone::system(),
        )
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if key.as_str() == "builtin.calendar:create" && action == "create" {
            let now = Zoned::now();
            let (default_date, default_time) = default_event_date_time(&now);
            return create_event_form(&default_date, &default_time);
        }
        if let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        if key.as_str() == "builtin.calendar:search" {
            if let Some(&(_, field, label)) = EVENT_FIELDS.iter().find(|&&(id, _, _)| id == action)
                && let Some(value) = copyable_field(payload, field)
            {
                return PluginActionOutcome::CopyToClipboard {
                    text: value.to_owned(),
                    concealed: false,
                    hud: Some(format!("Copied {}", label.to_lowercase())),
                    hide_overlay: true,
                };
            }
            match action {
                "join" | "confirm-join" => {
                    if let Some(url) = payload.get("meeting").and_then(|s| meeting(s)) {
                        if action == "join" && self.display.confirm_join {
                            return PluginActionOutcome::PushDetailWithActions {
                                title: "Join meeting?".into(),
                                markdown: format!(
                                    "Open **{}** in your selected browser?",
                                    url.host_str().unwrap_or_default()
                                ),
                                metadata: vec![],
                                actions: vec![self::action("confirm-join", "Join Meeting")],
                                payload: BTreeMap::from([("meeting".into(), url.to_string())]),
                            };
                        }
                        if let Some(browser) = &self.display.browser {
                            let Ok(apps) = self.backend.discover_apps() else {
                                return PluginActionOutcome::Error(
                                    "Could not list installed browsers".into(),
                                );
                            };
                            let mut matches = apps.iter().filter(|app| {
                                app.app_id.eq_ignore_ascii_case(browser)
                                    || app.name.eq_ignore_ascii_case(browser)
                            });
                            let (Some(app), None) = (matches.next(), matches.next()) else {
                                return PluginActionOutcome::Error(
                                    "Select an installed meeting browser in Calendar settings"
                                        .into(),
                                );
                            };
                            if cancelled() || self.backend.is_session_locked() {
                                return PluginActionOutcome::Error("Cancelled".into());
                            }
                            return match self.backend.open_url_or_path_with(url.as_str(), app) {
                                Ok(()) => PluginActionOutcome::Done {
                                    hide_overlay: true,
                                    hud: None,
                                    toast: None,
                                },
                                Err(e) => PluginActionOutcome::Error(e.to_string()),
                            };
                        }
                        return PluginActionOutcome::OpenTarget {
                            target: url.to_string(),
                            hide_overlay: true,
                        };
                    }
                }
                "open" => {
                    if let Some(app) = payload.get("open_app") {
                        if app == "apple-calendar" {
                            if self.backend.profile() != OsProfile::Macos {
                                return PluginActionOutcome::Error(
                                    "Apple Calendar requires macOS".into(),
                                );
                            }
                            let Ok(start_ms) = payload
                                .get("start_ms")
                                .ok_or(())
                                .and_then(|s| s.parse::<i64>().map_err(|_| ()))
                            else {
                                return PluginActionOutcome::Error(
                                    "Invalid calendar event timestamp".into(),
                                );
                            };
                            let uid = payload
                                .get("event_uid")
                                .map(String::as_str)
                                .filter(|s| {
                                    !s.is_empty()
                                        && s.len() <= 512
                                        && !s.chars().any(char::is_control)
                                });
                            if cancelled() || self.backend.is_session_locked() {
                                return PluginActionOutcome::Error("Cancelled".into());
                            }
                            return match open_eventkit_event(start_ms, uid, cancelled) {
                                Ok(()) => PluginActionOutcome::Done {
                                    hide_overlay: true,
                                    hud: None,
                                    toast: None,
                                },
                                Err(e) => PluginActionOutcome::Error(e),
                            };
                        }
                        if let Some(url) = payload
                            .get("open_url")
                            .and_then(|s| validate_open_calendar_url(s))
                        {
                            return PluginActionOutcome::OpenTarget {
                                target: url.to_string(),
                                hide_overlay: true,
                            };
                        }
                    }
                }
                "detail" => {
                    let title = payload
                        .get("title")
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| "Calendar Event".into());
                    let notes = payload.get("notes").map(String::as_str).unwrap_or("").trim();
                    let markdown = if notes.is_empty() {
                        "No description or notes for this event.".into()
                    } else {
                        notes.to_string()
                    };
                    let mut metadata = Vec::new();
                    if let Some(when) = payload.get("when").filter(|s| !s.is_empty()) {
                        metadata.push(("When".into(), when.clone()));
                    }
                    if let Some(cal) = payload.get("calendar").filter(|s| !s.is_empty()) {
                        metadata.push(("Calendar".into(), cal.clone()));
                    }
                    if let Some(loc) = payload.get("location").filter(|s| !s.is_empty())
                        && payload.get("meeting").map(String::as_str) != Some(loc.as_str())
                    {
                        metadata.push(("Location".into(), loc.clone()));
                    }
                    if let Some(host) = payload
                        .get("meeting")
                        .and_then(|s| meeting(s))
                        .and_then(|u| u.domain().map(str::to_owned))
                    {
                        metadata.push(("Meeting".into(), host));
                    }
                    if let Some(host) = payload
                        .get("web_link")
                        .and_then(|s| safe_https_url(s))
                        .and_then(|u| u.domain().map(str::to_owned))
                    {
                        metadata.push(("Link".into(), host));
                    }
                    let imminent = payload
                        .get("imminent")
                        .is_some_and(|v| v == "true");
                    let actions = build_event_actions(payload, imminent, false);
                    return PluginActionOutcome::PushDetailWithActions {
                        title,
                        markdown,
                        metadata,
                        actions,
                        payload: payload.clone(),
                    };
                }
                "open-link" => {
                    if let Some(url) = payload.get("web_link").and_then(|s| safe_https_url(s)) {
                        return PluginActionOutcome::OpenTarget {
                            target: url.to_string(),
                            hide_overlay: true,
                        };
                    }
                }
                "open-maps" => {
                    if let Some(url) = payload
                        .get("location")
                        .and_then(|loc| maps_url(loc, self.backend.profile()))
                    {
                        return PluginActionOutcome::OpenTarget {
                            target: url,
                            hide_overlay: true,
                        };
                    }
                }
                "duplicate" => {
                    let now = Zoned::now();
                    let (fallback_date, fallback_time) = default_event_date_time(&now);
                    let title = payload.get("title").map(String::as_str).unwrap_or("");
                    let date = payload
                        .get("date")
                        .filter(|s| !s.is_empty())
                        .map_or(fallback_date.as_str(), String::as_str);
                    let time = payload
                        .get("time")
                        .filter(|s| !s.is_empty())
                        .map_or(fallback_time.as_str(), String::as_str);
                    let duration = payload
                        .get("duration")
                        .filter(|s| !s.is_empty())
                        .map_or("30", String::as_str);
                    let location = payload.get("location").map(String::as_str).unwrap_or("");
                    let notes = payload.get("notes").map(String::as_str).unwrap_or("");
                    return event_form(
                        "Duplicate Calendar Event",
                        title,
                        date,
                        time,
                        duration,
                        location,
                        notes,
                    );
                }
                "copy" | "copy-event" => {
                    if let Some(text) = payload.get("event") {
                        return PluginActionOutcome::CopyToClipboard {
                            text: text.clone(),
                            concealed: false,
                            hud: Some("Copied event".into()),
                            hide_overlay: true,
                        };
                    }
                }
                "copy-meeting" => {
                    if let Some(url) = payload.get("meeting").and_then(|s| meeting(s)) {
                        return PluginActionOutcome::CopyToClipboard {
                            text: url.to_string(),
                            concealed: false,
                            hud: Some("Copied meeting link".into()),
                            hide_overlay: true,
                        };
                    }
                }
                "copy-location" => {
                    if let Some(location) = payload.get("location").filter(|s| !s.is_empty()) {
                        return PluginActionOutcome::CopyToClipboard {
                            text: location.clone(),
                            concealed: false,
                            hud: Some("Copied location".into()),
                            hide_overlay: true,
                        };
                    }
                }
                "copy-notes" => {
                    if let Some(notes) = payload.get("notes").filter(|s| !s.trim().is_empty()) {
                        return PluginActionOutcome::CopyToClipboard {
                            text: notes.clone(),
                            concealed: false,
                            hud: Some("Copied notes".into()),
                            hide_overlay: true,
                        };
                    }
                }
                _ => {}
            }
        }
        PluginActionOutcome::Error("Invalid calendar action or meeting link".into())
    }

    fn submit_form(
        &self,
        stable_key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if !matches!(
            stable_key.as_str(),
            "builtin.calendar:create" | "builtin.calendar:search"
        ) {
            return PluginActionOutcome::Error("Unknown calendar form".into());
        }
        let validated = match validate_event_form(values) {
            Ok(form) => form,
            Err(errors) => return PluginActionOutcome::FormValidationErrors(errors),
        };
        let destination = values.get("destination").map_or("local", String::as_str);
        if destination == "google" {
            return match google_event_url(&validated, TimeZone::system()) {
                Ok(target) => PluginActionOutcome::OpenTarget {
                    target,
                    hide_overlay: true,
                },
                Err(e) => PluginActionOutcome::Error(e),
            };
        }
        if !matches!(destination, "local" | "ical") {
            return PluginActionOutcome::Error("Choose a calendar destination".into());
        }
        match self.create_event_from_form(
            &validated,
            Timestamp::now(),
            cancelled,
            destination == "ical",
        ) {
            Ok(Some(target)) => PluginActionOutcome::OpenTarget {
                target,
                hide_overlay: true,
            },
            Ok(None) => PluginActionOutcome::Done {
                hide_overlay: false,
                hud: Some("Event created".into()),
                toast: None,
            },
            Err(err) => PluginActionOutcome::Error(err),
        }
    }
}

pub struct ValidatedEventForm<'a> {
    pub title: &'a str,
    pub date: Date,
    pub time: Option<Time>,
    pub duration_mins: i64,
    pub location: &'a str,
    pub notes: &'a str,
    pub attendees: Vec<&'a str>,
}

impl ValidatedEventForm<'_> {
    pub fn start(&self, zone: TimeZone) -> Result<Option<Timestamp>, String> {
        self.time
            .map(|time| {
                jiff::civil::DateTime::from_parts(self.date, time)
                    .to_zoned(zone)
                    .map(|z| z.timestamp())
                    .map_err(|e| e.to_string())
            })
            .transpose()
    }
}

fn google_event_url(form: &ValidatedEventForm<'_>, zone: TimeZone) -> Result<String, String> {
    let dates = if let Some(start) = form.start(zone)? {
        let end = start
            .checked_add(form.duration_mins.minutes())
            .map_err(|e| e.to_string())?;
        let utc = |t: Timestamp| {
            t.to_zoned(TimeZone::UTC)
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string()
        };
        format!("{}/{}", utc(start), utc(end))
    } else {
        let end = form.date.checked_add(1.day()).map_err(|e| e.to_string())?;
        format!(
            "{}/{}",
            form.date.strftime("%Y%m%d"),
            end.strftime("%Y%m%d")
        )
    };
    let mut url = Url::parse("https://calendar.google.com/calendar/r/eventedit")
        .map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("action", "TEMPLATE")
        .append_pair("text", form.title)
        .append_pair("dates", &dates)
        .append_pair("location", form.location)
        .append_pair("details", form.notes);
    if !form.attendees.is_empty() {
        url.query_pairs_mut()
            .append_pair("add", &form.attendees.join(","));
    }
    Ok(url.into())
}

fn parse_event_time_field(raw: &str) -> Result<Option<Time>, ()> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("all-day") || s.eq_ignore_ascii_case("all day") {
        return Ok(None);
    }
    if !s.is_ascii() {
        return Err(());
    }
    if s.len() == 5
        && let Some(t) = Time::strptime("%H:%M", s)
            .ok()
            .filter(|t| t.strftime("%H:%M").to_string() == s)
    {
        return Ok(Some(t));
    }
    if (6..=8).contains(&s.len()) {
        let suffix = &s[s.len() - 2..];
        let is_pm = if suffix.eq_ignore_ascii_case("PM") {
            true
        } else if suffix.eq_ignore_ascii_case("AM") {
            false
        } else {
            return Err(());
        };
        let clock = s[..s.len() - 2].trim_end_matches(' ');
        let Some((h_str, m_str)) = clock.split_once(':') else {
            return Err(());
        };
        if !(1..=2).contains(&h_str.len())
            || m_str.len() != 2
            || !h_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(());
        }
        let h12: i8 = h_str.parse().map_err(|_| ())?;
        let mm: i8 = m_str.parse().map_err(|_| ())?;
        if !(1..=12).contains(&h12) || !(0..=59).contains(&mm) {
            return Err(());
        }
        let h24 = match (h12, is_pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, false) => h,
            (h, true) => h + 12,
        };
        return Time::new(h24, mm, 0, 0).map(Some).map_err(|_| ());
    }
    Err(())
}

pub fn validate_event_form(
    values: &BTreeMap<String, String>,
) -> Result<ValidatedEventForm<'_>, BTreeMap<String, String>> {
    let mut errors = BTreeMap::new();

    let title = values.get("title").map(String::as_str).unwrap_or("").trim();
    if title.is_empty() || title.chars().count() > 512 || title.chars().any(char::is_control) {
        errors.insert(
            "title".into(),
            "Enter an event title (1–512 characters, no control characters)".into(),
        );
    }

    let date_str = values.get("date").map(String::as_str).unwrap_or("").trim();
    let parsed_date = if date_str.len() == 10 && date_str.is_ascii() {
        Date::strptime("%Y-%m-%d", date_str)
            .ok()
            .filter(|d| d.strftime("%Y-%m-%d").to_string() == date_str)
    } else {
        None
    };
    if parsed_date.is_none() {
        errors.insert("date".into(), "Date must use YYYY-MM-DD format".into());
    }

    let time_str = values.get("time").map(String::as_str).unwrap_or("").trim();
    let parsed_time = match parse_event_time_field(time_str) {
        Ok(opt_time) => Some(opt_time),
        Err(()) => {
            errors.insert(
                "time".into(),
                "Enter a valid time (e.g. 9:30 AM) or All Day".into(),
            );
            None
        }
    };
    let is_all_day = matches!(parsed_time, Some(None));

    let duration_str = values
        .get("duration")
        .map(String::as_str)
        .unwrap_or("30")
        .trim();
    let parsed_duration = if is_all_day {
        Some(0)
    } else {
        match duration_str.parse::<i64>() {
            Ok(mins) if (1..=1440).contains(&mins) => Some(mins),
            Ok(_) => {
                errors.insert(
                    "duration".into(),
                    "Duration must be between 1 and 1440 minutes".into(),
                );
                None
            }
            Err(_) => {
                errors.insert(
                    "duration".into(),
                    "Duration must be a number of minutes (15, 30, 45, 60, 90, 120)".into(),
                );
                None
            }
        }
    };

    let location = values
        .get("location")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    if location.chars().count() > 4096 || location.chars().any(char::is_control) {
        errors.insert(
            "location".into(),
            "Location is too long or contains control characters".into(),
        );
    }

    let notes = values.get("notes").map(String::as_str).unwrap_or("");
    if notes.chars().count() > 16384
        || notes
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        errors.insert(
            "notes".into(),
            "Notes are too long or contain invalid control characters".into(),
        );
    }

    let mut attendees = Vec::new();
    for email in values
        .get("attendees")
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let valid = email.len() <= 254
            && email.split_once('@').is_some_and(|(local, domain)| {
                !local.is_empty()
                    && local.len() <= 64
                    && !local.starts_with('.')
                    && !local.ends_with('.')
                    && !local.contains("..")
                    && local
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                    && domain.contains('.')
                    && domain.split('.').all(|part| {
                        !part.is_empty()
                            && !part.starts_with('-')
                            && !part.ends_with('-')
                            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
            });
        if !valid || attendees.len() >= 100 {
            errors.insert(
                "attendees".into(),
                "Enter up to 100 valid email addresses, separated by commas".into(),
            );
            break;
        }
        if !attendees
            .iter()
            .any(|other: &&str| other.eq_ignore_ascii_case(email))
        {
            attendees.push(email);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidatedEventForm {
        title,
        date: parsed_date.expect("validated date"),
        time: parsed_time.expect("validated time"),
        duration_mins: parsed_duration.expect("validated duration"),
        attendees,
        location,
        notes,
    })
}

#[derive(Default)]
pub struct ConnectedEvents {
    events: Vec<ics::Event>,
    selected: bool,
    error: Option<&'static str>,
}

impl ConnectedEvents {
    pub fn selected(error: Option<&'static str>) -> Self {
        Self {
            selected: true,
            error,
            ..Self::default()
        }
    }

    pub fn add(
        &mut self,
        title: String,
        times: (Zoned, Zoned),
        all_day: bool,
        location: String,
        description: String,
        video: Vec<String>,
    ) {
        self.add_with_app(title, times, all_day, location, description, video, None, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_with_app(
        &mut self,
        title: String,
        times: (Zoned, Zoned),
        all_day: bool,
        location: String,
        description: String,
        video: Vec<String>,
        open_url: Option<String>,
        source_app: Option<String>,
    ) {
        if let Some(mut event) =
            ics::Event::from_external(title, location, description, all_day, times.0, times.1)
        {
            event.link = video.iter().find_map(|url| meeting(url)).or(event.link);
            if event.web_link.as_ref() == event.link.as_ref() {
                event.web_link = None;
            }
            if let (Some(app_name), Some(url)) = (source_app, open_url)
                && validate_open_calendar_url(&url).is_some()
            {
                event.calendar_name = Some(app_name.clone());
                event.open_app = Some(ics::OpenApp::Web {
                    app_name,
                    url: Some(url),
                    kind: None,
                });
            }
            self.selected = true;
            self.events.push(event);
        }
    }
}

pub struct LauncherCalendar(Calendar);

impl LauncherCalendar {
    pub fn new(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Self {
        Self(configured(config, backend))
    }

    pub fn search(
        &self,
        query: &str,
        root: bool,
        connected: &ConnectedEvents,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let now = Timestamp::now();
        let home = root && query.trim().is_empty();
        let mut rows = self.0.agenda_with(
            query,
            if root { 8 } else { 100 },
            cancelled,
            now,
            TimeZone::system(),
            connected,
            home,
        )?;
        if home {
            rows.truncate(1);
        }
        Ok(rows)
    }
}

impl Calendar {
    fn eventkit_active(&self) -> bool {
        cfg!(target_os = "macos")
            && self.backend.profile() == OsProfile::Macos
            && !matches!(self.eventkit, EventKitMode::Off)
    }

    fn target_write_path(&self) -> Result<PathBuf, String> {
        if let Some(first) = self.sources.first() {
            if !first.is_absolute() {
                return Err("First calendar source must be an absolute path".into());
            }
            return Ok(first.clone());
        }
        default_calendar_file()
    }

    fn create_event_from_form(
        &self,
        form: &ValidatedEventForm<'_>,
        stamp: Timestamp,
        cancelled: &dyn Fn() -> bool,
        open_import: bool,
    ) -> Result<Option<String>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Err("Session locked".into());
        }
        if cancelled() {
            return Err("Cancelled".into());
        }

        let vevent = ics::format_vevent(
            &ics::NewEvent {
                title: form.title,
                date: form.date,
                time: form.time,
                duration_mins: form.duration_mins,
                attendees: &form.attendees,
                location: form.location,
                notes: form.notes,
            },
            stamp,
        )?;
        if cancelled() || self.backend.is_session_locked() {
            self.clear_session();
            return Err("Cancelled".into());
        }

        if open_import {
            // Import only this event, never the user's entire local calendar.
            let path = dirs::cache_dir()
                .ok_or("Cannot find cache directory")?
                .join("aerocast/calendar")
                .join(format!("event-{}.ics", stamp.as_nanosecond()));
            let content = ics::append_vevent(None, &vevent)?;
            write_calendar_atomic(&path, &content)?;
            return Ok(Some(path.to_string_lossy().into_owned()));
        }
        let target = self.target_write_path()?;
        let existing = read_existing_calendar_file(&target)?;
        let updated = ics::append_vevent(existing.as_deref(), &vevent)?;
        if updated.len() as u64 > MAX_BYTES {
            return Err("Calendar exceeds 8 MiB".into());
        }
        // Validate the resulting ICS parses cleanly before persisting.
        ics::parse(&updated, &TimeZone::UTC, cancelled)?;
        if cancelled() || self.backend.is_session_locked() {
            self.clear_session();
            return Err("Cancelled".into());
        }
        write_calendar_atomic(&target, &updated)?;
        self.clear_session();
        Ok(None)
    }

    fn load_feed(
        &self,
        feed_url: &str,
        local: &TimeZone,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Vec<ics::Event>>, String> {
        validate_feed_url(feed_url)?;
        if let Ok(guard) = self.feed_cache.lock()
            && let Some(cached) = guard.get(feed_url)
            && cached.fetched_at.elapsed()
                < self
                    .display
                    .menu
                    .as_ref()
                    .map_or(FEED_CACHE_TTL, |m| m.refresh)
            && cached.local == *local
        {
            return Ok(Arc::clone(&cached.events));
        }
        let text = fetch_feed_ics(feed_url, cancelled)?;
        if cancelled() {
            return Ok(Arc::new(vec![]));
        }
        let mut events = ics::parse(&text, local, cancelled)?;
        if let Some(open_app) = feed_open_app(feed_url) {
            let cal_name = open_app.app_name().to_string();
            for event in &mut events {
                event.open_app = Some(open_app.clone());
                if event.calendar_name.is_none() {
                    event.calendar_name = Some(cal_name.clone());
                }
            }
        }
        let parsed = Arc::new(events);
        if cancelled() || self.backend.is_session_locked() {
            self.clear_session();
            return Ok(Arc::new(vec![]));
        }
        if let Ok(mut guard) = self.feed_cache.lock() {
            guard.insert(
                feed_url.to_string(),
                CachedFeed {
                    fetched_at: Instant::now(),
                    local: local.clone(),
                    events: Arc::clone(&parsed),
                },
            );
        }
        Ok(parsed)
    }

    fn load_eventkit(
        &self,
        now: Timestamp,
        until: Timestamp,
        local: &TimeZone,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Vec<ics::Event>>, String> {
        if let Ok(guard) = self.eventkit_cache.lock()
            && let Some(cached) = guard.as_ref()
            && cached.fetched_at.elapsed()
                < self
                    .display
                    .menu
                    .as_ref()
                    .map_or(EVENTKIT_CACHE_TTL, |m| m.refresh)
            && cached.local == *local
        {
            return Ok(Arc::clone(&cached.events));
        }
        let events = Arc::new(fetch_eventkit_events(now, until, local, cancelled)?);
        if cancelled() || self.backend.is_session_locked() {
            self.clear_session();
            return Ok(Arc::new(vec![]));
        }
        if let Ok(mut guard) = self.eventkit_cache.lock() {
            *guard = Some(CachedEventKit {
                fetched_at: Instant::now(),
                local: local.clone(),
                events: Arc::clone(&events),
            });
        }
        Ok(events)
    }

    fn agenda(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        now: Timestamp,
        local: TimeZone,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.agenda_with(
            query,
            limit,
            cancelled,
            now,
            local,
            &ConnectedEvents::default(),
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn agenda_with(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        now: Timestamp,
        local: TimeZone,
        connected: &ConnectedEvents,
        home: bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        let ek_active = self.eventkit_active();
        // The first creation may happen after startup. Don't require a local
        // file to exist for feed-only or EventKit-only configurations.
        let default_file = (self.sources.is_empty() && !self.display.local_disabled)
            .then(default_calendar_file)
            .and_then(Result::ok)
            .filter(|p| p.symlink_metadata().is_ok());
        let sources: Vec<_> = self
            .sources
            .iter()
            .chain(default_file.iter())
            .filter(|path| {
                !self.display.local_disabled && !self.display.hidden_sources.contains(path)
            })
            .collect();
        if sources.is_empty() && self.feeds.is_empty() && !ek_active && !connected.selected {
            if self.display.local_disabled
                || self.display.feeds_paused
                || !self.display.hidden_sources.is_empty()
            {
                return Ok(vec![]);
            }
            return Err("Select calendars in Manage Connections or add calendar sources in ~/.aerocast.toml".into());
        }
        if sources.len() + self.feeds.len() > 16 {
            return Err("Configure at most 16 calendars".into());
        }
        let limit = limit.min(100);
        if limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        let until = now
            .to_zoned(local.clone())
            .checked_add(self.days.days())
            .map_err(|e| e.to_string())?
            .timestamp();
        // An ICS event without DTEND is instantaneous. Include the preceding
        // minute for the scheduler, then apply the exact due window below.
        let since = if self.display.auto_lead.is_some() {
            now.checked_sub(60.seconds()).unwrap_or(now)
        } else {
            now
        };
        if query.len() > cast_platform::MAX_SEARCH_QUERY_BYTES {
            return Err("Enter a shorter calendar search".into());
        }
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut rows = BTreeMap::new();
        let mut budget = 1_000_000;
        let mut source_batches: Vec<Arc<Vec<ics::Event>>> = Vec::new();

        for (index, &path) in sources.iter().enumerate() {
            if self.backend.is_session_locked() {
                self.clear_session();
                return Ok(vec![]);
            }
            if cancelled() {
                return Ok(vec![]);
            }
            let error = || {
                format!(
                    "Cannot read calendar {}. Check the local file path and permissions.",
                    index + 1
                )
            };
            if !path.is_absolute() {
                return Err(error());
            }
            #[cfg(unix)]
            let file = {
                use rustix::fs::{Mode, OFlags, open};
                std::fs::File::from(
                    open(
                        path,
                        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .map_err(|_| error())?,
                )
            };
            #[cfg(not(unix))]
            let file = {
                if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                    return Err(error());
                }
                std::fs::File::open(path).map_err(|_| error())?
            };
            let meta = file.metadata().map_err(|_| error())?;
            if !meta.is_file() {
                return Err(error());
            }
            let stamp = file_stamp(&meta);
            let cached = self
                .cache
                .lock()
                .unwrap()
                .get(path)
                .filter(|c| c.stamp == stamp && c.local == local)
                .map(|c| Arc::clone(&c.events));
            let events = if let Some(events) = cached {
                events
            } else {
                let mut text = String::new();
                file.take(MAX_BYTES + 1)
                    .read_to_string(&mut text)
                    .map_err(|_| error())?;
                if text.len() as u64 > MAX_BYTES {
                    return Err("Calendar exceeds 8 MiB".into());
                }
                let parsed = Arc::new(ics::parse(&text, &local, cancelled)?);
                if cancelled() {
                    return Ok(vec![]);
                }
                self.cache.lock().unwrap().insert(
                    path.clone(),
                    CachedCalendar {
                        stamp,
                        local: local.clone(),
                        events: Arc::clone(&parsed),
                    },
                );
                parsed
            };
            source_batches.push(events);
        }

        for feed in &self.feeds {
            if self.backend.is_session_locked() {
                self.clear_session();
                return Ok(vec![]);
            }
            if cancelled() {
                return Ok(vec![]);
            }
            match self.load_feed(feed, &local, cancelled) {
                Ok(events) => source_batches.push(events),
                Err(_) if connected.selected => continue,
                Err(e) => return Err(e),
            }
        }

        if ek_active {
            if self.backend.is_session_locked() {
                self.clear_session();
                return Ok(vec![]);
            }
            if cancelled() {
                return Ok(vec![]);
            }
            match self.load_eventkit(since, until, &local, cancelled) {
                Ok(events) => source_batches.push(events),
                Err(err) => {
                    if !connected.selected
                        && (self.display.auto_lead.is_some()
                            || self.eventkit == EventKitMode::Always
                            || (sources.is_empty() && self.feeds.is_empty()))
                    {
                        return Err(err);
                    }
                }
            }
        }

        for (index, events) in source_batches
            .iter()
            .map(|v| v.as_slice())
            .chain([connected.events.as_slice()])
            .enumerate()
        {
            for (number, event) in events.iter().enumerate() {
                if cancelled() {
                    return Ok(vec![]);
                }
                if ((home || self.display.hide_all_day) && event.all_day)
                    || ((home || self.display.meetings_only) && event.link.is_none())
                {
                    continue;
                }
                let haystack = format!("{} {} {}", event.title, event.location, event.description)
                    .to_lowercase();
                if !words.iter().all(|w| haystack.contains(w)) {
                    continue;
                }
                event.visit(since, until, cancelled, &mut budget, |start, end| {
                    if self.display.auto_lead.is_some_and(|lead| {
                        !auto_join::due(now.as_second(), start.as_second(), lead)
                    }) || (self.display.hide_ongoing && start < now)
                        || self
                            .display
                            .menu
                            .as_ref()
                            .is_some_and(|menu| !menu.visible(now, start))
                    {
                        return;
                    }
                    // Prefer the next call over a meeting already in progress.
                    let delta = start.as_second() - now.as_second();
                    if home && (delta > 15 * 60 || end <= now) {
                        return;
                    }
                    let order = if home && delta < 0 {
                        -delta + 900
                    } else {
                        delta
                    };
                    let key = (order, index, number);
                    if rows.len() == limit
                        && rows.last_key_value().is_some_and(|(last, _)| key >= *last)
                    {
                        return;
                    }
                    let date = start.to_zoned(local.clone());
                    let badge = relative_time_badge(now, start, &local);
                    let when_label = if self.display.desktop {
                        widgets::desktop_time(now, &date, end, event.all_day, &badge)
                    } else if event.all_day {
                        format!("{badge} · {} · All day", date.strftime("%a %Y-%m-%d"))
                    } else {
                        let end_zoned = end.to_zoned(local.clone());
                        let mut label = date.strftime("%a %Y-%m-%d %H:%M").to_string();
                        if end_zoned.timestamp() > start {
                            let fmt = if date.date() == end_zoned.date() {
                                "%H:%M"
                            } else {
                                "%Y-%m-%d %H:%M"
                            };
                            label.push_str(&format!("–{}", end_zoned.strftime(fmt)));
                        }
                        format!("{badge} · {label}")
                    };
                    let mut label = when_label.clone();
                    if let Some(url) = &event.link
                        && !self.display.desktop
                    {
                        label.push_str(&format!(
                            " · Join {}",
                            url.host_str().unwrap_or_default()
                        ));
                    }
                    let mut title = event.title.clone();
                    if self.display.desktop {
                        title = widgets::desktop_text(&title);
                        if title.is_empty() {
                            title = "Untitled event".into();
                        }
                        let room = widgets::desktop_text(&event.location);
                        if !room.is_empty() {
                            label.push_str(&format!(" · {room}"));
                        }
                    } else if !event.location.is_empty() && !event.location.contains("://") {
                        label.push_str(&format!(" · {}", event.location));
                    }
                    let imminent_meeting =
                        event.link.is_some() && delta <= 15 * 60 && (end > now || delta == 0);
                    let mut payload = BTreeMap::new();
                    if self.display.auto_lead.is_some() {
                        if let Some(url) = &event.link {
                            payload.insert("meeting".into(), url.to_string());
                        }
                        payload.insert("start".into(), start.as_second().to_string());
                        payload.insert("end".into(), end.as_second().to_string());
                    } else {
                        payload.insert("title".into(), event.title.clone());
                        payload.insert("when".into(), when_label.clone());
                        let copy_text = if event.location.is_empty() {
                            format!("{}\n{when_label}", event.title)
                        } else {
                            format!("{}\n{when_label}\n{}", event.title, event.location)
                        };
                        payload.insert("event".into(), copy_text);
                        payload.insert("date".into(), date.strftime("%Y-%m-%d").to_string());
                        payload.insert(
                            "time".into(),
                            if event.all_day {
                                "All Day".into()
                            } else {
                                format_time_12h(date.hour(), date.minute())
                            },
                        );
                        let duration_mins = if event.all_day {
                            30
                        } else {
                            ((end.as_second() - start.as_second()) / 60).max(15)
                        };
                        payload.insert(
                            "duration".into(),
                            nearest_duration_option(duration_mins).into(),
                        );
                        if imminent_meeting {
                            payload.insert("imminent".into(), "true".into());
                        }
                        if let Some(url) = &event.link {
                            payload.insert("meeting".into(), url.to_string());
                        }
                        if let Some(web) = &event.web_link
                            && event.link.as_ref() != Some(web)
                        {
                            payload.insert("web_link".into(), web.to_string());
                        }
                        if !event.location.is_empty() {
                            payload.insert("location".into(), event.location.clone());
                        }
                        if !event.description.is_empty() {
                            payload.insert("notes".into(), event.description.clone());
                        }
                        if let Some(cal) = &event.calendar_name {
                            payload.insert("calendar".into(), cal.clone());
                        }
                        if let Some(open_app) = &event.open_app {
                            match open_app {
                                ics::OpenApp::AppleCalendar => {
                                    payload.insert("open_app".into(), "apple-calendar".into());
                                    payload.insert(
                                        "start_ms".into(),
                                        start.as_millisecond().to_string(),
                                    );
                                    if let Some(uid) = &event.uid {
                                        payload.insert("event_uid".into(), uid.clone());
                                    }
                                    if !payload.contains_key("calendar") {
                                        payload.insert("calendar".into(), "Apple Calendar".into());
                                    }
                                }
                                ics::OpenApp::Web { app_name, .. } => {
                                    if let Some(url) = open_app.resolve_url(&date)
                                        && validate_open_calendar_url(&url).is_some()
                                    {
                                        payload.insert("open_app".into(), app_name.clone());
                                        payload.insert("open_url".into(), url);
                                        if !payload.contains_key("calendar") {
                                            payload.insert("calendar".into(), app_name.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let actions = if self.display.auto_lead.is_some() {
                        vec![action("join", "Join Meeting")]
                    } else {
                        build_event_actions(&payload, imminent_meeting, true)
                    };
                    rows.insert(
                        key,
                        CatalogEntry {
                            title,
                            subtitle: Some(label),
                            category: badge,
                            actions,
                            payload,
                            ..command()
                        },
                    );
                    if rows.len() > limit {
                        rows.pop_last();
                    }
                })?;
            }
        }
        if rows.is_empty()
            && let Some(error) = connected.error
        {
            return Err(error.into());
        }
        Ok(rows.into_values().collect())
    }
}
