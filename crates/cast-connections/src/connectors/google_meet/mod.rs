use crate::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, de::DeserializeOwned};

#[cfg(test)]
mod tests;

const API: &str = "https://www.googleapis.com";
const PREFIX: &str = "https://meet.google.com/";

struct GoogleMeet;

pub fn connector() -> impl Connector {
    GoogleMeet
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    items: Vec<T>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Calendar {
    id: String,
    summary: String,
    summary_override: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    status: String,
    summary: Option<String>,
    start: Option<When>,
    end: Option<When>,
    hangout_link: Option<String>,
    conference_data: Option<Conference>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct When {
    date: Option<String>,
    date_time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conference {
    entry_points: Option<Vec<Entry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    entry_point_type: String,
    uri: String,
}

struct Meeting {
    title: String,
    start: String,
    code: String,
}

// Match the original bytes, before any URL normalization or decoding.
fn code(link: &str) -> Option<&str> {
    let value = link.strip_prefix(PREFIX)?;
    (value.len() == 12
        && value.bytes().enumerate().all(|(i, b)| match i {
            3 | 8 => b == b'-',
            _ => b.is_ascii_lowercase(),
        }))
    .then_some(value)
}

impl Event {
    fn meeting_code(&self) -> Option<&str> {
        let mut links = self.hangout_link.iter().chain(
            self.conference_data
                .iter()
                .filter_map(|c| c.entry_points.as_ref())
                .flatten()
                .filter(|e| e.entry_point_type == "video")
                .map(|e| &e.uri),
        );
        let first = links.next()?;
        links.all(|url| url == first).then_some(())?;
        code(first)
    }

    fn meeting(self, min: Timestamp, max: Timestamp) -> Result<Option<Meeting>> {
        match self.status.as_str() {
            "cancelled" => return Ok(None),
            "confirmed" | "tentative" => {}
            _ => return Err(Error::Invalid),
        }
        let Some(code) = self.meeting_code().map(str::to_owned) else {
            return Ok(None);
        };
        let a = self.start.ok_or(Error::Invalid)?;
        let b = self.end.ok_or(Error::Invalid)?;
        let start = match (a.date_time, b.date_time, a.date, b.date) {
            (Some(a), Some(b), None, None) => {
                let a: Timestamp = a.parse().map_err(|_| Error::Invalid)?;
                let b: Timestamp = b.parse().map_err(|_| Error::Invalid)?;
                if a >= b {
                    return Err(Error::Invalid);
                }
                if b <= min || a >= max {
                    return Ok(None);
                }
                a.to_zoned(TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M %Z")
                    .to_string()
            }
            // Calendar filters floating all-day dates in the calendar's zone.
            (None, None, Some(a), Some(b)) if a.len() == 10 && b.len() == 10 => {
                let a: Date = a.parse().map_err(|_| Error::Invalid)?;
                let b: Date = b.parse().map_err(|_| Error::Invalid)?;
                if a >= b {
                    return Err(Error::Invalid);
                }
                format!("{a} · All day")
            }
            _ => return Err(Error::Invalid),
        };
        Ok(Some(Meeting {
            title: self
                .summary
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Google Meet".into()),
            start,
            code,
        }))
    }
}

fn list<T: DeserializeOwned>(
    c: &mut dyn Client,
    name: &str,
    args: &[(&str, &str)],
    cursor: Option<&str>,
) -> Result<List<T>> {
    let invalid = |s: &str| {
        s.trim().is_empty()
            || s.len() > 8192
            || s.contains("://")
            || s.chars().any(char::is_control)
    };
    c.check()?;
    let mut params = args.to_vec();
    if let Some(token) = cursor {
        if invalid(token) {
            return Err(Error::Invalid);
        }
        params.push(("pageToken", token));
    }
    let data = c.get(name, &params)?;
    c.check()?;
    let page: List<T> = serde_json::from_value(data).map_err(|_| Error::Invalid)?;
    if let Some(token) = page.next_page_token.as_deref()
        && (invalid(token) || Some(token) == cursor)
    {
        return Err(Error::Invalid);
    }
    Ok(page)
}

impl Connector for GoogleMeet {
    type Record = Meeting;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.meet",
            version: 1,
            provider: "google",
            title: "Google Meet via Calendar",
            permission: "Google allows reading your calendar list and events on all calendars. Find Meet links in seven days of selected events. Check your browser account before joining.",
            scopes: &[
                "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
                "https://www.googleapis.com/auth/calendar.events.readonly",
            ],
            links: &["https://meet.google.com"],
            operations: &[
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
                        "fields=nextPageToken,items(status,summary,start(date,dateTime),end(date,dateTime),hangoutLink,conferenceData(entryPoints(entryPointType,uri)))",
                        "timeMin",
                        "timeMax",
                        "maxResults",
                        "pageToken",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = list::<Calendar>(c, "list_calendars", &[], cursor)?;
        let mut items = Vec::new();
        for calendar in page.items {
            c.check()?;
            let id = calendar.id;
            let label = calendar
                .summary_override
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(calendar.summary);
            if matches!(id.trim(), "" | "." | "..")
                || id.contains(['/', '\\', '%'])
                || id.chars().any(char::is_control)
                || label.trim().is_empty()
            {
                return Err(Error::Invalid);
            }
            items.push(Resource { id, label });
        }
        Ok(Page {
            items,
            next: page.next_page_token,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        _resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Meeting>> {
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        // Keep the seven-day query stable while paging; only forward Google's token.
        let (now, token) = match cursor {
            None => (bounds.now, None),
            Some(s) => {
                let (anchor, token) = s.split_once(':').ok_or(Error::Invalid)?;
                (
                    anchor.parse::<i64>().map_err(|_| Error::Invalid)?,
                    Some(token),
                )
            }
        };
        let end = now.checked_add(7 * 86400).ok_or(Error::Invalid)?;
        let min = Timestamp::from_second(now).map_err(|_| Error::Invalid)?;
        let max = Timestamp::from_second(end).map_err(|_| Error::Invalid)?;
        let page = list::<Event>(
            c,
            "list_events",
            &[
                ("timeMin", &min.to_string()),
                ("timeMax", &max.to_string()),
                ("maxResults", &limit.to_string()),
            ],
            token,
        )?;
        let mut items = Vec::new();
        for event in page.items.into_iter().take(limit) {
            c.check()?;
            if let Some(meeting) = event.meeting(min, max)? {
                items.push(meeting);
            }
        }
        Ok(Page {
            items,
            next: page.next_page_token.map(|s| format!("{now}:{s}")),
        })
    }

    fn present(&self, r: &Meeting) -> Display {
        Display {
            title: r.title.clone(),
            detail: format!("{} · Open in Google Meet", r.start),
        }
    }

    fn act(&self, r: &Meeting) -> Action {
        Action::Open(format!("{PREFIX}{}", r.code))
    }
}
