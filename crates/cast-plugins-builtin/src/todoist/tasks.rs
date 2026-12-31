//! Fetch only on command activation. Filtering never sends keystrokes to Todoist.
use super::*;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Tasks(Mutex<Snapshot>);

const STALE: &str = "Task list changed. Reopen My Tasks to refresh.";

// Form submission carries only a stable key. Bind it to one immutable list,
// including across provider reloads, rather than remembering a last selection.
#[derive(Default)]
struct Snapshot {
    generation: u64,
    tasks: Vec<Task>,
    label: Option<String>,
}

impl Snapshot {
    fn new(tasks: Vec<Task>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
            tasks,
            label: None,
        }
    }

    fn key(&self, index: usize) -> StableCommandKey {
        StableCommandKey::new(ID, &format!("task-{}-{index}", self.generation))
    }

    fn resolve(&self, key: &StableCommandKey) -> Option<&Task> {
        let index = key
            .command_id()?
            .rsplit_once('-')?
            .1
            .parse::<usize>()
            .ok()?;
        let task = self.tasks.get(index)?;
        (self.key(index) == *key
            && !task.id.is_empty()
            && task.id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(task)
    }

    fn labels(&self) -> BTreeSet<&str> {
        self.tasks
            .iter()
            .flat_map(|task| task.labels.iter().map(String::as_str))
            .collect()
    }
}

pub(super) fn is_task(key: &StableCommandKey) -> bool {
    key.command_id().is_some_and(|id| id.starts_with("task-"))
}

pub(super) fn update(
    url: &str,
    body: Value,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    connection::with_token(|token| post(url, body, token, cancelled))
}

type SendUpdate = fn(&str, Value, &dyn Fn() -> bool) -> Result<(), &'static str>;

fn action_node(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: match id {
            "open" => Some("Enter".into()),
            "preview" => Some("Mod+Enter".into()),
            _ => None,
        },
        destructive: id == "complete",
        section: None,
    }
}

#[derive(serde::Deserialize)]
struct Page {
    results: Vec<Task>,
    next_cursor: Option<String>,
}

#[derive(serde::Deserialize)]
struct Task {
    id: String,
    content: String,
    #[serde(default)]
    description: String,
    due: Option<Due>,
    #[serde(default)]
    labels: Vec<String>,
}

fn task_actions(preview: bool, has_labels: bool, filtered: bool) -> Vec<ActionNode> {
    let mut actions = vec![action_node("open", "Open in Todoist")];
    if preview {
        actions.push(action_node("preview", "View Task Details"));
    }
    actions.push(action_node("reschedule", "Reschedule Task"));
    if has_labels {
        actions.push(action_node("labels", "Filter by Label"));
    }
    if filtered {
        actions.push(action_node("all-labels", "Show All Labels"));
    }
    actions.push(action_node("complete", "Complete Task"));
    actions
}

#[derive(serde::Deserialize)]
struct Due {
    date: String,
}

fn fetch(token: &str, cancelled: &dyn Fn() -> bool) -> Result<Vec<Task>, &'static str> {
    let mut tasks = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        if cancelled() {
            return Err("Cancelled");
        }
        let mut url = url::Url::parse(TASKS).unwrap();
        url.query_pairs_mut().append_pair("limit", "50");
        if let Some(value) = &cursor {
            url.query_pairs_mut().append_pair("cursor", value);
        }
        let bytes = request(url.as_str(), None, token, cancelled)?;
        let page: Page =
            serde_json::from_slice(&bytes).map_err(|_| "Could not read Todoist tasks.")?;
        tasks.extend(page.results);
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(tasks)
}

impl Tasks {
    pub(super) fn clear(&self) {
        *self.0.lock().unwrap() = Snapshot::default();
    }

    pub(super) fn open(
        &self,
        key: &StableCommandKey,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        self.clear();
        match connection::with_token(|token| fetch(token, cancelled)) {
            Ok(tasks) => {
                let mut current = self.0.lock().unwrap();
                if cancelled() {
                    return PluginActionOutcome::Error("Cancelled".into());
                }
                *current = Snapshot::new(tasks);
                PluginActionOutcome::PushSearch {
                    placeholder: if key.command_id() == Some(SEARCH) {
                        "Search Todoist tasks"
                    } else {
                        "My Tasks · Filter active tasks"
                    }
                    .into(),
                }
            }
            Err(SETUP) => connection::form(),
            Err(message) => PluginActionOutcome::Error(message.into()),
        }
    }

    pub(super) fn action(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
        send: SendUpdate,
    ) -> PluginActionOutcome {
        let mut snapshot = self.0.lock().unwrap();
        let Some(task) = snapshot
            .resolve(key)
            .filter(|task| payload.get("task") == Some(&task.id))
        else {
            return PluginActionOutcome::Error(STALE.into());
        };
        match action {
            "preview" => {
                let mut metadata = Vec::new();
                if let Some(due) = &task.due {
                    metadata.push(("Due".into(), due.date.clone()));
                }
                if !task.labels.is_empty() {
                    metadata.push(("Labels".into(), task.labels.join(", ")));
                }
                let body = if task.description.trim().is_empty() {
                    &task.content
                } else {
                    &task.description
                };
                PluginActionOutcome::PushDetailWithActions {
                    title: task.content.clone(),
                    markdown: format!("    {}", body.replace('\n', "\n    ")),
                    metadata,
                    actions: task_actions(
                        false,
                        !snapshot.labels().is_empty(),
                        snapshot.label.is_some(),
                    ),
                    payload: payload.clone(),
                }
            }
            "open" => PluginActionOutcome::OpenTarget {
                target: format!("https://app.todoist.com/app/task/{}", task.id),
                hide_overlay: true,
            },
            "complete" => {
                drop(snapshot);
                self.change(key, None, cancelled, send)
            }
            "reschedule" => {
                let mut date = field(
                    "date",
                    "New due date",
                    "YYYY-MM-DD",
                    FormFieldKind::DatePicker,
                );
                date.required = true;
                PluginActionOutcome::PushForm {
                    title: format!("Reschedule · {}", task.content),
                    submit_label: "Reschedule Task".into(),
                    fields: vec![date],
                }
            }
            "labels" => {
                let labels = snapshot.labels();
                let mut actions = vec![action_node("all-labels", "Show All Labels")];
                actions.extend(labels.iter().enumerate().map(|(i, name)| {
                    action_node(&format!("label-{i}"), &format!("Filter by @{name}"))
                }));
                PluginActionOutcome::PushDetailWithActions {
                    title: "Filter by Label".into(),
                    markdown: "Choose a label from Actions to filter this task list.".into(),
                    metadata: vec![(
                        "Current filter".into(),
                        snapshot
                            .label
                            .clone()
                            .unwrap_or_else(|| "All labels".into()),
                    )],
                    actions,
                    payload: payload.clone(),
                }
            }
            "all-labels" => {
                snapshot.label = None;
                filtered("Showing all labels")
            }
            _ => {
                let Some(label) = action
                    .strip_prefix("label-")
                    .and_then(|i| i.parse().ok())
                    .and_then(|index| snapshot.labels().into_iter().nth(index))
                    .map(str::to_owned)
                else {
                    return PluginActionOutcome::Error("Unknown Todoist action".into());
                };
                let outcome = filtered(&format!("Filtering by @{label}"));
                snapshot.label = Some(label);
                outcome
            }
        }
    }

    pub(super) fn reschedule(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
        send: SendUpdate,
    ) -> PluginActionOutcome {
        let Some(date) = values.get("date").filter(|date| {
            date.parse::<jiff::civil::Date>()
                .is_ok_and(|d| d.to_string() == **date)
        }) else {
            return date_error("Enter a valid date as YYYY-MM-DD.");
        };
        self.change(key, Some(date), cancelled, send)
    }

    fn change(
        &self,
        key: &StableCommandKey,
        date: Option<&str>,
        cancelled: &dyn Fn() -> bool,
        send: SendUpdate,
    ) -> PluginActionOutcome {
        let Some(id) = self
            .0
            .lock()
            .unwrap()
            .resolve(key)
            .map(|task| task.id.clone())
        else {
            return PluginActionOutcome::Error(STALE.into());
        };
        let (url, body, message) = match date {
            Some(date) => (
                format!("{TASKS}/{id}"),
                json!({"due_date": date}),
                "Task rescheduled",
            ),
            None => (format!("{TASKS}/{id}/close"), json!({}), "Task completed"),
        };
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        // Keychain access can outlive the list that started this action.
        // The transport checks this before writing its request and during I/O.
        let stale = || cancelled() || self.0.lock().unwrap().resolve(key).is_none();
        match send(&url, body, &stale) {
            Ok(()) => {
                let mut snapshot = self.0.lock().unwrap();
                if snapshot.resolve(key).is_some() {
                    *snapshot = Snapshot::default();
                }
                PluginActionOutcome::Done {
                    hide_overlay: true,
                    hud: Some(message.into()),
                    toast: None,
                }
            }
            Err(message) if date.is_some() => date_error(message),
            Err(message) => PluginActionOutcome::Error(message.into()),
        }
    }

    pub(super) fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let query = query.trim().to_lowercase();
        let snapshot = self.0.lock().unwrap();
        let has_labels = snapshot.tasks.iter().any(|t| !t.labels.is_empty());
        Ok(snapshot
            .tasks
            .iter()
            .enumerate()
            .take_while(|_| !cancelled())
            .filter(|(_, task)| {
                snapshot
                    .label
                    .as_ref()
                    .is_none_or(|label| task.labels.contains(label))
            })
            .filter(|(_, task)| match query.strip_prefix('@') {
                Some(label) => task.labels.iter().any(|name| name.to_lowercase() == label),
                None => task.content.to_lowercase().contains(&query),
            })
            .take(limit)
            .map(|(index, task)| CatalogEntry {
                stable_key: snapshot.key(index),
                plugin_id: PluginId::new(ID),
                title: task.content.clone(),
                subtitle: {
                    let mut parts: Vec<_> = task.due.iter().map(|due| due.date.clone()).collect();
                    parts.extend(task.labels.iter().map(|name| format!("@{name}")));
                    (!parts.is_empty()).then(|| parts.join(" · "))
                },
                category: "Todoist".into(),
                keywords: vec![],
                priority: 0,
                icon: IconSpec::Symbol("check-square".into()),
                actions: task_actions(true, has_labels, snapshot.label.is_some()),
                payload: BTreeMap::from([("task".into(), task.id.clone())]),
            })
            .collect())
    }
}

fn date_error(message: &str) -> PluginActionOutcome {
    PluginActionOutcome::FormValidationErrors(BTreeMap::from([("date".into(), message.into())]))
}

fn filtered(message: &str) -> PluginActionOutcome {
    PluginActionOutcome::Done {
        hide_overlay: false,
        hud: None,
        toast: Some(message.into()),
    }
}

#[cfg(test)]
mod tests;
