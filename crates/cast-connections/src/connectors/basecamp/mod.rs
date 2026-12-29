use crate::*;

const API: &str = "https://3.basecampapi.com";

struct Basecamp {
    account: Option<&'static str>,
}

pub fn connector() -> impl Connector {
    Basecamp {
        account: option_env!("AEROCAST_BASECAMP_ACCOUNT_ID"),
    }
}

struct Todo {
    title: String,
    link: String,
}

fn id(value: &serde_json::Value) -> Result<u64> {
    value.as_u64().filter(|n| *n > 0).ok_or(Error::Invalid)
}

fn decimal(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == value)
        .ok_or(Error::Invalid)
}

fn text(value: &serde_json::Value) -> Result<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::Invalid)
}

impl Basecamp {
    fn account(&self) -> Result<&str> {
        let account = self.account.ok_or(Error::Unsupported)?;
        decimal(account)?;
        Ok(account)
    }
}

impl Connector for Basecamp {
    type Record = Todo;

    fn definition(&self) -> Definition {
        Definition {
            id: "basecamp.todos",
            version: 1,
            provider: "basecamp",
            title: "Basecamp · Recent pending to-dos",
            permission: "Read access across one Basecamp account. Choose from the first page of projects. Show pending titles from the first page of each selected project's newest to-dos.",
            scopes: &["read"],
            links: &["https://3.basecamp.com", "https://app.basecamp.com"],
            operations: &[
                Operation {
                    name: "authorization",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/authorization.json",
                    query: &[],
                },
                Operation {
                    name: "projects",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/{account}/projects.json",
                    query: &[],
                },
                Operation {
                    name: "todos",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/{account}/projects/recordings.json",
                    query: &["type=Todo", "bucket={resource}", "status=active"],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let account = self.account()?;
        c.check()?;
        let auth = c.get("authorization", &[])?;
        let accounts = auth["accounts"].as_array().ok_or(Error::Invalid)?;
        let [tenant] = accounts.as_slice() else {
            return Err(Error::Denied);
        };
        let scope = auth["scope"].as_str().ok_or(Error::Denied)?;
        if !scope.split_ascii_whitespace().any(|s| s == "read")
            || !scope
                .split_ascii_whitespace()
                .all(|s| matches!(s, "read" | "offline_access"))
            || tenant["product"] != "bc3"
            || id(&tenant["id"])?.to_string() != account
            || tenant["resource"] != format!("urn:bc:account:{account}")
        {
            return Err(Error::Denied);
        }
        c.check()?;
        let data = c.get("projects", &[("account", account)])?;
        let mut items = Vec::new();
        for project in data.as_array().ok_or(Error::Invalid)? {
            c.check()?;
            if project["status"] != "active" {
                return Err(Error::Invalid);
            }
            let dock = project["dock"].as_array().ok_or(Error::Invalid)?;
            if dock
                .iter()
                .any(|tool| tool["name"] == "todoset" && tool["enabled"] == true)
            {
                items.push(Resource {
                    id: id(&project["id"])?.to_string(),
                    label: text(&project["name"])?,
                });
            }
        }
        Ok(Page { items, next: None })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Todo>> {
        if cursor.is_some() {
            return Err(Error::Invalid);
        }
        let account = self.account()?;
        let project = decimal(resource)?;
        c.check()?;
        let mut items = Vec::new();
        if bounds.remaining == 0 {
            return Ok(Page { items, next: None });
        }
        let data = c.get("todos", &[("account", account)])?;
        for row in data.as_array().ok_or(Error::Invalid)? {
            c.check()?;
            if row["type"] != "Todo"
                || row["status"] != "active"
                || id(&row["bucket"]["id"])? != project
            {
                return Err(Error::Invalid);
            }
            if row["completed"].as_bool().ok_or(Error::Invalid)? {
                continue;
            }
            let todo = id(&row["id"])?;
            let path = format!("/{account}/buckets/{project}/todos/{todo}");
            let link = self
                .definition()
                .links
                .iter()
                .map(|origin| format!("{origin}{path}"))
                .find(|url| row["app_url"].as_str() == Some(url.as_str()))
                .ok_or(Error::Invalid)?;
            items.push(Todo {
                title: text(&row["title"])?,
                link,
            });
            if items.len() == bounds.remaining {
                break;
            }
        }
        Ok(Page { items, next: None })
    }

    fn present(&self, record: &Todo) -> Display {
        Display {
            title: record.title.clone(),
            detail: "Basecamp · Pending".into(),
        }
    }

    fn act(&self, record: &Todo) -> Action {
        Action::Open(record.link.clone())
    }
}

#[cfg(test)]
mod tests;
