use crate::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, de::DeserializeOwned};

#[cfg(test)]
mod tests;

const API: &str = "https://tasks.googleapis.com";

struct GoogleTasks;

pub fn connector() -> impl Connector {
    GoogleTasks
}

#[derive(Deserialize)]
struct Response<T> {
    items: Option<Vec<T>>,
    #[serde(rename = "nextPageToken")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct List {
    id: String,
    title: String,
}

#[derive(Deserialize)]
struct Task {
    title: Option<String>,
    status: String,
    due: Option<String>,
    deadline: Option<Deadline>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    deleted: bool,
}

#[derive(Deserialize)]
struct Deadline {
    date: Option<Day>,
}

#[derive(Deserialize)]
struct Day {
    year: i16,
    month: i8,
    day: i8,
}

struct DatedTask {
    title: String,
    list: String,
    date: Date,
    timing: &'static str,
}

fn page<T: DeserializeOwned>(
    c: &mut dyn Client,
    operation: &str,
    limit: usize,
    cursor: Option<&str>,
) -> Result<Page<T>> {
    c.check()?;
    let size = limit.to_string();
    let mut params = vec![("maxResults", size.as_str())];
    if let Some(token) = cursor {
        params.push(("pageToken", token));
    }
    let response: Response<T> =
        serde_json::from_value(c.get(operation, &params)?).map_err(|_| Error::Invalid)?;
    c.check()?;
    let items = response.items.unwrap_or_default();
    if items.len() > limit
        || response.next.as_deref().is_some_and(|s| {
            s.trim().is_empty() || s.len() > 4096 || Some(s) == cursor || s.contains("://")
        })
    {
        return Err(Error::Invalid);
    }
    Ok(Page {
        items,
        next: response.next,
    })
}

impl Task {
    fn timing(&self, today: Date) -> Result<Option<(Date, &'static str)>> {
        if self.deleted || self.hidden || self.status == "completed" {
            return Ok(None);
        }
        if self.status != "needsAction" {
            return Err(Error::Invalid);
        }
        if let Some(d) = self.deadline.as_ref().and_then(|d| d.date.as_ref()) {
            let date = Date::new(d.year, d.month, d.day).map_err(|_| Error::Invalid)?;
            let label = match date.cmp(&today) {
                std::cmp::Ordering::Less => "Overdue",
                std::cmp::Ordering::Equal => "Due today",
                std::cmp::Ordering::Greater => "Due",
            };
            return Ok(Some((date, label)));
        }
        let Some(due) = &self.due else {
            return Ok(None);
        };
        // Google's `due` is a calendar day, not an instant or a deadline.
        due.parse::<Timestamp>().map_err(|_| Error::Invalid)?;
        let date: Date = due
            .get(..10)
            .ok_or(Error::Invalid)?
            .parse()
            .map_err(|_| Error::Invalid)?;
        let label = match date.cmp(&today) {
            std::cmp::Ordering::Less => "Past scheduled date",
            std::cmp::Ordering::Equal => "Scheduled today",
            std::cmp::Ordering::Greater => "Scheduled",
        };
        Ok(Some((date, label)))
    }
}

impl Connector for GoogleTasks {
    type Record = DatedTask;

    fn definition(&self) -> Definition {
        Definition {
            id: "google.tasks",
            version: 1,
            provider: "google",
            title: "Google Tasks",
            permission: "Google grants read access to all your tasks, including notes. AeroCast shows dated open tasks from selected lists only.",
            scopes: &["https://www.googleapis.com/auth/tasks.readonly"],
            links: &[],
            operations: &[
                Operation {
                    name: "lists",
                    phase: Phase::Discover,
                    origin: API,
                    path: "/tasks/v1/users/@me/lists",
                    query: &[
                        "fields=nextPageToken,items(id,title)",
                        "maxResults",
                        "pageToken",
                    ],
                },
                Operation {
                    name: "list",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/tasks/v1/users/@me/lists/{resource}",
                    query: &["fields=id,title"],
                },
                Operation {
                    name: "tasks",
                    phase: Phase::Fetch,
                    origin: API,
                    path: "/tasks/v1/lists/{resource}/tasks",
                    query: &[
                        "fields=nextPageToken,items(title,status,due,deadline(date),hidden,deleted)",
                        "showCompleted=false",
                        "showDeleted=false",
                        "showHidden=false",
                        "showAssigned=false",
                        "maxResults",
                        "pageToken",
                    ],
                },
            ],
        }
    }

    fn discover(&self, c: &mut dyn Client, cursor: Option<&str>) -> Result<Page<Resource>> {
        let page = page::<List>(c, "lists", 50, cursor)?;
        let mut items = Vec::new();
        for list in page.items {
            if list.id.trim().is_empty() || list.title.trim().is_empty() {
                return Err(Error::Invalid);
            }
            items.push(Resource {
                id: list.id,
                label: list.title,
            });
        }
        Ok(Page {
            items,
            next: page.next,
        })
    }

    fn fetch(
        &self,
        c: &mut dyn Client,
        resource: &str,
        bounds: Bounds,
        cursor: Option<&str>,
    ) -> Result<Page<DatedTask>> {
        if bounds.remaining == 0 {
            return Ok(Page {
                items: vec![],
                next: None,
            });
        }
        let today = Timestamp::from_second(bounds.now)
            .map_err(|_| Error::Invalid)?
            .to_zoned(TimeZone::system())
            .date();
        let page = page::<Task>(c, "tasks", bounds.remaining.min(50), cursor)?;
        let mut items = Vec::new();
        let mut label = String::new();
        for task in page.items {
            let Some((date, timing)) = task.timing(today)? else {
                continue;
            };
            // The broker stores only the selected ID. Resolve its label once per visible page.
            if label.is_empty() {
                c.check()?;
                let list: List =
                    serde_json::from_value(c.get("list", &[])?).map_err(|_| Error::Invalid)?;
                c.check()?;
                if list.id != resource || list.title.trim().is_empty() {
                    return Err(Error::Invalid);
                }
                label = list.title;
            }
            items.push(DatedTask {
                title: task
                    .title
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Untitled task".into()),
                list: label.clone(),
                date,
                timing,
            });
        }
        items.sort_by_key(|t| t.date);
        Ok(Page {
            items,
            next: page.next,
        })
    }

    fn present(&self, r: &DatedTask) -> Display {
        Display {
            title: r.title.clone(),
            detail: format!("{} · {} {}", r.list, r.timing, r.date),
        }
    }

    fn copy_field(&self, task: &DatedTask) -> Option<(&'static str, String)> {
        Some(("Copy task list", task.list.clone()))
    }

    fn act(&self, _: &DatedTask) -> Action {
        Action::None
    }
}
