//! Read-only Dropbox RPCs. Requires broker JSON POST support before activation.
use crate::*;
use serde_json::{Value, json};

struct Dropbox;

struct File {
    name: String,
    modified: String,
}

pub fn connector() -> impl Connector {
    Dropbox
}

const API: &str = "https://api.dropboxapi.com";
const LIST: &str = "/2/files/list_folder";
const CONTINUE: &str = "/2/files/list_folder/continue";

fn valid_id(id: &str) -> bool {
    id.len() <= 1024
        && id.strip_prefix("id:").is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
}

fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= 8192
        && !cursor.contains("://")
        && !cursor.chars().any(char::is_control)
}

// Called by the broker after operation/phase checks, before URL construction.
// `expected` is the last has_more cursor in this scoped client only.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn rpc_body(
    operation: &str,
    resource: Option<&str>,
    params: &[(&str, &str)],
    expected: Option<&str>,
) -> Result<Value> {
    if resource.is_some_and(|id| !valid_id(id)) {
        return Err(Error::Denied);
    }
    match (operation, resource, params, expected) {
        ("folders", None, [], None) => Ok(json!({"path": "", "recursive": false, "limit": 50})),
        ("files", Some(id), [("limit", limit)], None) => {
            let limit = limit.parse::<usize>().map_err(|_| Error::Invalid)?;
            if !(1..=50).contains(&limit) {
                return Err(Error::Invalid);
            }
            Ok(json!({"path": id, "recursive": false, "limit": limit}))
        }
        ("more_folders", None, [("cursor", cursor)], Some(last))
        | ("more_files", Some(_), [("cursor", cursor)], Some(last))
            if *cursor == last && valid_cursor(last) =>
        {
            Ok(json!({"cursor": last}))
        }
        _ => Err(Error::Denied),
    }
}

fn page<T>(
    client: &dyn Client,
    data: Value,
    previous: Option<&str>,
    remaining: usize,
    tag: &str,
    map: impl Fn(&Value, &str, &str) -> Result<T>,
) -> Result<Page<T>> {
    client.check()?;
    let cursor = data["cursor"]
        .as_str()
        .filter(|s| valid_cursor(s))
        .ok_or(Error::Invalid)?;
    let more = data["has_more"].as_bool().ok_or(Error::Invalid)?;
    if more && Some(cursor) == previous {
        return Err(Error::Invalid);
    }
    let mut items = Vec::new();
    for entry in data["entries"].as_array().ok_or(Error::Invalid)? {
        client.check()?;
        match entry[".tag"].as_str() {
            Some(kind) if kind == tag => {}
            Some("folder" | "file" | "deleted") => continue,
            _ => return Err(Error::Invalid),
        }
        let id = entry["id"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or(Error::Invalid)?;
        let name = entry["name"]
            .as_str()
            .filter(|s| {
                !s.trim().is_empty() && !s.contains('/') && !s.chars().any(char::is_control)
            })
            .ok_or(Error::Invalid)?;
        items.push(map(entry, id, name)?);
        if items.len() == remaining {
            break;
        }
    }
    let next = (more && items.len() < remaining).then(|| cursor.to_owned());
    Ok(Page { items, next })
}

impl Connector for Dropbox {
    type Record = File;

    fn definition(&self) -> Definition {
        Definition {
            id: "dropbox.files",
            version: 1,
            provider: "dropbox",
            title: "Dropbox Files",
            permission: "Read account information and metadata across your Dropbox. Show file names and modification times in selected top-level folders only. No file contents.",
            scopes: &["files.metadata.read"],
            links: &[],
            operations: &[
                Operation {
                    name: "folders",
                    phase: Phase::Discover,
                    origin: API,
                    path: LIST,
                    query: &["path=", "recursive=false", "limit=50"],
                },
                Operation {
                    name: "more_folders",
                    phase: Phase::Discover,
                    origin: API,
                    path: CONTINUE,
                    query: &["cursor"],
                },
                Operation {
                    name: "files",
                    phase: Phase::Fetch,
                    origin: API,
                    path: LIST,
                    query: &["path={resource}", "recursive=false", "limit"],
                },
                Operation {
                    name: "more_files",
                    phase: Phase::Fetch,
                    origin: API,
                    path: CONTINUE,
                    // Broker binding only; Dropbox accepts only cursor in the body.
                    query: &["path={resource}", "cursor"],
                },
            ],
        }
    }

    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        client.check()?;
        let data = match cursor {
            None => client.get("folders", &[])?,
            Some(c) if valid_cursor(c) => client.get("more_folders", &[("cursor", c)])?,
            _ => return Err(Error::Invalid),
        };
        page(client, data, cursor, 500, "folder", |_, id, name| {
            Ok(Resource {
                id: id.into(),
                label: name.into(),
            })
        })
    }

    fn fetch(
        &self,
        client: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<File>> {
        client.check()?;
        if !valid_id(resource) {
            return Err(Error::Denied);
        }
        let remaining = bounds.remaining.min(50);
        if remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let data = match cursor {
            None => client.get("files", &[("limit", &remaining.to_string())])?,
            Some(c) if valid_cursor(c) => client.get("more_files", &[("cursor", c)])?,
            _ => return Err(Error::Invalid),
        };
        page(client, data, cursor, remaining, "file", |entry, _, name| {
            let modified = entry["server_modified"]
                .as_str()
                .ok_or(Error::Invalid)?
                .parse::<jiff::Timestamp>()
                .map_err(|_| Error::Invalid)?;
            Ok(File {
                name: name.into(),
                modified: modified.to_string(),
            })
        })
    }

    fn present(&self, file: &File) -> Display {
        Display {
            title: file.name.clone(),
            detail: format!("Modified {}", file.modified),
        }
    }

    fn act(&self, _: &File) -> Action {
        // Dropbox preview URLs do not attest the active browser account.
        Action::None
    }
}

#[cfg(test)]
mod tests;
