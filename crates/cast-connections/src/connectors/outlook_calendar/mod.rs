//! Read-only Outlook calendar view for a broker-selected mailbox and calendar.
use crate::*;
use jiff::{Timestamp, tz::TimeZone};
use serde::Deserialize;

const GRAPH: &str = "https://graph.microsoft.com";
const OUTLOOK: &str = "https://outlook.office365.com";
const CALENDARS: Operation = Operation {
    name: "calendars",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/calendars",
    query: &["$select=id,name", "$top=50", "$skip", "$skiptoken"],
};
const EVENTS: Operation = Operation {
    name: "calendar_view",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/me/calendars/{resource}/calendarView",
    query: &[
        "$select=id,subject,start,end,isAllDay,isCancelled,onlineMeeting,location,responseStatus",
        "$orderby=start/dateTime",
        "$top=50",
        "startDateTime",
        "endDateTime",
        "$skip",
        "$skiptoken",
    ],
};

struct Outlook;

pub fn connector() -> impl Connector<Record = Meeting> {
    Outlook
}

#[derive(Deserialize)]
struct Collection<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Calendar {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    online_meeting: Option<OnlineMeeting>,
    location: Option<Location>,
    response_status: Option<Response>,
    id: String,
    subject: Option<String>,
    start: GraphTime,
    end: GraphTime,
    is_all_day: bool,
    is_cancelled: bool,
}

#[derive(Deserialize)]
struct OnlineMeeting {
    #[serde(rename = "joinUrl")]
    join_url: Option<String>,
}
#[derive(Deserialize)]
struct Location {
    #[serde(rename = "displayName")]
    name: Option<String>,
}
#[derive(Deserialize)]
struct Response {
    response: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphTime {
    date_time: String,
    time_zone: String,
}

impl GraphTime {
    fn utc(&self) -> Result<Timestamp> {
        if self.time_zone != "UTC" {
            return Err(Error::Invalid);
        }
        format!("{}Z", self.date_time)
            .parse()
            .map_err(|_| Error::Invalid)
    }
}

pub(crate) struct Meeting {
    end: Timestamp,
    video: Option<String>,
    location: String,
    id: String,
    title: String,
    start: Timestamp,
    all_day: bool,
}

impl Meeting {
    pub(crate) fn occurrence(self) -> Option<Occurrence> {
        let zone = TimeZone::system();
        let id = url::form_urlencoded::byte_serialize(self.id.as_bytes()).collect::<String>();
        Some(Occurrence {
            title: self.title,
            start: self.start.to_zoned(zone.clone()),
            end: self.end.to_zoned(zone),
            all_day: self.all_day,
            video: self.video.into_iter().collect(),
            location: self.location,
            description: String::new(),
            open_url: Some(format!("{OUTLOOK}/calendar/item/{id}")),
            source_app: Some("Outlook Calendar".into()),
        })
    }
}

// Graph REST IDs are opaque. Accept only a single base64-like segment, never a URL.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 1024
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+=".contains(&b))
}

fn continuation(cursor: &str) -> Result<(&str, &str)> {
    let (key, value) = cursor.split_once('=').ok_or(Error::Invalid)?;
    if value.is_empty() || value.len() > 8192 || value.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    match key {
        "$skip" if value.bytes().all(|b| b.is_ascii_digit()) => Ok((key, value)),
        "$skiptoken" if !value.contains("://") => Ok((key, value)),
        _ => Err(Error::Invalid),
    }
}

// Reconstruct only the declared request. Never follow a server-supplied URL.
fn next_cursor(
    link: Option<String>,
    op: Operation,
    resource: &str,
    params: &[(&str, &str)],
) -> Result<Option<String>> {
    let Some(link) = link else { return Ok(None) };
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    let path = op.path.replace("{resource}", resource);
    let encoded = url::form_urlencoded::byte_serialize(resource.as_bytes()).collect::<String>();
    if link.contains('#')
        || link.chars().any(char::is_control)
        || (base != format!("{GRAPH}{path}")
            && base != format!("{GRAPH}{}", op.path.replace("{resource}", &encoded)))
    {
        return Err(Error::Invalid);
    }
    let mut expected: Vec<_> = op.query.iter().filter_map(|s| s.split_once('=')).collect();
    expected.extend_from_slice(params);
    let mut cursor = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if let Some(i) = expected.iter().position(|&(k, v)| key == k && value == v) {
            expected.swap_remove(i);
        } else if cursor.is_none() && matches!(key.as_ref(), "$skip" | "$skiptoken") {
            let token = format!("{key}={value}");
            continuation(&token)?;
            cursor = Some(token);
        } else {
            return Err(Error::Invalid);
        }
    }
    if !expected.is_empty() || cursor.is_none() {
        return Err(Error::Invalid);
    }
    Ok(cursor)
}

fn read_page<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    op: Operation,
    resource: &str,
    params: &[(&str, &str)],
    cursor: Option<&str>,
) -> Result<Page<T>> {
    c.check()?;
    let mut args = params.to_vec();
    if let Some(token) = cursor {
        args.push(continuation(token)?);
    }
    let data = c.get(op.name, &args)?;
    c.check()?;
    let page: Collection<T> = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
    if page.value.len() > 50 {
        return Err(Error::Invalid);
    }
    Ok(Page {
        items: page.value,
        next: next_cursor(page.next, op, resource, params)?,
    })
}

impl Connector for Outlook {
    type Record = Meeting;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.calendar",
            version: 1,
            provider: "microsoft",
            title: "Outlook Calendar",
            permission: "Read basic event details across your calendars. The launcher searches selected calendars and shows meeting links. No mail, event bodies or attachments.",
            scopes: &["Calendars.ReadBasic"],
            links: &[OUTLOOK],
            operations: &[CALENDARS, EVENTS],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = read_page::<Calendar>(c, CALENDARS, "", &[], cursor)?;
        let mut items = Vec::new();
        for calendar in page.items {
            if !valid_id(&calendar.id) || calendar.name.trim().is_empty() {
                return Err(Error::Invalid);
            }
            items.push(Resource {
                id: calendar.id,
                label: calendar.name,
            });
        }
        Ok(Page {
            items,
            next: page.next,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Meeting>> {
        if bounds.remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        if !valid_id(resource) {
            return Err(Error::Invalid);
        }
        // Session samples the clock per page. Keep the initial window stable.
        let (now, token) = match cursor {
            Some(s) => {
                let (seconds, token) = s.split_once(':').ok_or(Error::Invalid)?;
                (
                    seconds.parse::<i64>().map_err(|_| Error::Invalid)?,
                    Some(token),
                )
            }
            None => (bounds.now, None),
        };
        let start = Timestamp::from_second(now).map_err(|_| Error::Invalid)?;
        let end = Timestamp::from_second(now.checked_add(604_800).ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        let page = read_page::<Event>(
            c,
            EVENTS,
            resource,
            &[
                ("startDateTime", &start.to_string()),
                ("endDateTime", &end.to_string()),
            ],
            token,
        )?;
        let mut items = Vec::new();
        for event in page.items {
            if event.is_cancelled
                || event.response_status.and_then(|s| s.response).as_deref() == Some("declined")
            {
                continue;
            }
            let from = event.start.utc()?;
            let until = event.end.utc()?;
            if !valid_id(&event.id) || until < from {
                return Err(Error::Invalid);
            }
            if until <= start || from >= end {
                continue;
            }
            items.push(Meeting {
                end: until,
                video: event.online_meeting.and_then(|m| m.join_url),
                location: event.location.and_then(|l| l.name).unwrap_or_default(),
                id: event.id,
                title: event
                    .subject
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Untitled event".into()),
                start: from,
                all_day: event.is_all_day,
            });
            if items.len() == bounds.remaining {
                return Ok(Page { items, next: None });
            }
        }
        Ok(Page {
            items,
            next: page.next.map(|t| format!("{now}:{t}")),
        })
    }

    fn present(&self, record: &Meeting) -> Display {
        let local = record.start.to_zoned(TimeZone::system());
        let format = if record.all_day {
            "%a %b %d · All day"
        } else {
            "%a %b %d · %H:%M"
        };
        Display {
            title: record.title.clone(),
            detail: local.strftime(format).to_string(),
        }
    }

    fn act(&self, record: &Meeting) -> Action {
        // Only the mailbox-specific item ID from the scoped Graph response.
        let id = url::form_urlencoded::byte_serialize(record.id.as_bytes()).collect::<String>();
        Action::Open(format!("{OUTLOOK}/calendar/item/{id}"))
    }
}

#[cfg(test)]
mod tests;
