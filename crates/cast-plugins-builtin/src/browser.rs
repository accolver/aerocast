//! On-demand WebExtension searches. Only the companion ever sees target URLs.
use super::*;
use cast_plugin_api::{PreferenceKind, PreferenceSpec};
use serde_json::{Value, json};

const ID: &str = "builtin.browser";
const TITLE: &str = "Search Browser";
const SOURCES: [&str; 3] = ["tabs", "bookmarks", "history"];
const OFFLINE: &str = "Connect the AeroCast browser companion and grant the selected permissions";

struct Browser {
    sources: Vec<&'static str>,
    #[cfg(unix)]
    directory: Option<PathBuf>,
    backend: Arc<dyn PlatformBackend>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let settings = config.plugin_overrides.get(ID).filter(|s| s.enabled);
    let sources = SOURCES
        .into_iter()
        .filter(|name| {
            cfg!(any(target_os = "linux", target_os = "macos", windows))
                && settings
                    .and_then(|s| s.preferences.get(*name))
                    .is_some_and(|v| v == "true")
        })
        .collect();
    Box::new(Browser {
        sources,
        #[cfg(unix)]
        directory: dirs::home_dir().map(|h| h.join(".aerocast-browser")),
        backend,
    })
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }
}

// Only accept capability names, never presentation strings or targets from the bridge.
const SECONDARY: &[(&str, &str, &str)] = &[
    ("copy_url", "Copy URL", "Copied URL"),
    ("copy_markdown", "Copy as Markdown Link", "Copied Markdown link"),
    ("copy_title", "Copy Title", "Copied title"),
    ("bookmark", "Add Bookmark", "Bookmark added"),
    ("reload", "Reload Tab", "Tab reloaded"),
    ("pin", "Pin Tab", "Tab pinned"),
    ("unpin", "Unpin Tab", "Tab unpinned"),
    ("mute", "Mute Tab", "Tab muted"),
    ("unmute", "Unmute Tab", "Tab unmuted"),
];

fn supports(source: &str, op: &str) -> bool {
    match op {
        "copy_url" | "copy_markdown" | "copy_title" => true,
        "bookmark" => matches!(source, "history" | "tabs"),
        "switch" | "reload" | "pin" | "unpin" | "mute" | "unmute" => source == "tabs",
        "open" => matches!(source, "bookmarks" | "history"),
        _ => false,
    }
}

fn command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: None,
        keywords: SOURCES.map(String::from).to_vec(),
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("globe".into()),
        actions: vec![action("search", TITLE)],
        payload: BTreeMap::new(),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Browser {
    #[cfg(unix)]
    fn request(&self, request: Value, cancelled: &dyn Fn() -> bool) -> Option<Value> {
        use std::io::{ErrorKind, Read, Write};
        use std::os::unix::{fs::MetadataExt, net::UnixStream};
        use std::time::{Duration, Instant};

        let dir = self.directory.as_ref()?;
        let meta = dir.symlink_metadata().ok()?;
        if !meta.is_dir()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || cancelled()
        {
            return None;
        }
        let mut stream = UnixStream::connect(dir.join("bridge.sock")).ok()?;
        stream
            .set_write_timeout(Some(Duration::from_millis(200)))
            .ok()?;
        stream
            .set_read_timeout(Some(Duration::from_millis(50)))
            .ok()?;
        writeln!(stream, "{request}").ok()?;
        let start = Instant::now();
        let mut reply = Vec::new();
        let mut buf = [0; 8192];
        while !cancelled() && start.elapsed() < Duration::from_secs(2) {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => reply.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(_) => return None,
            }
            if reply.len() > 256 * 1024 {
                return None;
            }
        }
        if cancelled() || start.elapsed() >= Duration::from_secs(2) {
            return None;
        }
        serde_json::from_slice(&reply).ok()
    }

    #[cfg(windows)]
    fn request(&self, request: Value, cancelled: &dyn Fn() -> bool) -> Option<Value> {
        use std::sync::mpsc::{RecvTimeoutError, sync_channel};
        use std::time::Duration;

        if cancelled() {
            return None;
        }
        let payload = serde_json::to_vec(&request).ok()?;
        // Plugin callbacks may already run inside Tokio. Keep the runtime on a
        // scoped worker, polling the non-Send cancellation/lock check here.
        std::thread::scope(|scope| {
            let (tx, rx) = sync_channel(1);
            let (cancel, stop) = tokio::sync::oneshot::channel::<()>();
            std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_io()
                        .enable_time()
                        .build()
                    else {
                        return;
                    };
                    let reply = runtime.block_on(async {
                        tokio::select! {
                            biased;
                            _ = stop => None,
                            reply = cast_ipc::browser::request(&payload) => reply.ok(),
                        }
                    });
                    let _ = tx.send(reply);
                })
                .ok()?;
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Some(reply)) if !cancelled() => return serde_json::from_slice(&reply).ok(),
                    Err(RecvTimeoutError::Timeout) if !cancelled() => continue,
                    _ => {
                        drop(cancel);
                        return None;
                    }
                }
            }
        })
    }

    #[cfg(not(any(unix, windows)))]
    fn request(&self, _: Value, _: &dyn Fn() -> bool) -> Option<Value> {
        None
    }

    fn row(&self, item: &Value) -> Option<CatalogEntry> {
        let source = item["source"].as_str()?;
        let id = item["id"].as_str()?;
        let host = item["host"].as_str()?;
        if !self.sources.contains(&source)
            || !valid_id(id)
            || host.len() > 255
            || !host.is_ascii()
            || url::Host::parse(host).ok()?.to_string() != host
        {
            return None;
        }
        let title = item["title"].as_str()?.trim();
        if title.chars().count() > 200 || title.contains(char::is_control) {
            return None;
        }
        let lower = title.to_ascii_lowercase();
        let title = if title.is_empty() || title.contains("://") || lower.contains(&format!("{host}/")) {
            host
        } else {
            title
        };
        let (label, primary) = match source {
            "tabs" => ("Tab", action("switch", "Switch to Tab")),
            "bookmarks" => ("Bookmark", action("open", "Open Bookmark")),
            "history" => ("History", action("open", "Open in New Tab")),
            _ => return None,
        };
        let mut actions = vec![primary];
        if let Some(ops) = item["ops"].as_array() {
            for &(id, title, _) in SECONDARY {
                if supports(source, id) && ops.iter().any(|op| op == id) {
                    actions.push(ActionNode {
                        shortcut: (id == "copy_url").then(|| "Mod+Enter".into()),
                        section: Some(if id.starts_with("copy_") { "Copy" } else { "Browser" }.into()),
                        ..action(id, title)
                    });
                }
            }
        }
        Some(CatalogEntry {
            title: title.into(),
            subtitle: Some(format!("{label} · {host}")),
            actions,
            payload: BTreeMap::from([("source".into(), source.into()), ("id".into(), id.into())]),
            ..command()
        })
    }
}

impl BuiltinPlugin for Browser {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Browser",
            "Search enabled browser sources",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: command().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.preferences = SOURCES
            .into_iter()
            .map(|name| PreferenceSpec {
                name: name.into(),
                title: format!("Search browser {name}"),
                description: "Requires permission in the AeroCast browser companion".into(),
                kind: PreferenceKind::Checkbox,
                required: false,
                default_value: Some("false".into()),
            })
            .collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if self.sources.is_empty() {
            return vec![];
        }
        vec![CatalogEntry {
            subtitle: Some(self.sources.join(" · ")),
            keywords: self.sources.iter().map(|s| s.to_string()).collect(),
            ..command()
        }]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (!self.sources.is_empty() && key.as_str() == "builtin.browser:search" && action == "search")
            .then_some("Search browser by title or URL…")
    }

    fn search_on_empty(&self) -> bool {
        !self.sources.is_empty()
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.sources.is_empty()
            || limit == 0
            || cancelled()
            || self.backend.is_session_locked()
        {
            return Ok(vec![]);
        }
        if query.len() > 1024 || query.contains(char::is_control) {
            return Err("Enter a shorter browser search without control characters".into());
        }
        let limit = limit.min(50);
        let request =
            json!({"op":"search", "sources":self.sources, "query":query.trim(), "limit":limit});
        let stale = || cancelled() || self.backend.is_session_locked();
        let response = match self.request(request, &stale) {
            Some(response) => response,
            None if self.backend.is_session_locked() => return Ok(vec![]),
            None => return Err(OFFLINE.into()),
        };
        if self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        Ok(response["rows"]
            .as_array()
            .ok_or(OFFLINE)?
            .iter()
            .filter_map(|v| self.row(v))
            .take(limit)
            .collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session locked".into());
        }
        if payload.is_empty()
            && let Some(hint) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: hint.into(),
            };
        }
        let stale = || cancelled() || self.backend.is_session_locked();
        if key.as_str() == "builtin.browser:search"
            && let (Some(source), Some(id)) = (payload.get("source"), payload.get("id"))
            && self.sources.contains(&source.as_str())
            && valid_id(id)
            && supports(source, action)
            && self
                .request(json!({"op": action, "source":source, "id":id}), &stale)
                .is_some_and(|r| r["ok"] == true)
        {
            if stale() {
                return PluginActionOutcome::Error("Browser action interrupted".into());
            }
            return PluginActionOutcome::Done {
                hide_overlay: true,
                hud: SECONDARY
                    .iter()
                    .find(|(id, _, _)| *id == action)
                    .map(|(_, _, message)| (*message).into()),
                toast: None,
            };
        }
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session locked".into());
        }
        PluginActionOutcome::Error("Browser result unavailable. Search again.".into())
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;
    #[cfg(unix)]
    use std::io::{BufRead, BufReader, Write};
    #[cfg(unix)]
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    #[test]
    fn browser_actions_use_only_known_capabilities_and_keep_urls_out_of_rows() {
        let browser = Browser {
            sources: SOURCES.to_vec(),
            #[cfg(unix)]
            directory: None,
            backend: Arc::new(MockPlatformBackend::default()),
        };
        let id = "0123456789abcdef0123456789abcdef";
        for (source, expected) in [
            ("history", vec!["open", "copy_url", "copy_markdown", "bookmark"]),
            ("bookmarks", vec!["open", "copy_url", "copy_markdown"]),
            ("tabs", vec!["switch", "copy_url", "copy_markdown", "bookmark", "reload", "pin", "unmute"]),
        ] {
            let row = browser.row(&json!({
                "source":source, "id":id, "host":"example.org",
                "title":"https://example.org/private", "url":"https://example.org/private",
                "ops":["reload","copy_url","pin","unmute","copy_markdown","bookmark","delete","private"]
            })).unwrap();
            assert_eq!(row.title, "example.org");
            assert_eq!(row.payload, BTreeMap::from([("source".into(), source.into()), ("id".into(), id.into())]));
            assert_eq!(row.actions.iter().map(|a| a.id.0.as_str()).collect::<Vec<_>>(), expected);
            assert_eq!(row.actions[1].shortcut.as_deref(), Some("Mod+Enter"));
        }
    }

    #[test]
    fn opt_in_is_per_source_and_requires_enabled_plugin() {
        let backend = Arc::new(MockPlatformBackend::default());
        let mut config = AeroCastConfig::default_for_profile(backend.profile());
        assert!(plugin(&config, backend.clone()).root_items().is_empty());
        let settings = config.plugin_overrides.entry(ID.into()).or_default();
        settings.preferences.insert("history".into(), "yes".into());
        settings.preferences.insert("tabs".into(), "true".into());
        let browser = plugin(&config, backend.clone());
        assert_eq!(browser.root_items()[0].keywords, ["tabs"]);
        assert!(browser.search_on_empty());
        config.plugin_overrides.get_mut(ID).unwrap().enabled = false;
        assert!(!plugin(&config, backend).search_on_empty());
    }

    #[cfg(unix)]
    #[test]
    fn private_bridge_filters_rows_and_routes_only_opaque_switches() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let backend = Arc::new(MockPlatformBackend::default());
        let browser = Browser {
            sources: vec!["tabs"],
            directory: Some(dir.path().into()),
            backend: backend.clone(),
        };
        let socket = UnixListener::bind(dir.path().join("bridge.sock")).unwrap();
        let id = "0123456789abcdef0123456789abcdef";
        let host = std::thread::spawn(move || {
            for op in ["search", "switch"] {
                let (mut stream, _) = socket.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["op"], op);
                if op == "search" {
                    assert_eq!(request["sources"], json!(["tabs"]));
                    let rows = json!({"rows":[
                        {"source":"history","id":id,"host":"example.org","title":"disabled"},
                        {"source":"tabs","id":id,"host":"user@example.org","title":"bad"},
                        {"source":"tabs","id":id,"host":"example.org","title":"Live"}
                    ]});
                    write!(stream, "{rows}").unwrap();
                } else {
                    assert_eq!(request, json!({"op":"switch","source":"tabs","id":id}));
                    stream.write_all(br#"{"ok":true}"#).unwrap();
                }
            }
        });
        assert!(browser.search("", 1, &|| true).unwrap().is_empty());
        let rows = browser.search("", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.title, "Live");
        assert!(matches!(
            browser.execute(&row.stable_key, "open", &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            browser.execute(&row.stable_key, "switch", &row.payload, None),
            PluginActionOutcome::Done { .. }
        ));
        host.join().unwrap();

        *backend.locked.lock().unwrap() = true;
        assert!(browser.search("", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            browser.execute(&row.stable_key, "switch", &row.payload, None),
            PluginActionOutcome::Error(msg) if msg == "Session locked"
        ));
    }
}
