//! Only an activated result may start a translator. Never retry with another provider.
use super::*;
use cast_platform::ClipboardTextPolicy;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const ID: &str = "builtin.translate";
const MAX_INPUT: usize = 16 * 1024;
const MAX_OUTPUT: usize = 128 * 1024;
const HINT: &str = "Type or paste text, or use a copied selection";

struct Translate {
    backend: Arc<dyn PlatformBackend>,
    clipboard: cast_config::ClipboardConfig,
    source: String,
    target: String,
    endpoint: Option<Result<Url, &'static str>>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let pref = |key: &str| config.plugin_overrides.get(ID)?.preferences.get(key);
    Box::new(Translate {
        backend,
        clipboard: config.clipboard.clone(),
        source: pref("source").cloned().unwrap_or_else(|| "en".into()),
        target: pref("target").cloned().unwrap_or_else(|| "es".into()),
        endpoint: pref("endpoint").map(|s| endpoint(s)),
    })
}

fn endpoint(raw: &str) -> Result<Url, &'static str> {
    const INVALID: &str =
        "Use a LibreTranslate HTTPS origin without credentials, or HTTP on loopback";
    let mut url = Url::parse(raw).map_err(|_| INVALID)?;
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain("localhost")) => true,
        _ => false,
    };
    if !url.has_host()
        || !(url.scheme() == "https" || local && url.scheme() == "http")
        || raw.contains(['@', '\\'])
        || raw.chars().any(char::is_whitespace)
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "/" | "/translate")
    {
        return Err(INVALID);
    }
    url.set_path("/translate");
    Ok(url)
}

fn language(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.bytes().all(|c| c.is_ascii_lowercase())
}

fn entry(action: &str, title: String, subtitle: String) -> CatalogEntry {
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, "translate"),
        plugin_id: PluginId::new(ID),
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: title.clone(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        title,
        subtitle: Some(subtitle),
        keywords: vec!["language".into(), "translation".into(), "selection".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("languages".into()),
        payload: BTreeMap::new(),
    }
}

impl Translate {
    fn copied_selection(&self, cancelled: &dyn Fn() -> bool) -> Option<String> {
        if !self.clipboard.enabled || self.backend.is_session_locked() || cancelled() {
            return None;
        }
        let backend = Arc::clone(&self.backend);
        let policy = ClipboardTextPolicy {
            excluded_apps: self.clipboard.excluded_apps.clone(),
            max_bytes: MAX_INPUT.min(self.clipboard.max_item_mb.saturating_mul(1024 * 1024)),
            deadline: Instant::now() + Duration::from_millis(500),
            cancelled: Arc::new(move || backend.is_session_locked()),
        };
        let capture = self.backend.read_filtered_text(&policy)?;
        if cancelled() || !policy.permits(&capture) || self.backend.is_session_locked() {
            return None;
        }
        Some(capture.text)
    }

    fn translate(
        &self,
        action: &str,
        text: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, &'static str> {
        if !language(&self.source) || !language(&self.target) || self.source == self.target {
            return Err(
                "Configure different source and target language codes in builtin.translate",
            );
        }
        if text.len() > MAX_INPUT || text.trim().is_empty() || text.contains('\0') {
            return Err("Enter up to 16 KiB of plain text");
        }
        let output = match action {
            "offline" => {
                let mut cmd = Command::new("apertium");
                cmd.args([
                    "-u",
                    "-f",
                    "txt",
                    &format!("{}-{}", self.source, self.target),
                ]);
                let bytes = run(cmd, text.as_bytes(), cancelled).map_err(
                    |_| "Offline translation failed. Install Apertium and the language pair.",
                )?;
                String::from_utf8(bytes).map_err(|_| "Invalid offline translation")?
            }
            "send" => {
                let url = self
                    .endpoint
                    .as_ref()
                    .ok_or("No LibreTranslate endpoint configured")?
                    .as_ref()
                    .map_err(|e| *e)?;
                let body = serde_json::json!({
                    "q": text, "source": self.source, "target": self.target, "format": "text"
                })
                .to_string();
                let mut cmd = Command::new("curl");
                // Disable curlrc, proxies, URL expansion and redirects. Keep the body off argv.
                cmd.args([
                    "-q",
                    "--silent",
                    "--globoff",
                    "--noproxy",
                    "*",
                    "--max-time",
                    "8",
                    "--header",
                    "Content-Type: application/json",
                    "--data-binary",
                    "@-",
                    "--write-out",
                    "\n%{http_code}",
                    "--url",
                    url.as_str(),
                ]);
                let bytes = run(cmd, body.as_bytes(), cancelled).map_err(
                    |_| "LibreTranslate failed. Check curl and the configured endpoint.",
                )?;
                decode(&bytes)?
            }
            _ => return Err("Unknown translation action"),
        };
        if output.trim().is_empty() || output.contains('\0') {
            return Err("No usable translation returned");
        }
        Ok(output)
    }
}

fn decode(bytes: &[u8]) -> Result<String, &'static str> {
    let body = bytes
        .strip_suffix(b"\n200")
        .ok_or("LibreTranslate request failed")?;
    #[derive(serde::Deserialize)]
    struct Response {
        #[serde(rename = "translatedText")]
        text: String,
    }
    serde_json::from_slice::<Response>(body)
        .map(|r| r.text)
        .map_err(|_| "Invalid LibreTranslate response")
}

impl BuiltinPlugin for Translate {
    fn manifest(&self) -> PluginManifest {
        let root = entry("search", "Translate Text".into(), HINT.into());
        let mut manifest = builtin_manifest(
            ID,
            "Translate",
            HINT,
            vec![CommandContribution {
                id: "translate".into(),
                title: root.title,
                subtitle: root.subtitle,
                keywords: root.keywords,
                mode: CommandMode::View,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.capabilities.clipboard_read = self.clipboard.enabled;
        manifest.capabilities.clipboard_write = true;
        manifest.capabilities.exec_binaries.push("apertium".into());
        if let Some(Ok(url)) = &self.endpoint {
            manifest.capabilities.exec_binaries.push("curl".into());
            if let Some(host) = url.host_str() {
                manifest.capabilities.network_domains.push(host.into());
            }
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![entry("search", "Translate Text".into(), HINT.into())]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &StableCommandKey::new(ID, "translate") && action == "search").then_some(HINT)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        let (label, text) = if query.is_empty() {
            let Some(text) = self.copied_selection(cancelled) else {
                return Ok(vec![]);
            };
            ("Copied selection", text)
        } else {
            ("Entered text", query.to_owned())
        };
        if cancelled() || text.trim().is_empty() {
            return Ok(vec![]);
        }
        if text.len() > MAX_INPUT || text.contains('\0') {
            return Err("Enter up to 16 KiB of plain text".into());
        }
        let pair = format!("{} → {}", self.source, self.target);
        let preview: String = text
            .chars()
            .take(80)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let subtitle = format!("{label} ({} bytes): {preview}", text.len());
        let row = |action: &str, title: String| {
            let paste_title = title.replace("& copy", "& paste");
            let mut row = entry(action, title, subtitle.clone());
            let mut paste = result_action(&format!("{action}-paste"), &paste_title);
            paste.shortcut = Some("Mod+Enter".into());
            row.actions.extend([paste, result_action("copy-source", "Copy Original Text")]);
            row.payload.insert("text".into(), text.clone());
            row.payload.insert("provider".into(), action.into());
            row
        };
        let mut rows = vec![row(
            "offline",
            format!("Translate offline & copy · {pair} · Apertium"),
        )];
        if limit > 1
            && let Some(endpoint) = &self.endpoint
        {
            match endpoint {
                Ok(url) => rows.push(row(
                    "send",
                    format!(
                        "Send to {} & copy · {pair}",
                        url.origin().ascii_serialization()
                    ),
                )),
                Err(reason) => rows[0].subtitle = Some(format!("{reason} · {subtitle}")),
            }
        }
        Ok(rows)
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

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() || key != &StableCommandKey::new(ID, "translate") {
            return PluginActionOutcome::Error("Translation cancelled".into());
        }
        if let Some(hint) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: hint.into(),
            };
        }
        let Some(provider @ ("offline" | "send")) = payload.get("provider").map(String::as_str) else {
            return PluginActionOutcome::Error("Translation unavailable".into());
        };
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Translation unavailable".into());
        }
        let text = payload.get("text").map_or("", String::as_str);
        let stale = || cancelled() || self.backend.is_session_locked();
        if action == "copy-source" && !stale() && !text.is_empty() && text.len() <= MAX_INPUT {
            return PluginActionOutcome::CopyToClipboard {
                text: text.to_owned(),
                concealed: true,
                hud: Some("Original text copied".into()),
                hide_overlay: true,
            };
        }
        let paste = action.strip_suffix("-paste") == Some(provider);
        if !paste && action != provider {
            return PluginActionOutcome::Error("Translation unavailable".into());
        }
        match self.translate(provider, text, &stale) {
            Ok(_) if stale() => PluginActionOutcome::Error("Translation cancelled".into()),
            Ok(text) if paste => PluginActionOutcome::PasteToOrigin {
                text,
                hud: None,
                hide_overlay: true,
            },
            Ok(text) => {
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: true,
                    hud: Some("Translation copied".into()),
                    hide_overlay: true,
                }
            }
            Err(reason) => PluginActionOutcome::Error(reason.into()),
        }
    }
}

// Bound both pipes and lifetime, including children of Apertium's shell pipeline.
pub(super) fn run(
    mut cmd: Command,
    input: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<Vec<u8>> {
    use std::io::Error;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        if cancelled() { return Err(Error::other("cancelled")); }
        let mut cmd = tokio::process::Command::from(cmd);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.kill_on_drop(true).spawn()?;
        #[cfg(unix)]
        let group = child.id().and_then(|pid| rustix::process::Pid::from_raw(pid as i32));
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut output = vec![];
        let mut reaped = false;
        let result = tokio::select! {
            res = async {
                let write = async move {
                    if cancelled() { return Err(Error::other("cancelled")); }
                    stdin.write_all(input).await
                };
                let mut reader = stdout.take(MAX_OUTPUT as u64 + 1);
                tokio::try_join!(write, reader.read_to_end(&mut output))?;
                if output.len() > MAX_OUTPUT {
                    return Err(Error::other("translation failed"));
                }
                let status = child.wait().await?;
                reaped = true;
                if !status.success() {
                    return Err(Error::other("translation failed"));
                }
                Ok(output)
            } => res,
            _ = tokio::time::sleep(Duration::from_secs(10)) => Err(Error::other("timeout")),
            _ = async { while !cancelled() { tokio::time::sleep(Duration::from_millis(25)).await; } } => Err(Error::other("cancelled")),
        };
        if !reaped && child.id().is_some() {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill().await;
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{ClipboardCapture, ClipboardSensitivity, MockPlatformBackend};

    fn config() -> AeroCastConfig {
        AeroCastConfig::default_for_profile(cast_platform::OsProfile::current_default())
    }

    #[test]
    fn only_accept_bare_origins_or_translate_paths() {
        for bad in [
            "http://example.org",
            "http://localhost.example.org",
            "file:///translate",
            "https://key@example.org",
            "https://example.org/translate?api_key=secret",
            "https://example.org/#secret",
            "https://example.org/secret",
        ] {
            assert!(endpoint(bad).is_err());
        }
        assert_eq!(
            endpoint("http://[::1]:5000").unwrap().as_str(),
            "http://[::1]:5000/translate"
        );
        assert_eq!(
            endpoint("https://example.org/translate").unwrap().path(),
            "/translate"
        );
        assert!(!language("--help"));
        assert!(!language("es;"));
    }

    #[test]
    fn only_offer_filtered_copied_text_in_the_empty_view() {
        let backend = Arc::new(MockPlatformBackend::default());
        let set = |sensitivity| {
            *backend.clipboard_capture.lock().unwrap() = Some(ClipboardCapture {
                text: "selected".into(),
                sensitivity,
                source_app_id: Some("editor".into()),
                echo_nonce: None,
            });
        };
        set(ClipboardSensitivity::Normal);
        let mut cfg = config();
        let rows = |cfg: &AeroCastConfig| {
            plugin(cfg, backend.clone())
                .search("", 10, &|| false)
                .unwrap()
        };
        assert!(rows(&cfg).is_empty());
        cfg.clipboard.enabled = true;
        cfg.clipboard.excluded_apps.push("EDITOR".into());
        assert!(rows(&cfg).is_empty());
        cfg.clipboard.excluded_apps.clear();
        set(ClipboardSensitivity::Concealed);
        assert!(rows(&cfg).is_empty());
        set(ClipboardSensitivity::Normal);
        let results = rows(&cfg);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].payload["text"], "selected");
        assert_eq!(results[0].payload["provider"], "offline");
        *backend.locked.lock().unwrap() = true;
        assert!(rows(&cfg).is_empty());
    }

    #[test]
    fn never_copy_error_bodies_or_redirects() {
        assert!(decode(b"{\"translatedText\":\"bad\"}\n302").is_err());
        assert!(decode(b"{\"error\":\"bad\"}\n200").is_err());
        assert_eq!(
            decode(b"{\"translatedText\":\"hola\"}\n200").unwrap(),
            "hola"
        );
    }

    #[cfg(unix)]
    #[test]
    fn process_receives_text_on_stdin_and_output_is_bounded() {
        let input = b"--help\n$HOME";
        assert_eq!(run(Command::new("cat"), input, &|| false).unwrap(), input);
        assert!(run(Command::new("cat"), &vec![0; MAX_OUTPUT + 1], &|| false).is_err());
        assert!(run(Command::new("cat"), input, &|| true).is_err());
    }

    #[test]
    fn only_explicit_send_posts_to_configured_loopback() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut cfg = config();
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert(
                "endpoint".into(),
                format!("http://{}", listener.local_addr().unwrap()),
            );
        let p = plugin(&cfg, Arc::new(MockPlatformBackend::default()));
        let text = "hello \"world\"\n🌍";
        assert!(p.search(text, 10, &|| true).unwrap().is_empty());
        assert!(p.search(text, 0, &|| false).unwrap().is_empty());
        let rows = p.search(text, 10, &|| false).unwrap();
        assert_eq!(rows[0].payload["provider"], "offline");
        let row = &rows[1];
        assert!(row.title.contains("127.0.0.1"));
        assert!(matches!(
            p.execute(&row.stable_key, "send-paste", &rows[0].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "copy-source", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text: source, concealed: true, .. } if source == text
        ));
        assert!(matches!(
            p.execute(&row.stable_key, "send", &rows[0].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            p.execute_cancellable(&row.stable_key, "send", &row.payload, None, &|| true),
            PluginActionOutcome::Error(_)
        ));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        if Command::new("curl")
            .args(["-q", "--version"])
            .output()
            .is_err()
        {
            return;
        }
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut conn = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            };
            conn.set_nonblocking(false).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut headers = reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty());
            assert_eq!(headers.next().unwrap(), "POST /translate HTTP/1.1");
            let length = headers
                .filter_map(|h| {
                    h.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .last()
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                serde_json::json!({"q": text, "source":"en", "target":"es", "format":"text"})
            );
            conn.write_all(
                b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"translatedText\":\"hola\"}",
            )
            .unwrap();
        });
        let outcome = p.execute(&row.stable_key, "send", &row.payload, None);
        server.join().unwrap();
        assert!(
            matches!(outcome, PluginActionOutcome::CopyToClipboard { text, concealed: true, .. } if text == "hola")
        );
    }

    #[test]
    fn allow_apps_does_not_block_other_apps_and_session_lock_enforced() {
        let backend = Arc::new(MockPlatformBackend::default());
        *backend.clipboard_capture.lock().unwrap() = Some(ClipboardCapture {
            text: "hello".into(),
            sensitivity: ClipboardSensitivity::Normal,
            source_app_id: Some("editor".into()),
            echo_nonce: None,
        });
        let mut cfg = config();
        cfg.clipboard.enabled = true;
        cfg.clipboard.allow_apps.push("other-app".into());
        cfg.plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences
            .insert("endpoint".into(), "https://libre.example.org".into());

        let p = plugin(&cfg, backend.clone());
        let manifest = p.manifest();
        assert!(manifest.capabilities.clipboard_read);
        assert!(manifest.capabilities.clipboard_write);
        assert!(manifest.capabilities.exec_binaries.contains(&"apertium".into()));
        assert!(manifest.capabilities.exec_binaries.contains(&"curl".into()));
        assert!(
            manifest
                .capabilities
                .network_domains
                .contains(&"libre.example.org".into())
        );

        let rows = p.search("", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].payload["text"], "hello");

        *backend.locked.lock().unwrap() = true;
        assert!(p.search("typed", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            p.execute(&rows[0].stable_key, "offline", &rows[0].payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
}
