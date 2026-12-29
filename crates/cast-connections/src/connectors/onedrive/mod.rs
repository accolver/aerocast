use crate::*;
use serde_json::Value;
use url::Url;

const GRAPH: &str = "https://graph.microsoft.com";
const FOLDERS: &str = "$select=id,name,folder,remoteItem";
const FILES: &str = "$select=name,file,lastModifiedDateTime,parentReference,webUrl,remoteItem";
const LINKS: &[&str] = option_env!("AEROCAST_ONEDRIVE_ORIGIN").as_slice();

struct OneDrive;

pub fn connector() -> impl Connector {
    OneDrive
}

struct File {
    name: String,
    modified: jiff::Timestamp,
    link: Option<String>,
}

fn text<'a>(item: &'a Value, key: &str) -> Result<&'a str> {
    item[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or(Error::Invalid)
}

fn id(item: &Value) -> Result<&str> {
    let value = text(item, "id")?;
    if value.len() > 1024
        || value.contains(['/', '\\', '%', '?', '#'])
        || matches!(value, "." | "..")
    {
        return Err(Error::Invalid);
    }
    Ok(value)
}

// Never follow a supplied URL. Only replay a token for the identical collection.
fn next(data: &Value, path: &str, fields: &str) -> Result<Option<String>> {
    let Some(raw) = data.get("@odata.nextLink") else {
        return Ok(None);
    };
    let raw = raw.as_str().ok_or(Error::Invalid)?;
    if !raw.starts_with(&format!("{GRAPH}{path}?"))
        || raw.contains('#')
        || raw.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    let url = Url::parse(raw).map_err(|_| Error::Invalid)?;
    let mut select = false;
    let mut top = false;
    let mut token = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "$select" if !select && Some(value.as_ref()) == fields.strip_prefix("$select=") => {
                select = true
            }
            "$top" if !top && value == (if fields == FOLDERS { "49" } else { "50" }) => top = true,
            "$skiptoken" | "$skipToken"
                if token.is_none()
                    && !value.is_empty()
                    && value.len() <= 8192
                    && !value.contains("://")
                    && !value.chars().any(char::is_control) =>
            {
                token = Some(value.into_owned());
            }
            _ => return Err(Error::Invalid),
        }
    }
    if !select || !top || token.is_none() {
        return Err(Error::Invalid);
    }
    Ok(token)
}

fn page(c: &mut dyn Client, op: &str, cursor: Option<&str>) -> Result<Value> {
    c.check()?;
    let data = match cursor {
        Some(token) => c.get(op, &[("$skiptoken", token)])?,
        None => c.get(op, &[])?,
    };
    c.check()?;
    Ok(data)
}

// Bind a direct document path to the selected /me folder, not just the tenant.
fn original(origin: &str, folder: &Value, item: &Value, name: &str) -> Option<String> {
    let tenant = origin
        .strip_prefix("https://")?
        .strip_suffix("-my.sharepoint.com")?;
    if tenant.is_empty()
        || !tenant
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let base = folder["webUrl"]
        .as_str()?
        .strip_prefix(origin)?
        .strip_prefix("/personal/")?;
    let (account, path) = base.split_once('/')?;
    if account.is_empty()
        || !account
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let mut expected = Url::parse(&format!("{origin}/personal/{account}/Documents")).ok()?;
    if path != "Documents" {
        let label = text(folder, "name").ok()?;
        if !safe_segment(label) {
            return None;
        }
        expected.path_segments_mut().ok()?.push(label);
    }
    if expected.as_str() != folder["webUrl"].as_str()? || !safe_segment(name) {
        return None;
    }
    expected.path_segments_mut().ok()?.push(name);
    (expected.as_str() == item["webUrl"].as_str()?).then(|| expected.to_string())
}

fn safe_segment(s: &str) -> bool {
    !s.contains(['/', '\\', '%', ':', '?', '#'])
        && !matches!(s, "." | "..")
        && !s.to_ascii_lowercase().ends_with(".aspx")
}

impl Connector for OneDrive {
    type Record = File;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.onedrive",
            version: 1,
            provider: "microsoft",
            title: "OneDrive files",
            permission: "Microsoft allows reading all your files, including contents. AeroCast lists root entries to choose folders and shows files by modification time from up to 50 entries per selected folder. No content downloads.",
            scopes: &["Files.Read"],
            links: LINKS,
            operations: &[
                Operation {
                    name: "root",
                    phase: Phase::Discover,
                    origin: GRAPH,
                    path: "/v1.0/me/drive/root",
                    query: &["$select=id"],
                },
                Operation {
                    name: "folders",
                    phase: Phase::Discover,
                    origin: GRAPH,
                    path: "/v1.0/me/drive/root/children",
                    // Leave room for the root within 500 discovery choices.
                    query: &[FOLDERS, "$top=49", "$skiptoken"],
                },
                Operation {
                    name: "folder",
                    phase: Phase::Fetch,
                    origin: GRAPH,
                    path: "/v1.0/me/drive/items/{resource}",
                    query: &["$select=id,name,folder,webUrl,remoteItem,parentReference"],
                },
                Operation {
                    name: "files",
                    phase: Phase::Fetch,
                    origin: GRAPH,
                    path: "/v1.0/me/drive/items/{resource}/children",
                    query: &[FILES, "$top=50", "$skiptoken"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let mut items = Vec::new();
        if cursor.is_none() {
            let root = page(c, "root", None)?;
            items.push(Resource {
                id: id(&root)?.into(),
                label: "OneDrive root (direct files)".into(),
            });
        }
        let data = page(c, "folders", cursor)?;
        for item in data["value"].as_array().ok_or(Error::Invalid)? {
            if item["folder"].is_object() && item["remoteItem"].is_null() {
                items.push(Resource {
                    id: id(item)?.into(),
                    label: format!("OneDrive / {}", text(item, "name")?),
                });
            }
        }
        Ok(Page {
            items,
            next: next(&data, "/v1.0/me/drive/root/children", FOLDERS)?,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<File>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let mut items = Vec::new();
        if bounds.remaining == 0 {
            return Ok(Page { items, next: None });
        }
        let folder = page(c, "folder", None)?;
        if id(&folder)? != resource
            || !folder["folder"].is_object()
            || !folder["remoteItem"].is_null()
        {
            return Err(Error::Denied);
        }
        // Business drives cannot reliably order by modification time. Collect
        // one bounded sample across Graph pages before sorting and truncating.
        let path = format!("/v1.0/me/drive/items/{resource}/children");
        let mut cursor = None;
        let mut left = 50;
        for _ in 0..10 {
            let data = page(c, "files", cursor.as_deref())?;
            for item in data["value"]
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .take(left)
            {
                left -= 1;
                if item["file"].is_null() || !item["remoteItem"].is_null() {
                    continue;
                }
                if !item["file"].is_object() {
                    return Err(Error::Invalid);
                }
                let parent = &item["parentReference"];
                let drive = text(parent, "driveId")?;
                if id(parent)? != resource
                    || folder["parentReference"]["driveId"]
                        .as_str()
                        .is_some_and(|expected| expected != drive)
                {
                    return Err(Error::Denied);
                }
                let name = text(item, "name")?;
                items.push(File {
                    name: name.into(),
                    modified: text(item, "lastModifiedDateTime")?
                        .parse()
                        .map_err(|_| Error::Invalid)?,
                    link: LINKS
                        .first()
                        .and_then(|origin| original(origin, &folder, item, name)),
                });
            }
            if left == 0 {
                break;
            }
            cursor = next(&data, &path, FILES)?;
            if cursor.is_none() {
                break;
            }
        }
        items.sort_by_key(|file| std::cmp::Reverse(file.modified));
        items.truncate(bounds.remaining);
        Ok(Page { items, next: None })
    }

    fn present(&self, file: &File) -> Display {
        Display {
            title: file.name.clone(),
            detail: format!("OneDrive · Modified {}", file.modified),
        }
    }

    fn act(&self, file: &File) -> Action {
        file.link.clone().map_or(Action::None, Action::Open)
    }
}

#[cfg(test)]
mod tests;
