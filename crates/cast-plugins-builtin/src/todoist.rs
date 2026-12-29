//! Task text lives in a form, never in a launcher query or catalog payload.
use super::*;
use cast_protocol::{FormField, FormFieldKind};
use serde_json::{Value, json};
use zeroize::Zeroizing;

mod connection;
mod tasks;

const ID: &str = "builtin.todoist";
const QUICK: &str = "quick-add";
const CREATE: &str = "create-task";
const TASKS: &str = "https://api.todoist.com/api/v1/tasks";
const QUICK_URL: &str = "https://api.todoist.com/api/v1/tasks/quick";
const CONNECT: &str = "connect";
const MY_TASKS: &str = "my-tasks";
const SEARCH: &str = "search";
const SETUP: &str = "Connect Todoist with an API token.";
const AUTH: &str = "Todoist denied access. Check your API token.";
const UNCERTAIN: &str =
    "Could not confirm creation. Check your connection and Todoist before retrying.";

struct Todoist {
    enabled: bool,
    tasks: tasks::Tasks,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    _: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Todoist {
        enabled: config.is_plugin_enabled(ID),
        tasks: Default::default(),
    })
}

fn field(id: &str, label: &str, placeholder: &str, kind: FormFieldKind) -> FormField {
    FormField {
        id: id.into(),
        label: label.into(),
        placeholder: placeholder.into(),
        kind,
        value: String::new(),
        required: id == "text",
    }
}

pub fn quick_add_form() -> (String, String, Vec<FormField>) {
    (
        "Todoist · Quick Add Task".into(),
        "Add Task".into(),
        vec![field(
            "text",
            "Task",
            "Call Sam tomorrow at 10 #Work",
            FormFieldKind::Text,
        )],
    )
}

impl BuiltinPlugin for Todoist {
    fn manifest(&self) -> PluginManifest {
        let commands = self
            .root_items()
            .into_iter()
            .map(|row| CommandContribution {
                id: row.stable_key.command_id().unwrap().into(),
                title: row.title,
                subtitle: row.subtitle,
                mode: CommandMode::View,
                keywords: row.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            })
            .collect();
        let mut manifest = builtin_manifest(ID, "Todoist", "Add tasks to Todoist", commands);
        if self.enabled {
            manifest
                .capabilities
                .network_domains
                .push("api.todoist.com".into());
            manifest.capabilities.exec_binaries.push("curl".into());
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if !self.enabled {
            return vec![];
        }
        [
            (QUICK, "Quick Add Task"),
            (CREATE, "Create Task"),
            (MY_TASKS, "My Tasks"),
            (SEARCH, "Search Todoist"),
            (CONNECT, "Connect Todoist"),
        ]
        .into_iter()
        .map(|(command, title)| CatalogEntry {
            stable_key: StableCommandKey::new(ID, command),
            plugin_id: PluginId::new(ID),
            title: title.into(),
            subtitle: Some("Todoist".into()),
            category: "Todoist".into(),
            keywords: vec!["todoist".into(), "todo".into()],
            priority: 10,
            icon: IconSpec::Badge {
                text: "✓".into(),
                accent: "#DC4C3E".into(),
            },
            actions: if command == CONNECT {
                connection::actions()
            } else {
                vec![ActionNode {
                    id: ActionId("open".into()),
                    title: title.into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }]
            },
            payload: BTreeMap::new(),
        })
        .collect()
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        fallback: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, fallback, &|| false)
    }

    fn clear_session(&self) {
        self.tasks.clear();
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_root(
        &self,
        _: &str,
        _: usize,
        _: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        // Never surface private task titles in general launcher results.
        Ok(Vec::new())
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.tasks.search(query, limit, cancelled)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if !self.enabled || key.plugin_id() != Some(ID) || cancelled() {
            return PluginActionOutcome::Error("Invalid Todoist action".into());
        }
        if key.command_id() == Some(CONNECT) {
            self.tasks.clear();
            return connection::execute(action, cancelled);
        }
        if tasks::is_task(key) {
            return self
                .tasks
                .action(key, action, payload, cancelled, tasks::update);
        }
        if action != "open" {
            return PluginActionOutcome::Error("Invalid Todoist action".into());
        }
        let (title, fields) = match key.command_id() {
            Some(MY_TASKS | SEARCH) if payload.is_empty() => {
                return self.tasks.open(key, cancelled);
            }
            Some(QUICK) => {
                let (title, submit_label, fields) = quick_add_form();
                return PluginActionOutcome::PushForm {
                    title,
                    submit_label,
                    fields,
                };
            }
            Some(CREATE) => (
                "Todoist · Create Task",
                vec![
                    field("text", "Task", "Call Sam", FormFieldKind::Text),
                    field("due", "Due", "Tomorrow at 10", FormFieldKind::Text),
                    field(
                        "description",
                        "Description",
                        "Optional details",
                        FormFieldKind::TextArea,
                    ),
                ],
            ),
            _ => return PluginActionOutcome::Error("Unknown Todoist command".into()),
        };
        PluginActionOutcome::PushForm {
            title: title.into(),
            submit_label: "Add Task".into(),
            fields,
        }
    }

    fn submit_form(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if !self.enabled || key.plugin_id() != Some(ID) || cancelled() {
            return PluginActionOutcome::Error("Todoist submission cancelled".into());
        }
        if tasks::is_task(key) {
            return self.tasks.reschedule(key, values, cancelled, tasks::update);
        }
        if let Some(token) = values.get("token") {
            self.tasks.clear();
            return connection::save(token, cancelled);
        }
        self.submit(
            key,
            values,
            cancelled,
            |url, body| match connection::with_token(|token| post(url, body, token, cancelled)) {
                Err(AUTH) if !connection::from_env() => Err(SETUP),
                result => result,
            },
        )
    }
}

impl Todoist {
    fn submit(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
        send: impl FnOnce(&str, Value) -> Result<(), &'static str>,
    ) -> PluginActionOutcome {
        let invalid = |message: &str| {
            PluginActionOutcome::FormValidationErrors(BTreeMap::from([(
                "text".into(),
                message.into(),
            )]))
        };
        if !self.enabled || key.plugin_id() != Some(ID) || cancelled() {
            return invalid("Todoist submission cancelled");
        }
        let Some(text) = values.get("text").filter(|s| !s.trim().is_empty()) else {
            return invalid("Enter a task");
        };
        if text.len() > 16 * 1024 || text.contains(['\r', '\n', '\0']) {
            return invalid("Enter one line of up to 16 KiB");
        }
        let (url, body) = match key.command_id() {
            Some(QUICK) => (QUICK_URL, json!({"text": text})),
            Some(CREATE) => {
                let mut body = json!({"content": text});
                for (field, name) in [("due", "due_string"), ("description", "description")] {
                    if let Some(value) = values.get(field).filter(|s| !s.trim().is_empty()) {
                        body[name] = json!(value);
                    }
                }
                (TASKS, body)
            }
            _ => return invalid("Unknown Todoist command"),
        };
        match send(url, body) {
            Ok(()) if !cancelled() => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some("Task added to Todoist".into()),
                toast: None,
            },
            Ok(()) => invalid("Todoist submission cancelled"),
            Err(SETUP) => connection::form(),
            Err(message) => invalid(message),
        }
    }
}

fn post(
    url: &str,
    body: Value,
    token: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    request(url, Some(body), token, cancelled).map(drop)
}

fn request(
    url: &str,
    body: Option<Value>,
    token: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    if token.is_empty()
        || token.len() > 4096
        || !token
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(SETUP);
    }
    // Double-quote serialized JSON for curl's config grammar. Neither sensitive
    // value appears in argv, stderr, the child environment or an error message.
    let mut input = Zeroizing::new(format!("header = \"Authorization: Bearer {token}\"\n"));
    let failure = if let Some(body) = body {
        input.push_str(&format!(
            "data-binary = {}\n",
            Value::String(body.to_string())
        ));
        if url.ends_with("/tasks") || url.ends_with("/tasks/quick") {
            UNCERTAIN
        } else {
            "Could not confirm the change. Check your connection and Todoist before retrying."
        }
    } else {
        "Cannot reach Todoist. Check your connection."
    };
    let mut cmd = curl_command();
    cmd.env_clear().args([
        "--silent",
        "--globoff",
        "--max-time",
        "8",
        "--header",
        "Content-Type: application/json",
        "--config",
        "-",
        "--write-out",
        "\n%{http_code}",
        "--url",
        url,
    ]);
    let mut response = translate::run(cmd, input.as_bytes(), cancelled).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            "Install curl to use Todoist."
        } else {
            failure
        }
    })?;
    match response.rsplit(|&b| b == b'\n').next() {
        Some(b"204") if url.ends_with("/close") => Ok(Vec::new()),
        Some(b"200" | b"201") if response.len() >= 4 => {
            response.truncate(response.len() - 4);
            Ok(response)
        }
        Some(b"401" | b"403") => Err(AUTH),
        Some(b"404") => Err("Task unavailable. Reopen My Tasks to refresh."),
        Some(b"429") => Err("Todoist rate limit reached. Try again later."),
        Some(b"400" | b"422") => Err("Todoist rejected this task. Check the task details."),
        _ => Err(failure),
    }
}

#[cfg(test)]
mod tests;
