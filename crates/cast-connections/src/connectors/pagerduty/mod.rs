use crate::*;
use jiff::Timestamp;
use serde_json::Value;

#[cfg(test)]
mod tests;

struct PagerDuty;

pub fn connector() -> impl Connector {
    PagerDuty
}

const API: &str = "https://api.pagerduty.com";

enum Record {
    Shift {
        responder: String,
        policy: String,
        level: u64,
        end: Option<Timestamp>,
    },
    Incident {
        responder: String,
        title: String,
        number: u64,
        status: Status,
    },
}

enum Status {
    Triggered,
    Acknowledged,
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Invalid)
}

fn timestamp(row: &Value, field: &str) -> Result<Option<Timestamp>> {
    match row.get(field) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => s.parse().map(Some).map_err(|_| Error::Invalid),
        _ => Err(Error::Invalid),
    }
}

fn shift(row: &Value, id: &str, now: Timestamp) -> Result<Option<Record>> {
    if text(&row["user"]["id"])? != id {
        return Err(Error::Denied);
    }
    let start = timestamp(row, "start")?;
    let end = timestamp(row, "end")?;
    if matches!((start, end), (Some(a), Some(b)) if a >= b) {
        return Err(Error::Invalid);
    }
    if start.is_some_and(|t| t > now) || end.is_some_and(|t| t <= now) {
        return Ok(None);
    }
    Ok(Some(Record::Shift {
        responder: text(&row["user"]["summary"])?.into(),
        policy: text(&row["escalation_policy"]["summary"])?.into(),
        level: row["escalation_level"].as_u64().ok_or(Error::Invalid)?,
        end,
    }))
}

fn incident(row: &Value, id: &str) -> Result<Option<Record>> {
    let status = match text(&row["status"])? {
        "triggered" => Status::Triggered,
        "acknowledged" => Status::Acknowledged,
        "resolved" => return Ok(None),
        _ => return Err(Error::Invalid),
    };
    let assignment = row["assignments"]
        .as_array()
        .ok_or(Error::Invalid)?
        .iter()
        .find(|a| a["assignee"]["id"].as_str() == Some(id))
        .ok_or(Error::Denied)?;
    Ok(Some(Record::Incident {
        responder: text(&assignment["assignee"]["summary"])?.into(),
        title: text(&row["title"])?.into(),
        number: row["incident_number"].as_u64().ok_or(Error::Invalid)?,
        status,
    }))
}

fn offset(raw: &str) -> Result<usize> {
    raw.parse()
        .ok()
        .filter(|n: &usize| *n < 500 && n.to_string() == raw)
        .ok_or(Error::Invalid)
}

// Never follow response URLs. Advance by the actual page size, before local filtering.
fn page<T>(
    client: &mut dyn Client,
    operation: &str,
    start: usize,
    limit: usize,
    mut map: impl FnMut(&Value) -> Result<Option<T>>,
) -> Result<Page<T>> {
    client.check()?;
    let data = client.get(
        operation,
        &[
            ("offset", &start.to_string()),
            ("limit", &limit.to_string()),
        ],
    )?;
    client.check()?;
    let rows = data[operation].as_array().ok_or(Error::Invalid)?;
    let more = data["more"].as_bool().ok_or(Error::Invalid)?;
    if data["offset"].as_u64() != Some(start as u64)
        || rows.len() > limit
        || (more && rows.is_empty())
    {
        return Err(Error::Invalid);
    }
    let mut items = Vec::new();
    for row in rows {
        if let Some(item) = map(row)? {
            items.push(item);
        }
    }
    let next = (more && start + rows.len() < 500).then(|| (start + rows.len()).to_string());
    Ok(Page { items, next })
}

impl Connector for PagerDuty {
    type Record = Record;

    fn definition(&self) -> Definition {
        Definition {
            id: "pagerduty.responders",
            version: 1,
            provider: "pagerduty",
            title: "PagerDuty on-call and incidents",
            permission: "Read all user profiles, on-call entries and incident details you can access. Show current shifts and active incidents assigned to selected responders.",
            scopes: &["users.read", "oncalls.read", "incidents.read"],
            links: &[],
            operations: &[
                Operation {
                    name: "users",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/users",
                    query: &["offset", "limit"],
                },
                Operation {
                    name: "oncalls",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/oncalls",
                    query: &["user_ids[]={resource}", "offset", "limit"],
                },
                Operation {
                    name: "incidents",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/incidents",
                    query: &[
                        "user_ids[]={resource}",
                        "date_range=all",
                        "statuses[]=triggered",
                        "statuses[]=acknowledged",
                        "offset",
                        "limit",
                    ],
                },
            ],
        }
    }

    fn discover(&self, client: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        page(
            client,
            "users",
            offset(cursor.unwrap_or("0"))?,
            50,
            |user| {
                let id = text(&user["id"])?;
                Ok(Some(Resource {
                    id: id.into(),
                    label: format!("{} ({id})", text(&user["name"])?),
                }))
            },
        )
    }

    fn fetch(
        &self,
        client: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Record>> {
        if resource.trim().is_empty() {
            return Err(Error::Denied);
        }
        let limit = bounds.remaining.min(50);
        if limit == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let (kind, raw) = cursor
            .unwrap_or("oncalls:0")
            .split_once(':')
            .ok_or(Error::Invalid)?;
        let start = offset(raw)?;
        let mut result = match kind {
            "oncalls" => {
                // Both API time bounds default to now; check the half-open interval locally too.
                let now = Timestamp::from_second(bounds.now).map_err(|_| Error::Invalid)?;
                page(client, kind, start, limit, |row| shift(row, resource, now))?
            }
            "incidents" => page(client, kind, start, limit, |row| incident(row, resource))?,
            _ => return Err(Error::Invalid),
        };
        result.next = match result.next {
            _ if result.items.len() == limit => None,
            Some(n) => Some(format!("{kind}:{n}")),
            None if kind == "oncalls" => Some("incidents:0".into()),
            None => None,
        };
        Ok(result)
    }

    fn present(&self, record: &Record) -> Display {
        match record {
            Record::Shift {
                responder,
                policy,
                level,
                end,
            } => {
                let until = end.map_or_else(|| "no end time".into(), |t| format!("until {t}"));
                Display {
                    title: format!("{responder} on call"),
                    detail: format!("{policy} · Level {level} · {until}"),
                }
            }
            Record::Incident {
                responder,
                title,
                number,
                status,
            } => {
                let state = match status {
                    Status::Triggered => "Triggered",
                    Status::Acknowledged => "Acknowledged",
                };
                Display {
                    title: format!("#{number} {title}"),
                    detail: format!("{state} · {responder}"),
                }
            }
        }
    }

    fn act(&self, _: &Record) -> Action {
        Action::None
    }
}
