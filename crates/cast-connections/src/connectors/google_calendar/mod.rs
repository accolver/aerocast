use crate::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::Deserialize;

#[cfg(test)]
mod tests;

struct GoogleCalendar;

pub fn connector() -> impl Connector<Record = Appointment> {
    GoogleCalendar
}

const API: &str = "https://www.googleapis.com";
const WEEK: i64 = 7 * 24 * 60 * 60;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    #[serde(default = "empty_vec")]
    items: Vec<T>,
    next_page_token: Option<String>,
}
fn empty_vec<T>() -> Vec<T> {
    Vec::new()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Calendar {
    id: String,
    access_role: Option<String>,
    summary: String,
    summary_override: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    location: Option<String>,
    description: Option<String>,
    html_link: Option<String>,
    hangout_link: Option<String>,
    conference_data: Option<Conference>,
    #[serde(default)]
    attendees: Vec<Attendee>,
    status: String,
    summary: Option<String>,
    start: Option<EventTime>,
    end: Option<EventTime>,
}

#[derive(Deserialize)]
struct Attendee {
    #[serde(rename = "self")]
    me: Option<bool>,
    #[serde(rename = "responseStatus")]
    response: Option<String>,
}

#[derive(Deserialize)]
struct Conference {
    #[serde(rename = "entryPoints", default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "entryPointType")]
    kind: String,
    uri: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventTime {
    date: Option<String>,
    date_time: Option<String>,
}

enum Schedule {
    AllDay(Date, Date),
    Timed(Timestamp, Timestamp),
}

pub(crate) struct Appointment {
    location: String,
    description: String,
    html_link: Option<String>,
    video: Vec<String>,
    title: String,
    schedule: Schedule,
}

fn google_open_url(html_link: Option<&str>, start: &jiff::Zoned) -> String {
    if let Some(raw) = html_link
        && raw.len() <= 2048
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
        && let Ok(url) = url::Url::parse(raw)
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.domain(),
            Some("calendar.google.com" | "www.google.com")
        )
        && url.path() == "/calendar/event"
        && let Some((_, eid)) = url.query_pairs().find(|(k, _)| k == "eid")
        && !eid.is_empty()
        && eid.len() <= 1024
        && eid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+=/".contains(&b))
    {
        let encoded =
            url::form_urlencoded::byte_serialize(eid.as_bytes()).collect::<String>();
        return format!("https://calendar.google.com/calendar/event?eid={encoded}");
    }
    let day = start.date();
    format!(
        "https://calendar.google.com/calendar/r/day/{}/{}/{}",
        day.year(),
        day.month(),
        day.day()
    )
}

impl Appointment {
    pub(crate) fn occurrence(self) -> Option<Occurrence> {
        let zone = TimeZone::system();
        let (start, end, all_day) = match self.schedule {
            Schedule::Timed(a, b) => (a.to_zoned(zone.clone()), b.to_zoned(zone), false),
            Schedule::AllDay(a, b) => (
                a.at(0, 0, 0, 0).to_zoned(zone.clone()).ok()?,
                b.tomorrow().ok()?.at(0, 0, 0, 0).to_zoned(zone).ok()?,
                true,
            ),
        };
        let open_url = google_open_url(self.html_link.as_deref(), &start);
        Some(Occurrence {
            title: self.title,
            start,
            end,
            all_day,
            location: self.location,
            description: self.description,
            video: self.video,
            open_url: Some(open_url),
            source_app: Some("Google Calendar".into()),
        })
    }
}

pub(crate) fn agenda_spec() -> Definition {
    let mut d = GoogleCalendar.definition();
    d.operations = &[
        Operation {
            name: "list_calendars",
            phase: Phase::Discover,
            origin: API,
            path: "/calendar/v3/users/me/calendarList",
            query: &[
                "minAccessRole=reader",
                "fields=nextPageToken,items(id,summary,summaryOverride)",
                "pageToken",
            ],
        },
        Operation {
            name: "list_events",
            phase: Phase::Fetch,
            origin: API,
            path: "/calendar/v3/calendars/{resource}/events",
            query: &[
                "singleEvents=true",
                "orderBy=startTime",
                "timeZone=UTC",
                "fields=nextPageToken,items(status,summary,start(date,dateTime),end(date,dateTime),attendees(self,responseStatus),location,description,htmlLink,hangoutLink,conferenceData(entryPoints(entryPointType,uri)))",
                "timeMin",
                "timeMax",
                "maxResults",
                "pageToken",
            ],
        },
    ];
    d
}

fn schedule(start: EventTime, end: EventTime) -> Result<Schedule> {
    match (start.date, end.date, start.date_time, end.date_time) {
        (Some(a), Some(b), None, None) if a.len() == 10 && b.len() == 10 => {
            let start: Date = a.parse().map_err(|_| Error::Invalid)?;
            let end: Date = b.parse().map_err(|_| Error::Invalid)?;
            // Google's end date is exclusive. Keep floating dates out of UTC conversion.
            if start < end {
                return Ok(Schedule::AllDay(
                    start,
                    end.yesterday().map_err(|_| Error::Invalid)?,
                ));
            }
            if start == end {
                return Ok(Schedule::AllDay(start, start));
            }
        }
        (None, None, Some(a), Some(b)) => {
            let start: Timestamp = a.parse().map_err(|_| Error::Invalid)?;
            let end: Timestamp = b.parse().map_err(|_| Error::Invalid)?;
            if start <= end {
                return Ok(Schedule::Timed(start, end));
            }
        }
        _ => {}
    }
    tracing::warn!(
        connector = "google.calendar",
        reason = "invalid_event_schedule"
    );
    Err(Error::Invalid)
}

fn list<T: serde::de::DeserializeOwned>(
    client: &mut dyn Client,
    operation: &str,
    args: &[(&str, &str)],
    cursor: Option<&str>,
) -> Result<List<T>> {
    client.check()?;
    let mut params = args.to_vec();
    if let Some(token) = cursor {
        params.push(("pageToken", token));
    }
    let data = client.get(operation, &params)?;
    client.check()?;
    let page: List<T> = serde_json::from_value(data).map_err(|_| {
        tracing::warn!(
            connector = "google.calendar",
            operation,
            reason = "page_deserialize_failed"
        );
        Error::Invalid
    })?;
    if let Some(token) = page.next_page_token.as_deref()
        && (token.is_empty()
            || token.len() > 8192
            || token.contains("://")
            || token.chars().any(char::is_control)
            || Some(token) == cursor)
    {
        return Err(Error::Invalid);
    }
    Ok(page)
}

pub(crate) fn discover_calendars(
    client: &mut dyn Client,
    cursor: Option<&str>,
    mut writable: impl FnMut(&str, &str),
) -> Result<Page<Resource>> {
    let page = list::<Calendar>(client, "list_calendars", &[], cursor)?;
    let mut items = Vec::new();
    for calendar in page.items {
        client.check()?;
        let label = calendar
            .summary_override
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(calendar.summary);
        let id = calendar.id;
        if matches!(id.trim(), "" | "." | "..")
            || id.contains(['/', '\\', '%'])
            || id.chars().any(char::is_control)
            || label.trim().is_empty()
        {
            return Err(Error::Invalid);
        }
        if matches!(calendar.access_role.as_deref(), Some("owner" | "writer")) {
            writable(&id, &label);
        }
        items.push(Resource { id, label });
    }
    Ok(Page {
        items,
        next: page.next_page_token,
    })
}

impl Connector for GoogleCalendar {
    type Record = Appointment;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.calendar",
            version: 1,
            provider: "google",
            title: "Google Calendar",
            permission: "Google grants read access to your calendar list and events on all calendars. The launcher searches seven days of events and shows meeting links from selected calendars only.",
            scopes: &[
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events.readonly",
            ],
            links: &[],
            operations: &[
                Operation {
                    name: "list_calendars",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/calendar/v3/users/me/calendarList",
                    query: &[
                        "minAccessRole=reader",
                        "fields=nextPageToken,items(id,summary,summaryOverride,accessRole)",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "list_events",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/calendar/v3/calendars/{resource}/events",
                    query: &[
                        "singleEvents=true",
                        "orderBy=startTime",
                        "timeZone=UTC",
                        "fields=nextPageToken,items(status,summary,start(date,dateTime),end(date,dateTime))",
                        "timeMin",
                        "timeMax",
                        "maxResults",
                        "pageToken",
                    ],
                },
            ],
        }
    }

    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        discover_calendars(client, cursor, |_, _| {})
    }

    fn fetch(
        &self,
        client: &mut dyn Client,
        _resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Appointment>> {
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: Vec::new(),
                next: None,
            });
        }
        // The broker samples now per page. Pin the original query window in
        // our in-memory cursor and send only Google's opaque token back.
        let (now, token) = match cursor {
            None => (bounds.now, None),
            Some(value) => {
                let (anchor, token) = value.split_once(':').ok_or(Error::Invalid)?;
                (
                    anchor.parse::<i64>().map_err(|_| Error::Invalid)?,
                    Some(token),
                )
            }
        };
        let min = Timestamp::from_second(now).map_err(|_| Error::Invalid)?;
        let max = Timestamp::from_second(now.checked_add(WEEK).ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        let page = list::<Event>(
            client,
            "list_events",
            &[
                ("timeMin", &min.to_string()),
                ("timeMax", &max.to_string()),
                ("maxResults", &limit.to_string()),
            ],
            token,
        )?;
        let mut items = Vec::new();
        for event in page.items {
            client.check()?;
            match event.status.as_str() {
                "cancelled" => continue,
                "confirmed" | "tentative" => {}
                _ => {
                    tracing::warn!(
                        connector = "google.calendar",
                        reason = "unexpected_event_status"
                    );
                    return Err(Error::Invalid);
                }
            }
            let schedule = schedule(
                event.start.ok_or_else(|| {
                    tracing::warn!(
                        connector = "google.calendar",
                        reason = "missing_event_start"
                    );
                    Error::Invalid
                })?,
                event.end.ok_or_else(|| {
                    tracing::warn!(connector = "google.calendar", reason = "missing_event_end");
                    Error::Invalid
                })?,
            )?;
            if let Schedule::Timed(start, end) = &schedule
                && (*end <= min || *start >= max)
            {
                continue;
            }
            let title = event
                .summary
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Untitled event".into());
            if event
                .attendees
                .iter()
                .any(|a| a.me == Some(true) && a.response.as_deref() == Some("declined"))
            {
                continue;
            }
            let video = event
                .hangout_link
                .into_iter()
                .chain(
                    event
                        .conference_data
                        .into_iter()
                        .flat_map(|c| c.entries)
                        .filter(|e| e.kind == "video")
                        .filter_map(|e| e.uri),
                )
                .collect();
            items.push(Appointment {
                title,
                schedule,
                html_link: event.html_link,
                video,
                location: event.location.unwrap_or_default(),
                description: event.description.unwrap_or_default(),
            });
            if items.len() == limit {
                break;
            }
        }
        Ok(Page {
            items,
            next: page.next_page_token.map(|token| format!("{now}:{token}")),
        })
    }

    fn present(&self, record: &Appointment) -> Display {
        let detail = match record.schedule {
            Schedule::AllDay(a, b) if a == b => format!("{a} · All day"),
            Schedule::AllDay(a, b) => format!("{a} – {b} · All day"),
            Schedule::Timed(a, b) => {
                let zone = TimeZone::system();
                let start = a.to_zoned(zone.clone());
                let end = b.to_zoned(zone);
                format!(
                    "{} – {}",
                    start.strftime("%Y-%m-%d %H:%M %Z"),
                    end.strftime("%Y-%m-%d %H:%M %Z")
                )
            }
        };
        Display {
            title: record.title.clone(),
            detail,
        }
    }

    fn act(&self, _: &Appointment) -> Action {
        // A selected calendar can be shared. Its ID cannot identify the browser account.
        Action::None
    }
}
