use crate::*;
use serde_json::Value;

#[cfg(test)]
mod tests;

const GRAPH: &str = "https://graph.microsoft.com";
const FOLDERS: Operation = Operation {
    name: "folders",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/mailFolders",
    query: &["$select=id,displayName", "$top=50", "$skip", "$skiptoken"],
};
const MESSAGES: Operation = Operation {
    name: "messages",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/me/mailFolders/{resource}/messages",
    query: &[
        "$select=sender,subject,receivedDateTime,isRead",
        "$orderby=receivedDateTime desc",
        "$top",
        "$skip",
        "$skiptoken",
    ],
};

struct OutlookMail;

pub fn connector() -> impl Connector {
    OutlookMail
}

struct Header {
    sender: String,
    subject: String,
    received: jiff::Timestamp,
    read: bool,
}

impl Connector for OutlookMail {
    type Record = Header;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.mail",
            version: 1,
            provider: "microsoft",
            title: "Outlook Mail",
            permission: "Read basic mail properties across your mailbox, excluding bodies, previews, attachments and extended properties. Only show headers from selected folders.",
            scopes: &["Mail.ReadBasic"],
            links: &[],
            operations: &[FOLDERS, MESSAGES],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        page(c, FOLDERS, "", 50, cursor, |folder| {
            Ok(Resource {
                id: folder_id(folder["id"].as_str().ok_or(Error::Invalid)?)?.into(),
                label: text(&folder["displayName"]).ok_or(Error::Invalid)?,
            })
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Header>> {
        let limit = bounds.remaining.min(50);
        page(c, MESSAGES, folder_id(resource)?, limit, cursor, header)
    }

    fn present(&self, r: &Header) -> Display {
        let state = if r.read { "Read" } else { "Unread" };
        Display {
            title: r.subject.clone(),
            detail: format!(
                "{state} · {} · {}",
                r.received.strftime("%Y-%m-%d %H:%M UTC"),
                r.sender
            ),
        }
    }

    fn copy_field(&self, record: &Header) -> Option<(&'static str, String)> {
        Some(("Copy sender", record.sender.clone()))
    }

    fn act(&self, _: &Header) -> Action {
        // Graph webLink does not bind the browser session to this account.
        Action::None
    }
}

fn folder_id(id: &str) -> Result<&str> {
    if id.is_empty()
        || id.len() > 1024
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+=".contains(&b))
    {
        return Err(Error::Invalid);
    }
    Ok(id)
}

fn text(value: &Value) -> Option<String> {
    let s = value
        .as_str()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!s.is_empty()).then_some(s)
}

fn header(message: &Value) -> Result<Header> {
    let email = &message["sender"]["emailAddress"];
    let sender = match (text(&email["name"]), text(&email["address"])) {
        (Some(name), Some(address)) if name != address => format!("{name} <{address}>"),
        (Some(name), _) => name,
        (_, Some(address)) => address,
        _ if message["sender"].is_null() => "Unknown sender".into(),
        _ => return Err(Error::Invalid),
    };
    let subject = message.get("subject").ok_or(Error::Invalid)?;
    if !subject.is_null() && !subject.is_string() {
        return Err(Error::Invalid);
    }
    Ok(Header {
        sender,
        subject: text(subject).unwrap_or_else(|| "(No subject)".into()),
        received: message["receivedDateTime"]
            .as_str()
            .ok_or(Error::Invalid)?
            .parse()
            .map_err(|_| Error::Invalid)?,
        read: message["isRead"].as_bool().ok_or(Error::Invalid)?,
    })
}

fn page<T>(
    c: &mut dyn Client,
    op: Operation,
    folder: &str,
    limit: usize,
    cursor: Option<&str>,
    parse: impl Fn(&Value) -> Result<T>,
) -> Result<Page<T>> {
    c.check()?;
    let mut items = Vec::new();
    if limit == 0 {
        return Ok(Page { items, next: None });
    }
    let top = limit.to_string();
    let mut args = Vec::new();
    if op.phase == Phase::Fetch {
        args.push(("$top", top.as_str()));
    }
    if let Some(cursor) = cursor {
        let (key, value) = cursor.split_once('=').ok_or(Error::Invalid)?;
        check_cursor(key, value)?;
        args.push((key, value));
    }
    let data = c.get(op.name, &args)?;
    c.check()?;
    for row in data["value"]
        .as_array()
        .ok_or(Error::Invalid)?
        .iter()
        .take(limit)
    {
        items.push(parse(row)?);
    }
    let next = match data.get("@odata.nextLink") {
        None => None,
        Some(link) => {
            let next = continuation(op, folder, &top, link.as_str().ok_or(Error::Invalid)?)?;
            if cursor == Some(next.as_str()) {
                return Err(Error::Invalid);
            }
            (op.phase == Phase::Discover || items.len() < limit).then_some(next)
        }
    };
    Ok(Page { items, next })
}

fn check_cursor(key: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 8192
        || value.contains("://")
        || value.chars().any(char::is_control)
        || !match key {
            "$skip" => value.bytes().all(|b| b.is_ascii_digit()),
            "$skiptoken" => true,
            _ => false,
        }
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

// Never navigate a nextLink or compute a skip count from the number of rows.
fn continuation(op: Operation, folder: &str, top: &str, link: &str) -> Result<String> {
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    let path = op.path.replace("{resource}", folder);
    if base != format!("{GRAPH}{path}") || query.contains('#') {
        return Err(Error::Invalid);
    }
    let mut required: Vec<_> = op.query.iter().filter_map(|q| q.split_once('=')).collect();
    if op.phase == Phase::Fetch {
        required.push(("$top", top));
    }
    let mut cursor = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if let Some(i) = required.iter().position(|&(k, v)| k == key && v == value) {
            required.swap_remove(i);
        } else {
            check_cursor(&key, &value)?;
            if cursor.replace(format!("{key}={value}")).is_some() {
                return Err(Error::Invalid);
            }
        }
    }
    if !required.is_empty() {
        return Err(Error::Invalid);
    }
    cursor.ok_or(Error::Invalid)
}
