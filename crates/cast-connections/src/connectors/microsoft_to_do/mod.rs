use crate::*;
use serde_json::Value;

#[cfg(test)]
mod tests;

const GRAPH: &str = "https://graph.microsoft.com";
const LISTS: Operation = Operation {
    name: "lists",
    phase: Phase::Discover,
    origin: GRAPH,
    path: "/v1.0/me/todo/lists",
    query: &["$select=id,displayName", "$top=50", "$skip", "$skiptoken"],
};
const TASKS: Operation = Operation {
    name: "tasks",
    phase: Phase::Fetch,
    origin: GRAPH,
    path: "/v1.0/me/todo/lists/{resource}/tasks",
    query: &[
        "$select=title,status,dueDateTime",
        "$top=50",
        "$skip",
        "$skiptoken",
    ],
};

struct MicrosoftToDo;

pub fn connector() -> impl Connector {
    MicrosoftToDo
}

struct Task {
    title: String,
    due: jiff::civil::Date,
}

impl Connector for MicrosoftToDo {
    type Record = Task;

    fn definition(&self) -> Definition {
        Definition {
            id: "microsoft.todo",
            version: 1,
            provider: "microsoft",
            title: "Microsoft To Do",
            permission: "Read all your tasks and lists, including those shared with you. Only show unfinished tasks with due dates from lists you select.",
            scopes: &["Tasks.Read"],
            operations: &[LISTS, TASKS],
            links: &[],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        page(c, LISTS, "", cursor, 50, |list| {
            Ok(Some(Resource {
                id: list_id(list["id"].as_str().ok_or(Error::Invalid)?)?.into(),
                label: text(&list["displayName"])?,
            }))
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<Task>> {
        page(
            c,
            TASKS,
            list_id(resource)?,
            cursor,
            bounds.remaining.min(50),
            task,
        )
    }

    fn present(&self, task: &Task) -> Display {
        Display {
            title: task.title.clone(),
            detail: format!("Due {}", task.due),
        }
    }

    fn copy_field(&self, task: &Task) -> Option<(&'static str, String)> {
        Some(("Copy due date", task.due.to_string()))
    }

    fn act(&self, _: &Task) -> Action {
        Action::None
    }
}

fn list_id(id: &str) -> Result<&str> {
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

fn text(value: &Value) -> Result<String> {
    let s = value.as_str().ok_or(Error::Invalid)?.trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    Ok(s.into())
}

fn task(row: &Value) -> Result<Option<Task>> {
    match row["status"].as_str() {
        Some("completed") => return Ok(None),
        Some("notStarted" | "inProgress" | "waitingOnOthers" | "deferred") => {}
        _ => return Err(Error::Invalid),
    }
    let due = &row["dueDateTime"];
    if due.is_null() {
        return Ok(None);
    }
    // Keep the calendar day in the task's own zone, even at midnight.
    let local: jiff::civil::DateTime = due["dateTime"]
        .as_str()
        .ok_or(Error::Invalid)?
        .parse()
        .map_err(|_| Error::Invalid)?;
    Ok(Some(Task {
        title: text(&row["title"])?,
        due: local.date(),
    }))
}

fn page<T>(
    c: &mut dyn Client,
    op: Operation,
    list: &str,
    cursor: Option<&str>,
    limit: usize,
    parse: impl Fn(&Value) -> Result<Option<T>>,
) -> Result<Page<T>> {
    c.check()?;
    let mut items = Vec::new();
    if limit == 0 {
        return Ok(Page { items, next: None });
    }
    let mut args = Vec::new();
    if let Some(raw) = cursor {
        let (key, value) = raw.split_once('=').ok_or(Error::Invalid)?;
        validate_cursor(key, value)?;
        args.push((key, value));
    }
    let data = c.get(op.name, &args)?;
    c.check()?;
    let rows = data["value"].as_array().ok_or(Error::Invalid)?;
    if rows.len() > 50 {
        return Err(Error::Invalid);
    }
    for row in rows {
        if let Some(item) = parse(row)? {
            items.push(item);
            if items.len() == limit && op.phase == Phase::Fetch {
                break;
            }
        }
    }
    let next = match data.get("@odata.nextLink") {
        None => None,
        Some(link) => {
            let next = continuation(op, list, link.as_str().ok_or(Error::Invalid)?)?;
            if cursor == Some(next.as_str()) {
                return Err(Error::Invalid);
            }
            (op.phase == Phase::Discover || items.len() < limit).then_some(next)
        }
    };
    Ok(Page { items, next })
}

fn validate_cursor(key: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 8192
        || value.contains("://")
        || value.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    match key {
        "$skip" if value.bytes().all(|b| b.is_ascii_digit()) => Ok(()),
        "$skiptoken" => Ok(()),
        _ => Err(Error::Invalid),
    }
}

// Reconstruct the same Graph request through the broker, never follow a URL.
fn continuation(op: Operation, list: &str, link: &str) -> Result<String> {
    let (base, query) = link.split_once('?').ok_or(Error::Invalid)?;
    let path = op.path.replace("{resource}", list);
    if base != format!("{GRAPH}{path}") || query.contains('#') {
        return Err(Error::Invalid);
    }
    let mut fixed: Vec<_> = op.query.iter().filter_map(|q| q.split_once('=')).collect();
    let mut cursor = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if let Some(i) = fixed.iter().position(|&(k, v)| key == k && value == v) {
            fixed.swap_remove(i);
        } else {
            validate_cursor(&key, &value)?;
            if cursor.replace(format!("{key}={value}")).is_some() {
                return Err(Error::Invalid);
            }
        }
    }
    if !fixed.is_empty() {
        return Err(Error::Invalid);
    }
    cursor.ok_or(Error::Invalid)
}
