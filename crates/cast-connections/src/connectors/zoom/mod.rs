//! Scheduled meetings hosted by the current Zoom user.
use crate::*;
use jiff::{Timestamp, tz::TimeZone};

#[cfg(test)]
mod tests;

struct Zoom;

pub fn connector() -> impl Connector {
    Zoom
}

struct Meeting {
    topic: String,
    start: Timestamp,
    join: Option<String>,
}

const API: &str = "https://api.zoom.us";
const LINKS: &[&str] = &[
    "https://zoom.us",
    "https://us02web.zoom.us",
    "https://us04web.zoom.us",
    "https://us05web.zoom.us",
    "https://us06web.zoom.us",
];

// Compare the raw URL, not a normalized path. Only the participant passcode
// may follow the exact meeting number; never forward host or redirect tokens.
fn join_url(raw: &str, id: u64) -> Option<String> {
    let (base, query) = raw.split_once('?').unwrap_or((raw, ""));
    if !LINKS
        .iter()
        .any(|origin| base == format!("{origin}/j/{id}"))
    {
        return None;
    }
    if base != raw {
        let pwd = query.strip_prefix("pwd=")?;
        if pwd.is_empty()
            || pwd.len() > 256
            || !pwd
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        {
            return None;
        }
    }
    Some(raw.to_owned())
}

impl Connector for Zoom {
    type Record = Meeting;

    fn definition(&self) -> Definition {
        Definition {
            id: "zoom.meetings",
            version: 1,
            provider: "zoom",
            title: "Zoom Meetings",
            permission: "Read your Zoom profile and scheduled meeting list, including agendas and join links. Show only meetings you host in the next seven days.",
            scopes: &["user:read:user", "meeting:read:list_meetings"],
            links: LINKS,
            operations: &[
                Operation {
                    name: "profile",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/v2/users/me",
                    query: &[],
                },
                Operation {
                    name: "host",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/v2/users/{resource}",
                    query: &[],
                },
                Operation {
                    name: "meetings",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/v2/users/{resource}/meetings",
                    query: &["type=upcoming", "page_size", "next_page_token"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        c.check()?;
        let profile = c.get("profile", &[])?;
        host_id(&profile)?;
        Ok(Page {
            items: vec![Resource {
                // Zoom requires this literal alias for user-level OAuth.
                id: "me".into(),
                label: "Meetings I host".into(),
            }],
            next: None,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Meeting>> {
        if resource != "me" {
            return Err(Error::Denied);
        }
        c.check()?;
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let end = bounds.now.checked_add(7 * 86400).ok_or(Error::Invalid)?;
        let size = limit.to_string();
        let mut args = vec![("page_size", size.as_str())];
        if let Some(token) = cursor {
            args.push(("next_page_token", checked_token(token)?));
        }
        // The alias carries no subject ID. Resolve it under the current grant,
        // never from a previous account's discovery response or a page token.
        let profile = c.get("host", &[])?;
        let host = host_id(&profile)?;
        c.check()?;
        let data = c.get("meetings", &args)?;
        c.check()?;
        let next = match data.get("next_page_token") {
            None => None,
            Some(value) => match value.as_str().ok_or(Error::Invalid)? {
                "" => None,
                token if Some(token) == cursor => return Err(Error::Invalid),
                token => Some(checked_token(token)?.to_owned()),
            },
        };
        let mut items = Vec::new();
        for row in data["meetings"]
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .take(limit)
        {
            c.check()?;
            if row["host_id"].as_str() != Some(host) {
                return Err(Error::Denied);
            }
            // No-fixed-time recurring meetings do not have a scheduled start.
            if row["type"] == 3 {
                continue;
            }
            let start: Timestamp = row["start_time"]
                .as_str()
                .ok_or(Error::Invalid)?
                .parse()
                .map_err(|_| Error::Invalid)?;
            if !(bounds.now..end).contains(&start.as_second()) {
                continue;
            }
            let id = row["id"]
                .as_u64()
                .filter(|id| (100_000_000..=99_999_999_999).contains(id))
                .ok_or(Error::Invalid)?;
            let topic = row["topic"].as_str().ok_or(Error::Invalid)?.trim();
            items.push(Meeting {
                topic: if topic.is_empty() {
                    "Zoom meeting"
                } else {
                    topic
                }
                .to_owned(),
                start,
                join: row["join_url"].as_str().and_then(|url| join_url(url, id)),
            });
        }
        Ok(Page { items, next })
    }

    fn present(&self, record: &Meeting) -> Display {
        let start = record.start.to_zoned(TimeZone::system());
        Display {
            title: record.topic.clone(),
            detail: start.strftime("%Y-%m-%d %H:%M %Z").to_string(),
        }
    }

    fn act(&self, record: &Meeting) -> Action {
        record.join.clone().map_or(Action::None, Action::Open)
    }
}

fn host_id(profile: &serde_json::Value) -> Result<&str> {
    profile["id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or(Error::Invalid)
}

fn checked_token(token: &str) -> Result<&str> {
    if token.is_empty() || token.len() > 2048 || token.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(token)
}
