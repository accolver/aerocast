//! Fastmail primary-account mail. Requires the broker's JMAP dispatch described
//! in README.md; ordinary HTTP GET cannot execute a JMAP method.
use crate::*;
use serde::Deserialize;
use serde_json::{Value, json};

const CORE: &str = "urn:ietf:params:jmap:core";
const MAIL: &str = "urn:ietf:params:jmap:mail";
const ORIGIN: &str = "https://api.fastmail.com";
const API: &str = "/jmap/api/";

struct Fastmail;

pub fn connector() -> impl Connector {
    Fastmail
}

fn valid_id(id: &str) -> bool {
    (1..=255).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// The broker must supply the verified account and saved mailbox, never take
// either from adapter parameters. No caller-supplied JMAP methods or fields.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn jmap_request(
    account: &str,
    mailbox: Option<&str>,
    operation: &str,
    params: &[(&str, &str)],
) -> Result<Value> {
    if !valid_id(account) {
        return Err(Error::Invalid);
    }
    let (kind, filter, sort, properties) = match (operation, mailbox) {
        ("mailboxes", None) => ("Mailbox", json!({}), json!([]), json!(["id", "name"])),
        ("headers", Some(id)) if valid_id(id) => (
            "Email",
            json!({"inMailbox": id}),
            json!([{"property": "receivedAt", "isAscending": false}]),
            json!(["id", "subject", "from"]),
        ),
        _ => return Err(Error::Denied),
    };
    let [("position", position), ("limit", limit)] = params else {
        return Err(Error::Invalid);
    };
    let position = position.parse::<usize>().map_err(|_| Error::Invalid)?;
    let limit = limit.parse::<usize>().map_err(|_| Error::Invalid)?;
    if !(1..=50).contains(&limit)
        || position > 500 - limit
        || (mailbox.is_some() && position > 50 - limit)
    {
        return Err(Error::Invalid);
    }
    let query = format!("{kind}/query");
    Ok(json!({
        "using": [CORE, MAIL],
        "methodCalls": [
            [query, {"accountId": account, "filter": filter, "sort": sort,
                     "position": position, "limit": limit}, "q"],
            [format!("{kind}/get"), {"accountId": account, "properties": properties,
                "#ids": {"resultOf": "q", "name": query, "path": "/ids"}}, "g"]
        ]
    }))
}

#[derive(Deserialize)]
struct Folder {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Sender {
    name: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    subject: Option<String>,
    from: Option<Vec<Sender>>,
}

fn response<'a>(call: &'a Value, method: &str, tag: &str, account: &str) -> Result<&'a Value> {
    if call[2] != tag {
        return Err(Error::Invalid);
    }
    if call[0] == "error" {
        return Err(match call[1]["type"].as_str() {
            Some("accountNotFound" | "accountReadOnly" | "forbidden") => Error::Denied,
            Some("rateLimit" | "requestTooLarge") => Error::Limited,
            Some("serverUnavailable") => Error::Offline,
            _ => Error::Invalid,
        });
    }
    if call[0] != method || call[1]["accountId"] != account {
        return Err(Error::Invalid);
    }
    Ok(&call[1])
}

fn page<T: serde::de::DeserializeOwned>(
    c: &mut dyn Client,
    mailbox: Option<&str>,
    remaining: usize,
    cursor: Option<&str>,
) -> Result<Page<T>> {
    c.check()?;
    let (session_op, op, kind, cap) = if let Some(id) = mailbox {
        if !valid_id(id) {
            return Err(Error::Invalid);
        }
        ("mail_session", "headers", "Email", 50)
    } else {
        ("folder_session", "mailboxes", "Mailbox", 500)
    };
    let position = cursor
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| Error::Invalid)?;
    if position >= cap {
        return Err(Error::Invalid);
    }
    if remaining == 0 {
        return Ok(Page {
            items: vec![],
            next: None,
        });
    }
    let session = c.get(session_op, &[])?;
    let account = session["primaryAccounts"][MAIL]
        .as_str()
        .filter(|v| valid_id(v))
        .ok_or(Error::Denied)?;
    let core = &session["capabilities"][CORE];
    if session["apiUrl"] != format!("{ORIGIN}{API}")
        || !session["accounts"][account]["accountCapabilities"][MAIL].is_object()
        || core["maxCallsInRequest"].as_u64().unwrap_or(0) < 2
    {
        return Err(Error::Denied);
    }
    let max = core["maxObjectsInGet"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(Error::Invalid)?;
    let limit = remaining.min(cap - position).min(max.min(50) as usize);
    c.check()?;
    let data = c.get(
        op,
        &[
            ("position", &position.to_string()),
            ("limit", &limit.to_string()),
        ],
    )?;
    c.check()?;
    let calls = data["methodResponses"].as_array().ok_or(Error::Invalid)?;
    let [q, g] = calls.as_slice() else {
        return Err(Error::Invalid);
    };
    let query = response(q, &format!("{kind}/query"), "q", account)?;
    let get = response(g, &format!("{kind}/get"), "g", account)?;
    let ids = query["ids"].as_array().ok_or(Error::Invalid)?;
    let list = get["list"].as_array().ok_or(Error::Invalid)?;
    if query["position"] != position || ids.len() > limit || ids.len() != list.len() {
        return Err(Error::Invalid);
    }
    // /get need not follow query order. Fail closed on missing or foreign IDs.
    let mut records = std::collections::BTreeMap::new();
    for row in list {
        let id = row["id"]
            .as_str()
            .filter(|v| valid_id(v))
            .ok_or(Error::Invalid)?;
        records.insert(id, row);
    }
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let row = records
            .remove(id.as_str().ok_or(Error::Invalid)?)
            .ok_or(Error::Invalid)?;
        items.push(serde_json::from_value(row.clone()).map_err(|_| Error::Invalid)?);
    }
    let end = position + ids.len();
    let next = (ids.len() == limit
        && limit < remaining
        && end < cap
        && query["total"]
            .as_u64()
            .is_none_or(|total| total > end as u64))
    .then(|| end.to_string());
    Ok(Page { items, next })
}

impl Connector for Fastmail {
    type Record = Header;

    fn definition(&self) -> Definition {
        Definition {
            id: "fastmail.mail",
            version: 1,
            provider: "fastmail",
            title: "Fastmail",
            permission: "Fastmail grants read and manage access to all mail, including bodies. AeroCast only lists mailboxes and reads recent senders and subjects in selected mailboxes.",
            scopes: &[CORE, MAIL],
            links: &[],
            operations: &[
                Operation {
                    name: "folder_session",
                    phase: Phase::Discover,
                    origin: ORIGIN,
                    path: "/jmap/session",
                    query: &[],
                },
                Operation {
                    name: "mailboxes",
                    phase: Phase::Discover,
                    origin: ORIGIN,
                    path: API,
                    query: &[],
                },
                Operation {
                    name: "mail_session",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: "/jmap/session",
                    query: &[],
                },
                Operation {
                    name: "headers",
                    phase: Phase::Fetch,
                    origin: ORIGIN,
                    path: API,
                    query: &[],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let folders = page::<Folder>(c, None, 500, cursor)?;
        let items = folders
            .items
            .into_iter()
            .map(|folder| {
                if folder.name.trim().is_empty() {
                    return Err(Error::Invalid);
                }
                Ok(Resource {
                    id: folder.id,
                    label: folder.name,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Page {
            items,
            next: folders.next,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Header>> {
        page(c, Some(resource), bounds.remaining, cursor)
    }

    fn present(&self, header: &Header) -> Display {
        let sender = header.from.as_deref().and_then(|s| s.first());
        let name = sender.and_then(|s| s.name.as_deref()).unwrap_or("").trim();
        let email = sender.and_then(|s| s.email.as_deref()).unwrap_or("").trim();
        let detail = match (name, email) {
            ("", "") => "Unknown sender".into(),
            ("", email) => email.into(),
            (name, "") => name.into(),
            _ => format!("{name} <{email}>"),
        };
        Display {
            title: header
                .subject
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("(No subject)")
                .into(),
            detail,
        }
    }

    fn act(&self, _: &Header) -> Action {
        Action::None
    }
}

#[cfg(test)]
mod tests;
