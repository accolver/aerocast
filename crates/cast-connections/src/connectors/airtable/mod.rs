use crate::*;
use serde_json::Value;

const API: &str = "https://api.airtable.com";

struct Airtable;

pub fn connector() -> impl Connector {
    Airtable
}

struct Record {
    title: String,
    table: String,
    link: Option<String>,
}

fn id<'a>(value: &'a str, prefix: &str) -> Result<&'a str> {
    if value.len() == 17
        && value.starts_with(prefix)
        && value.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        Ok(value)
    } else {
        Err(Error::Invalid)
    }
}

fn text<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Invalid)
}

fn array<'a>(object: &'a Value, key: &str) -> Result<&'a [Value]> {
    object[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid)
}

fn offset(data: &Value) -> Result<Option<String>> {
    match data.get("offset") {
        None => Ok(None),
        Some(Value::String(s))
            if !s.is_empty()
                && s.len() <= 8192
                && !s.contains("://")
                && !s.chars().any(char::is_control) =>
        {
            Ok(Some(s.clone()))
        }
        _ => Err(Error::Invalid),
    }
}

fn selection(resource: &str) -> Result<(&str, &str, &str)> {
    let (base, rest) = resource.split_once(':').ok_or(Error::Invalid)?;
    let (table, field) = rest.split_once(':').ok_or(Error::Invalid)?;
    Ok((id(base, "app")?, id(table, "tbl")?, id(field, "fld")?))
}

// Broker hook: project only the selected base into {resource}, after checking
// the other two components against the exact saved grant. Never split URL paths.
pub(crate) fn bound_base<'a>(
    resource: &'a str,
    operation: &str,
    params: &[(&str, &str)],
) -> Result<&'a str> {
    let (base, table, field) = selection(resource)?;
    match operation {
        "schema" if params.is_empty() => Ok(base),
        "records"
            if params.contains(&("table", table)) && params.contains(&("fields[]", field)) =>
        {
            Ok(base)
        }
        _ => Err(Error::Denied),
    }
}

impl Connector for Airtable {
    type Record = Record;

    fn definition(&self) -> Definition {
        Definition {
            id: "airtable.records",
            version: 1,
            provider: "airtable",
            title: "Airtable Records",
            permission: "Airtable grants read access to all records and schema in authorized bases. Search only primary fields in selected tables.",
            scopes: &["schema.bases:read", "data.records:read"],
            links: &["https://airtable.com"],
            operations: &[
                Operation {
                    name: "bases",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/v0/meta/bases",
                    query: &["offset"],
                },
                Operation {
                    name: "tables",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/v0/meta/bases/{base}/tables",
                    query: &[],
                },
                Operation {
                    name: "schema",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/v0/meta/bases/{resource}/tables",
                    query: &[],
                },
                Operation {
                    name: "records",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/v0/{resource}/{table}",
                    query: &[
                        "fields[]",
                        "returnFieldsByFieldId=true",
                        "cellFormat=string",
                        "timeZone=UTC",
                        "userLocale=en",
                        "pageSize",
                        "offset",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        c.check()?;
        let params = cursor.map(|s| ("offset", s));
        let data = c.get("bases", params.as_slice())?;
        let bases = array(&data, "bases")?;
        let mut items = Vec::new();
        // One schema request per base. Bound fan-out even for workspace-wide grants.
        for base in bases.iter().take(10) {
            c.check()?;
            let base_id = id(text(base, "id")?, "app")?;
            let name = text(base, "name")?;
            let schema = c.get("tables", &[("base", base_id)])?;
            for table in array(&schema, "tables")? {
                let table_id = id(text(table, "id")?, "tbl")?;
                let primary = id(text(table, "primaryFieldId")?, "fld")?;
                items.push(Resource {
                    id: format!("{base_id}:{table_id}:{primary}"),
                    label: format!("{name} / {}", text(table, "name")?),
                });
                if items.len() == 500 {
                    return Ok(Page { items, next: None });
                }
            }
        }
        let next = if bases.len() > 10 {
            None
        } else {
            offset(&data)?
        };
        Ok(Page { items, next })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Record>> {
        c.check()?;
        let (_, table, field) = selection(resource)?;
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        // A column can cease to be primary after selection. Require reselection.
        let schema = c.get("schema", &[])?;
        c.check()?;
        let selected = array(&schema, "tables")?
            .iter()
            .find(|t| t["id"] == table)
            .ok_or(Error::Denied)?;
        if text(selected, "primaryFieldId")? != field {
            return Err(Error::Denied);
        }
        let name = text(selected, "name")?;
        let view = array(selected, "views")?
            .iter()
            .find(|v| v["type"] == "grid")
            .map(|v| id(text(v, "id")?, "viw"))
            .transpose()?;
        let size = limit.to_string();
        let mut params = vec![
            ("table", table),
            ("fields[]", field),
            ("pageSize", size.as_str()),
        ];
        if let Some(s) = cursor {
            params.push(("offset", s));
        }
        let base = bound_base(resource, "records", &params)?;
        let data = c.get("records", &params)?;
        c.check()?;
        let mut items = Vec::new();
        for record in array(&data, "records")?.iter().take(limit) {
            let key = id(text(record, "id")?, "rec")?;
            let fields = record["fields"].as_object().ok_or(Error::Invalid)?;
            // Empty cells are omitted by Airtable.
            let Some(value) = fields.get(field) else {
                continue;
            };
            let title = value.as_str().ok_or(Error::Invalid)?.trim();
            if !title.is_empty() {
                items.push(Record {
                    title: title.to_owned(),
                    table: name.to_owned(),
                    link: view.map(|v| format!("https://airtable.com/{base}/{table}/{v}/{key}")),
                });
            }
        }
        Ok(Page {
            items,
            next: offset(&data)?,
        })
    }

    fn present(&self, record: &Record) -> Display {
        Display {
            title: record.title.clone(),
            detail: record.table.clone(),
        }
    }

    fn act(&self, record: &Record) -> Action {
        record.link.clone().map_or(Action::None, Action::Open)
    }
}

#[cfg(test)]
mod tests;
