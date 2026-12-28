//! Quick AI: search builds local action rows. Only activating a send row invokes curl.
use super::*;
use serde_json::{Value, json};
use std::sync::Mutex;
use url::Url;

mod transport;

const ID: &str = "builtin.ai";
const MAX_PROMPT: usize = cast_platform::MAX_SEARCH_QUERY_BYTES;
const MAX_TURNS: usize = 6;

struct Settings {
    endpoint: Url,
    model: String,
    openai: bool,
    chat: bool,
}

impl Settings {
    fn load(config: &AeroCastConfig) -> Result<Self, &'static str> {
        let prefs = &config
            .plugin_overrides
            .get(ID)
            .filter(|p| p.enabled)
            .ok_or("Quick AI is disabled")?
            .preferences;
        let get = |k: &str| prefs.get(k).map(|s| s.trim()).unwrap_or_default();
        let (endpoint, openai) = match get("provider") {
            "ollama" if get("endpoint").is_empty() => (
                Url::parse("http://127.0.0.1:11434/api/chat").unwrap(),
                false,
            ),
            "openai" => {
                let url =
                    Url::parse(get("endpoint")).map_err(|_| "Set a complete HTTPS endpoint")?;
                if url.scheme() != "https"
                    || url.host().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err("Use HTTPS without credentials, query or fragment");
                }
                (url, true)
            }
            _ => return Err("Choose ollama (local only) or openai"),
        };
        let model = get("model");
        if model.is_empty() || model.len() > 128 || model.chars().any(char::is_control) {
            return Err("Set a model name");
        }
        Ok(Self {
            endpoint,
            openai,
            model: model.into(),
            chat: get("chat") == "true",
        })
    }

    fn destination(&self) -> String {
        format!(
            "{} · {}",
            self.endpoint.origin().ascii_serialization(),
            self.model
        )
    }
}

#[derive(Default)]
struct Session {
    revision: u64,
    turns: Vec<(String, String)>,
}

struct Ai {
    settings: Result<Settings, &'static str>,
    backend: Arc<dyn PlatformBackend>,
    session: Mutex<Session>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Ai {
        settings: Settings::load(config),
        backend,
        session: Mutex::default(),
    })
}

fn key() -> StableCommandKey {
    StableCommandKey::new(ID, "quick")
}

fn row(title: &str, subtitle: String, action: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: key(),
        title: title.into(),
        subtitle: Some(subtitle),
        keywords: vec!["ask".into(), "chat".into(), "ollama".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Badge {
            text: "AI".into(),
            accent: "#0D9488".into(),
        },
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: title.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::new(),
    }
}

fn valid_prompt(prompt: &str) -> bool {
    !prompt.trim().is_empty() && prompt.len() <= MAX_PROMPT && !prompt.contains('\0')
}

impl BuiltinPlugin for Ai {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(ID, "Quick AI", "Ask a configured AI model", vec![]);
        if let Ok(settings) = &self.settings {
            let command = row("Quick AI", settings.destination(), "open");
            manifest.commands.push(CommandContribution {
                id: "quick".into(),
                title: command.title,
                subtitle: command.subtitle,
                mode: CommandMode::View,
                keywords: command.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            });
            manifest
                .capabilities
                .network_domains
                .push(settings.endpoint.host_str().unwrap().into());
            manifest.capabilities.exec_binaries.push("curl".into());
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        self.settings
            .iter()
            .map(|s| row("Quick AI", s.destination(), "open"))
            .collect()
    }

    fn search_placeholder(&self, command: &StableCommandKey, action: &str) -> Option<&'static str> {
        (self.settings.is_ok() && command == &key() && action == "open")
            .then_some("Type a prompt, then select Send")
    }

    fn search_on_empty(&self) -> bool {
        self.settings.as_ref().is_ok_and(|s| s.chat)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        if cancelled() || limit == 0 {
            return Ok(vec![]);
        }
        let settings = self.settings.as_ref().map_err(|e| e.to_string())?;
        let prompt = query.trim();
        let session = self.session.lock().unwrap();
        let mut rows = vec![];
        if !prompt.is_empty() {
            if !valid_prompt(prompt) {
                return Err(format!("Enter up to {MAX_PROMPT} bytes of text"));
            }
            rows.push(row("Send as New Prompt", settings.destination(), "send"));
            if settings.chat && !session.turns.is_empty() {
                rows.push(row(
                    "Send Follow-up",
                    format!(
                        "Include {} previous turns · {}",
                        session.turns.len(),
                        settings.destination()
                    ),
                    "follow",
                ));
            }
            for entry in &mut rows {
                entry.payload.insert("prompt".into(), prompt.into());
            }
        } else if settings.chat && !session.turns.is_empty() {
            for (index, (question, _)) in session.turns.iter().enumerate().rev() {
                let mut entry = row(
                    &question.chars().take(100).collect::<String>(),
                    "View local answer".into(),
                    "view",
                );
                entry.payload.insert("index".into(), index.to_string());
                rows.push(entry);
            }
            rows.push(row(
                "Clear Chat",
                "Forget this conversation".into(),
                "clear",
            ));
        }
        rows.truncate(limit);
        for entry in &mut rows {
            entry
                .payload
                .insert("revision".into(), session.revision.to_string());
        }
        Ok(rows)
    }

    fn clear_session(&self) {
        let mut session = self.session.lock().unwrap();
        session.revision += 1;
        session.turns.clear();
    }

    fn execute(
        &self,
        command: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(command, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        command: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if cancelled() || command != &key() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if let Some(placeholder) = self.search_placeholder(command, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        self.run(action, payload, cancelled, transport::submit)
            .unwrap_or_else(|e| PluginActionOutcome::Error(e.into()))
    }
}

impl Ai {
    fn run(
        &self,
        action: &str,
        payload: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
        submit: impl FnOnce(&Settings, &Value, &dyn Fn() -> bool) -> Result<String, &'static str>,
    ) -> Result<PluginActionOutcome, &'static str> {
        let settings = self.settings.as_ref().map_err(|e| *e)?;
        if self.backend.is_session_locked() {
            self.clear_session();
            return Err("Session locked");
        }
        let detail = |markdown| PluginActionOutcome::PushDetail {
            title: "Quick AI".into(),
            markdown,
            metadata: vec![("Model".into(), settings.destination())],
        };
        let mut session = self.session.lock().unwrap();
        let revision = session.revision;
        if payload.get("revision").and_then(|s| s.parse().ok()) != Some(revision) {
            return Err("Conversation changed. Refresh the prompt.");
        }
        let mut messages = Vec::new();
        match action {
            "view" if settings.chat => {
                let index = payload
                    .get("index")
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or("Missing turn")?;
                let (question, answer) = session.turns.get(index).ok_or("Missing turn")?;
                return Ok(detail(format!("{question}\n\n{answer}")));
            }
            "clear" if settings.chat => {
                session.turns.clear();
                session.revision += 1;
                return Ok(PluginActionOutcome::Done {
                    hide_overlay: true,
                    hud: Some("Chat cleared".into()),
                    toast: None,
                });
            }
            "follow" if settings.chat && !session.turns.is_empty() => {
                for (question, answer) in &session.turns {
                    messages.push(json!({"role":"user","content":question}));
                    messages.push(json!({"role":"assistant","content":answer}));
                }
            }
            "send" => {}
            _ => return Err("Unknown Quick AI action"),
        }
        drop(session);
        let prompt = payload
            .get("prompt")
            .filter(|s| valid_prompt(s))
            .ok_or("Invalid prompt")?;
        messages.push(json!({"role":"user","content":prompt}));
        let body = json!({"model":settings.model,"stream":false,"messages":messages});
        let stale = || {
            cancelled()
                || self.backend.is_session_locked()
                || self.session.lock().unwrap().revision != revision
        };
        let answer = submit(settings, &body, &stale)?;
        if self.backend.is_session_locked() {
            self.clear_session();
            return Err("Session locked");
        }
        // A lock/clear during the request must never repopulate the session.
        let mut session = self.session.lock().unwrap();
        if cancelled() || session.revision != revision {
            return Err("Cancelled");
        }
        if settings.chat {
            if action == "send" {
                session.turns.clear();
            }
            if session.turns.len() == MAX_TURNS {
                session.turns.remove(0);
            }
            session.turns.push((prompt.clone(), answer.clone()));
            session.revision += 1;
        }
        Ok(detail(answer))
    }
}

#[cfg(test)]
mod tests;
