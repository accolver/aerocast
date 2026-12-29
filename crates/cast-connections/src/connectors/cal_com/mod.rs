use crate::*;
use serde_json::Value;

struct CalCom;

pub fn connector() -> impl Connector {
    CalCom
}

struct BookingLink {
    title: String,
    url: String,
}

fn segment(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && !matches!(
            value,
            "auth"
                | "login"
                | "logout"
                | "redirect"
                | "oauth"
                | "oauth2"
                | "api"
                | "team"
                | "settings"
                | "booking"
                | "reschedule"
                | "cancel"
                | "router"
                | "apps"
        )
}

fn data(response: &Value) -> Result<&Value> {
    if response["status"] != "success" {
        return Err(Error::Invalid);
    }
    response.get("data").ok_or(Error::Invalid)
}

fn booking_link(event: &Value, username: &str) -> Result<Option<BookingLink>> {
    if event["hidden"].as_bool().ok_or(Error::Invalid)? || !event["teamId"].is_null() {
        return Ok(None);
    }
    let owner = event["ownerId"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or(Error::Invalid)?;
    let [user] = event["users"].as_array().ok_or(Error::Invalid)?.as_slice() else {
        return Err(Error::Denied);
    };
    if user["id"] != owner || user["username"] != username {
        return Err(Error::Denied);
    }
    let slug = event["slug"]
        .as_str()
        .filter(|s| segment(s))
        .ok_or(Error::Invalid)?;
    let url = format!("https://cal.com/{username}/{slug}");
    if event["bookingUrl"].as_str() != Some(url.as_str()) {
        return Err(Error::Denied);
    }
    let title = event["title"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() <= 512 && !t.contains(char::is_control))
        .ok_or(Error::Invalid)?;
    Ok(Some(BookingLink {
        title: title.into(),
        url,
    }))
}

impl Connector for CalCom {
    type Record = BookingLink;

    fn definition(&self) -> Definition {
        Definition {
            id: "cal_com.booking_links",
            version: 1,
            provider: "cal_com",
            title: "Cal.com personal booking links",
            permission: "Read your profile and event types, including hidden types, private links and webhook settings. Show only visible personal booking links.",
            scopes: &["EVENT_TYPE_READ"],
            links: &["https://cal.com"],
            operations: &[
                Operation {
                    name: "profile",
                    phase: Phase::Discover,
                    origin: "https://api.cal.com",
                    path: "/v2/me",
                    query: &[],
                },
                Operation {
                    name: "event_types",
                    phase: Phase::Fetch,
                    origin: "https://api.cal.com",
                    path: "/v2/event-types",
                    query: &["username={resource}"],
                },
            ],
        }
    }

    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        client.check()?;
        let response = client.get("profile", &[])?;
        client.check()?;
        let profile = data(&response)?;
        if !profile["organizationId"].is_null() || !profile["organization"].is_null() {
            return Err(Error::Unsupported);
        }
        profile["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or(Error::Invalid)?;
        let username = profile["username"]
            .as_str()
            .filter(|s| segment(s))
            .ok_or(Error::Invalid)?;
        Ok(Page {
            items: vec![Resource {
                id: username.into(),
                label: format!("Personal links · @{username}"),
            }],
            next: None,
        })
    }

    fn fetch(
        &self,
        client: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<BookingLink>> {
        if cursor.is_some() || !segment(resource) {
            return Err(Error::Invalid);
        }
        client.check()?;
        let mut items = Vec::new();
        let limit = bounds.remaining.min(50);
        if limit > 0 {
            // The broker supplies the selected username and must bind it to /me.
            let response = client.get("event_types", &[])?;
            client.check()?;
            for event in data(&response)?.as_array().ok_or(Error::Invalid)? {
                client.check()?;
                if let Some(link) = booking_link(event, resource)? {
                    items.push(link);
                    if items.len() == limit {
                        break;
                    }
                }
            }
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, record: &BookingLink) -> Display {
        Display {
            title: record.title.clone(),
            detail: record.url.clone(),
        }
    }

    fn act(&self, record: &BookingLink) -> Action {
        Action::Open(record.url.clone())
    }
}

#[cfg(test)]
mod tests;
