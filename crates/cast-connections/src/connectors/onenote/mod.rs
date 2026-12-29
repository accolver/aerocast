use crate::*;
use serde_json::Value;

#[cfg(test)]
mod tests;

const GRAPH: &str = "https://graph.microsoft.com";
const SECTIONS: Operation = Operation {
    name: "sections",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/onenote/sections",
    query: &[
        "$select=id,displayName",
        "$expand=parentNotebook($select=displayName)",
        "$skip",
    ],
};
const PAGES: Operation = Operation {
    name: "pages",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/me/onenote/sections/{resource}/pages",
    query: &[
        "$select=title",
        "$expand=parentNotebook($select=displayName),parentSection($select=id,displayName)",
        "$skip",
    ],
};

struct OneNote;

pub fn connector() -> impl Connector {
    OneNote
}

struct NotePage {
    title: String,
    location: String,
}

impl Connector for OneNote {
    type Record = NotePage;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.onenote",
            version: 1,
            provider: "microsoft",
            title: "OneNote Pages",
            permission: "Read your OneNote notebooks, including page contents outside selected sections. AeroCast lists notebook and section names and shows page titles from selected sections.",
            scopes: &["Notes.Read"],
            links: &[],
            operations: &[SECTIONS, PAGES],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        list(c, SECTIONS, "", cursor, None, |section| {
            Ok(Resource {
                id: section_id(section["id"].as_str().ok_or(Error::Invalid)?)?.into(),
                label: location(section, section)?,
            })
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<NotePage>> {
        let id = section_id(resource)?;
        let limit = bounds.remaining.min(50);
        list(c, PAGES, id, cursor, Some(limit), |page| {
            let section = &page["parentSection"];
            if section["id"].as_str() != Some(id) {
                return Err(Error::Invalid);
            }
            let title = match page.get("title") {
                Some(Value::Null) => "Untitled page",
                Some(Value::String(s)) if s.trim().is_empty() => "Untitled page",
                _ => text(&page["title"])?,
            };
            Ok(NotePage {
                title: title.into(),
                location: location(page, section)?,
            })
        })
    }

    fn present(&self, page: &NotePage) -> Display {
        Display {
            title: page.title.clone(),
            detail: page.location.clone(),
        }
    }

    fn act(&self, _: &NotePage) -> Action {
        Action::None
    }
}

fn section_id(id: &str) -> Result<&str> {
    if id.is_empty()
        || id.len() > 1024
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_!=".contains(&b))
    {
        return Err(Error::Invalid);
    }
    Ok(id)
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or(Error::Invalid)
}

fn location(row: &Value, section: &Value) -> Result<String> {
    let notebook = text(&row["parentNotebook"]["displayName"])?;
    let name = text(&section["displayName"])?;
    Ok(format!("{notebook} / {name}"))
}

fn list<T>(
    c: &mut dyn Client,
    op: Operation,
    resource: &str,
    cursor: Option<&str>,
    limit: Option<usize>,
    parse: impl Fn(&Value) -> Result<T>,
) -> Result<Page<T>> {
    c.check()?;
    if limit == Some(0) {
        return Ok(Page {
            items: Vec::new(),
            next: None,
        });
    }
    let offset = cursor.map(skip).transpose()?.unwrap_or(0);
    let args = cursor.map(|value| ("$skip", value));
    let data = c.get(op.name, args.as_slice())?;
    c.check()?;
    let rows = data["value"].as_array().ok_or(Error::Invalid)?;
    let items = rows
        .iter()
        .take(limit.unwrap_or(rows.len()))
        .map(parse)
        .collect::<Result<Vec<_>>>()?;
    let next = match data.get("@odata.nextLink") {
        None => None,
        Some(link) => {
            let value = continuation(op, resource, link.as_str().ok_or(Error::Invalid)?)?;
            if value <= offset {
                return Err(Error::Invalid);
            }
            (limit != Some(items.len())).then(|| value.to_string())
        }
    };
    Ok(Page { items, next })
}

fn skip(raw: &str) -> Result<u32> {
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Invalid);
    }
    raw.parse().map_err(|_| Error::Invalid)
}

// Only the numeric offset survives. The broker rebuilds the selected path and masks.
fn continuation(op: Operation, resource: &str, link: &str) -> Result<u32> {
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    let path = op.path.replace("{resource}", resource);
    if base != format!("{GRAPH}{path}") || query.contains('#') {
        return Err(Error::Invalid);
    }
    let mut fixed: Vec<_> = op.query.iter().filter_map(|q| q.split_once('=')).collect();
    let mut offset = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if key == "$skip" && offset.is_none() {
            offset = Some(skip(&value)?);
        } else if let Some(i) = fixed.iter().position(|&(k, v)| key == k && value == v) {
            fixed.swap_remove(i);
        } else {
            return Err(Error::Invalid);
        }
    }
    if !fixed.is_empty() {
        return Err(Error::Invalid);
    }
    offset.ok_or(Error::Invalid)
}
