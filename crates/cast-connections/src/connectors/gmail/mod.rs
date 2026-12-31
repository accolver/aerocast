use crate::*;
use serde::Deserialize;

const API: &str = "https://gmail.googleapis.com";

struct Gmail;

pub fn connector() -> impl Connector {
    Gmail
}

#[derive(Deserialize)]
struct Labels {
    #[serde(default)]
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Label {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Messages {
    #[serde(default)]
    messages: Vec<MessageId>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct MessageId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    id: String,
    label_ids: Vec<String>,
    internal_date: String,
    payload: Payload,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(default)]
    headers: Vec<Header>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

impl Payload {
    fn header(&self, name: &str, fallback: &str) -> String {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
            .to_owned()
    }
}

struct Envelope {
    subject: String,
    sender: String,
    unread: bool,
    received: jiff::Timestamp,
}

fn decode<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T> {
    if !value.is_object() {
        return Err(Error::Invalid);
    }
    serde_json::from_value(value).map_err(|_| Error::Invalid)
}

impl Connector for Gmail {
    type Record = Envelope;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.gmail",
            version: 1,
            provider: "google",
            title: "Gmail",
            permission: "Google grants read access to labels and message metadata across your mailbox, including headers. AeroCast shows up to 50 messages per selected label. No bodies, attachments or changes.",
            scopes: &["https://www.googleapis.com/auth/gmail.metadata"],
            links: &["https://mail.google.com"],
            operations: &[
                Operation {
                    name: "labels",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/gmail/v1/users/me/labels",
                    query: &["fields=labels(id,name)"],
                },
                Operation {
                    name: "messages",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/gmail/v1/users/me/messages",
                    query: &[
                        "labelIds={resource}",
                        "fields=messages(id),nextPageToken",
                        "maxResults",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "metadata",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/gmail/v1/users/me/messages/{message}",
                    query: &[
                        "format=metadata",
                        "fields=id,threadId,labelIds,internalDate,payload(headers)",
                        "metadataHeaders=From",
                        "metadataHeaders=Subject",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        c.check()?;
        let data: Labels = decode(c.get("labels", &[])?)?;
        let mut items = Vec::new();
        for label in data.labels {
            if label.id.trim().is_empty() || label.name.trim().is_empty() {
                return Err(Error::Invalid);
            }
            items.push(Resource {
                id: label.id,
                label: label.name,
            });
        }
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Envelope>> {
        c.check()?;
        let limit = bounds.remaining.min(50);
        let mut items = Vec::new();
        if limit == 0 {
            return Ok(Page { items, next: None });
        }
        let count = limit.to_string();
        let mut params = vec![("maxResults", count.as_str())];
        if let Some(token) = cursor {
            params.push(("pageToken", token));
        }
        let page: Messages = decode(c.get("messages", &params)?)?;
        for message in page.messages.into_iter().take(limit) {
            c.check()?;
            if message.id.is_empty() || !message.id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(Error::Invalid);
            }
            let data: Metadata = decode(c.get("metadata", &[("message", &message.id)])?)?;
            // A label can change between listing the IDs and reading the headers.
            if data.id != message.id || !data.label_ids.iter().any(|id| id == resource) {
                return Err(Error::Invalid);
            }
            let millis = data.internal_date.parse().map_err(|_| Error::Invalid)?;
            items.push(Envelope {
                subject: data.payload.header("Subject", "(No subject)"),
                sender: data.payload.header("From", "Unknown sender"),
                unread: data.label_ids.iter().any(|id| id == "UNREAD"),
                received: jiff::Timestamp::from_millisecond(millis).map_err(|_| Error::Invalid)?,
            });
        }
        c.check()?;
        items.sort_by_key(|m| std::cmp::Reverse(m.received));
        Ok(Page {
            items,
            next: page.next_page_token.filter(|s| !s.is_empty()),
        })
    }

    fn present(&self, record: &Envelope) -> Display {
        let state = if record.unread { "Unread" } else { "Read" };
        let local = record.received.to_zoned(jiff::tz::TimeZone::system());
        Display {
            title: record.subject.clone(),
            detail: format!(
                "{state} · {} · {}",
                local.strftime("%Y-%m-%d %H:%M"),
                record.sender
            ),
        }
    }

    fn copy_field(&self, record: &Envelope) -> Option<(&'static str, String)> {
        Some(("Copy sender", record.sender.clone()))
    }

    fn act(&self, _: &Envelope) -> Action {
        // A thread ID alone cannot select the verified account in the browser.
        Action::None
    }
}

#[cfg(test)]
mod tests;
