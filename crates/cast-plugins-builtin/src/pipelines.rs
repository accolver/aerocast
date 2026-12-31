//! Search builds recipes only. Clipboard access and transforms require activation.
use super::*;
use cast_platform::ClipboardTextPolicy;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const ID: &str = "builtin.pipelines";
const HINT: &str = "clipboard | format json | copy";
const SCREEN: &str = "screenshot | extract text | translate";
const MAX_BYTES: usize = 64 * 1024;
const EXAMPLES: &[&str] = &[
    HINT,
    SCREEN,
    "clipboard | base64 encode | copy",
    "clipboard | base64 decode | copy",
    "clipboard | url encode | copy",
    "clipboard | url decode | copy",
    "text hello world | url encode | copy",
];

struct Pipelines {
    backend: Arc<dyn PlatformBackend>,
    clipboard: cast_config::ClipboardConfig,
    saved: BTreeMap<String, String>,
    screen: Option<ScreenTranslation>,
    dev_enabled: bool,
}

struct ScreenTranslation {
    screenshots: Box<dyn BuiltinPlugin>,
    translate: Box<dyn BuiltinPlugin>,
}

impl ScreenTranslation {
    fn run(&self, cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
        // These are requests to copy, not writes. Only the final request reaches the daemon.
        let (text, concealed) = match self.screenshots.execute_cancellable(
            &StableCommandKey::new("builtin.screenshots", "ocr"),
            "run",
            &BTreeMap::new(),
            None,
            cancelled,
        ) {
            PluginActionOutcome::CopyToClipboard {
                text, concealed, ..
            } => (text, concealed),
            error @ PluginActionOutcome::Error(_) => return error,
            _ => return PluginActionOutcome::Error("Screen text unavailable".into()),
        };
        if cancelled() {
            return PluginActionOutcome::Error("Pipeline cancelled".into());
        }
        let payload =
            BTreeMap::from([("provider".into(), "offline".into()), ("text".into(), text)]);
        match self.translate.execute_cancellable(
            &StableCommandKey::new("builtin.translate", "translate"),
            "offline",
            &payload,
            None,
            cancelled,
        ) {
            PluginActionOutcome::CopyToClipboard { text, .. } if !cancelled() => {
                // Match screenshot clipboard policy (Linux cannot write concealed data).
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed,
                    hide_overlay: false,
                    hud: Some("Copied offline translation".into()),
                }
            }
            error @ PluginActionOutcome::Error(_) => error,
            _ => PluginActionOutcome::Error("Translation cancelled".into()),
        }
    }
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let screen = (config.is_plugin_enabled("builtin.screenshots")
        && config.is_plugin_enabled("builtin.translate")
        && !config.search.disabled_commands.iter().any(|id| {
            matches!(id.as_str(), "builtin.screenshots:ocr" | "builtin.translate:translate")
        }))
    .then(|| super::screenshots::plugin(config, backend.clone()))
    .filter(|screenshots| {
        screenshots.root_items().iter().any(|row| {
            row.stable_key.as_str() == "builtin.screenshots:ocr"
        })
    })
    .map(|screenshots| ScreenTranslation {
        screenshots,
        translate: super::translate::plugin(config, backend.clone()),
    });
    let dev_enabled = config.is_plugin_enabled("builtin.dev");
    let saved = config
        .plugin_overrides
        .get(ID)
        .into_iter()
        .flat_map(|settings| &settings.preferences)
        .filter(|(name, recipe)| {
            !matches!(name.as_str(), "" | "search" | "interactive")
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                && Recipe::parse(recipe, screen.is_some(), dev_enabled).is_ok()
        })
        .map(|(name, recipe)| (name.clone(), recipe.clone()))
        .collect();
    Box::new(Pipelines {
        backend,
        clipboard: config.clipboard.clone(),
        saved,
        screen,
        dev_enabled,
    })
}

enum Recipe<'a> {
    Screen,
    Text {
        literal: Option<&'a str>,
        operations: Vec<&'a str>,
    },
}

impl<'a> Recipe<'a> {
    fn parse(
        input: &'a str,
        screen_enabled: bool,
        dev_enabled: bool,
    ) -> Result<Self, &'static str> {
        if input.len() > 1024 || input.chars().any(char::is_control) {
            return Err("Use one line of up to 1024 bytes");
        }
        let mut stages = input.split('|').map(str::trim);
        let literal = match stages.next().unwrap_or_default() {
            "clipboard" => None,
            "screenshot" => {
                if !screen_enabled {
                    return Err("Screenshots and Translate must be available and enabled");
                }
                return match (stages.next(), stages.next(), stages.next(), stages.next()) {
                    (Some("extract text"), Some("translate"), None | Some("copy"), None) => {
                        Ok(Self::Screen)
                    }
                    _ => Err("Use screenshot | extract text | translate | copy"),
                };
            }
            source => Some(
                source
                    .strip_prefix("text ")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("Start with screenshot, clipboard or text followed by a value")?,
            ),
        };
        if !dev_enabled {
            return Err("Enable Developer Tools for text transforms");
        }
        if stages.next_back() != Some("copy") {
            return Err("End the pipeline with | copy");
        }
        let mut operations = Vec::new();
        for op in stages {
            if operations.len() == 8 {
                return Err("Use at most eight transforms");
            }
            match op {
                "format json" | "base64 encode" | "base64 decode" | "url encode" | "url decode" => {
                    operations.push(op)
                }
                _ => return Err("Use format json, base64 encode/decode or url encode/decode"),
            }
        }
        if operations.is_empty() {
            return Err("Add a transform before copy");
        }
        Ok(Self::Text {
            literal,
            operations,
        })
    }
}

fn row(id: &str, title: &str, description: &str, input: &str) -> CatalogEntry {
    let search = id == "search";
    let action = |id: &str, title: &str, shortcut: Option<&str>| ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: shortcut.map(str::to_owned),
        destructive: false,
        section: None,
    };
    let mut actions = vec![if search {
        action("search", "Open Pipelines", Some("Enter"))
    } else {
        action("run", "Run and Copy", Some("Enter"))
    }];
    if !search {
        if !input.trim_start().starts_with("screenshot") {
            actions.push(action(
                "preview",
                "Preview Result Without Copying",
                Some("Mod+Enter"),
            ));
        }
        actions.push(action("copy-recipe", "Copy Pipeline Recipe", None));
    }
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, id),
        title: title.into(),
        subtitle: Some(description.into()),
        category: "Pipeline".into(),
        keywords: vec!["pipeline".into(), "pipe".into()],
        priority: 10,
        icon: IconSpec::Symbol("workflow".into()),
        actions,
        payload: BTreeMap::new(),
    }
}

impl Pipelines {
    fn recipe<'a>(
        &'a self,
        key: &StableCommandKey,
        payload: &'a BTreeMap<String, String>,
    ) -> Result<(&'a str, Recipe<'a>), &'static str> {
        let input = match (key.plugin_id(), key.command_id()) {
            (Some(ID), Some("interactive")) if payload.len() == 1 => payload.get("recipe"),
            (Some(ID), Some(name)) => self.saved.get(name),
            _ => None,
        }
        .ok_or("Unknown pipeline")?;
        Ok((
            input,
            Recipe::parse(input, self.screen.is_some(), self.dev_enabled)?,
        ))
    }

    fn run_text(
        &self,
        literal: Option<&str>,
        operations: Vec<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, &'static str> {
        let check = || {
            if cancelled() || self.backend.is_session_locked() {
                return Err("Pipeline cancelled");
            }
            Ok(())
        };
        check()?;
        let mut value = if let Some(text) = literal {
            text.to_owned()
        } else {
            if !self.clipboard.enabled {
                return Err("Enable clipboard access to use the clipboard source");
            }
            let cancel_flag = Arc::new(AtomicBool::new(false));
            let done_flag = Arc::new(AtomicBool::new(false));
            let backend_for_policy = self.backend.clone();
            let cancel_for_policy = cancel_flag.clone();
            let policy = ClipboardTextPolicy {
                excluded_apps: self.clipboard.excluded_apps.clone(),
                max_bytes: MAX_BYTES.min(self.clipboard.max_item_mb.saturating_mul(1024 * 1024)),
                deadline: Instant::now() + Duration::from_secs(2),
                cancelled: Arc::new(move || {
                    cancel_for_policy.load(Ordering::Acquire)
                        || backend_for_policy.is_session_locked()
                }),
            };
            let caller = std::thread::current();
            let capture = std::thread::scope(|scope| {
                let backend_for_read = self.backend.clone();
                let done_for_read = done_flag.clone();
                let policy_ref = &policy;
                let handle = scope.spawn(move || {
                    let capture = backend_for_read
                        .read_filtered_text(policy_ref)
                        .filter(|capture| policy_ref.permits(capture));
                    done_for_read.store(true, Ordering::Release);
                    caller.unpark();
                    capture
                });
                while !done_flag.load(Ordering::Acquire) {
                    if cancelled() || self.backend.is_session_locked() {
                        cancel_flag.store(true, Ordering::Release);
                        break;
                    }
                    std::thread::park_timeout(Duration::from_millis(10));
                }
                handle.join().ok().flatten()
            });
            check()?;
            capture.ok_or("No eligible clipboard text available")?.text
        };
        for op in operations {
            check()?;
            value = super::dev::transform(op, &value).map_err(|_| "Pipeline transform failed")?;
            if value.len() > MAX_BYTES || value.contains('\0') {
                return Err("Pipeline output exceeds 64 KiB or contains NUL");
            }
        }
        check()?;
        Ok(value)
    }
}

impl BuiltinPlugin for Pipelines {
    fn manifest(&self) -> PluginManifest {
        let commands = self
            .root_items()
            .into_iter()
            .map(|entry| CommandContribution {
                id: entry.stable_key.command_id().unwrap_or_default().into(),
                title: entry.title,
                subtitle: entry.subtitle,
                mode: if entry.stable_key.command_id() == Some("search") {
                    CommandMode::View
                } else {
                    CommandMode::NoView
                },
                keywords: entry.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            })
            .collect();
        let mut manifest = builtin_manifest(
            ID,
            "Pipelines",
            "Chain local text transforms and copy the result",
            commands,
        );
        manifest.capabilities.clipboard_read = self.dev_enabled && self.clipboard.enabled;
        manifest.capabilities.clipboard_write = true;
        if let Some(screen) = &self.screen {
            manifest.capabilities.cross_plugin =
                vec!["builtin.screenshots".into(), "builtin.translate".into()];
            let mut tools = screen.screenshots.manifest().capabilities.exec_binaries;
            tools.retain(|tool| !matches!(tool.as_str(), "open" | "ksnip" | "swappy" | "mspaint.exe"));
            tools.push("apertium".into());
            manifest.capabilities.exec_binaries = tools;
        }
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut rows = vec![row("search", "Pipelines", HINT, "")];
        rows.extend(self.saved.iter().map(|(name, input)| {
            row(
                name,
                &name.replace(['-', '_'], " "),
                if input.trim_start().starts_with("screenshot") {
                    "Select a region, translate offline and copy"
                } else {
                    "Run saved pipeline and copy"
                },
                input,
            )
        }));
        rows
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &StableCommandKey::new(ID, "search") && action == "search").then_some(HINT)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
    ) -> bool {
        action == "run" && matches!(self.recipe(key, payload), Ok((_, Recipe::Screen)))
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        let interactive = |input: &str| {
            let mut entry = row("interactive", input, "Run pipeline and copy", input);
            entry.payload.insert("recipe".into(), input.into());
            entry
        };
        if query.trim().is_empty() {
            return Ok(EXAMPLES
                .iter()
                .filter(|input| {
                    Recipe::parse(input, self.screen.is_some(), self.dev_enabled).is_ok()
                })
                .take(limit)
                .map(|input| interactive(input))
                .collect());
        }
        Recipe::parse(query, self.screen.is_some(), self.dev_enabled)?;
        Ok(vec![interactive(query)])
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
        if let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        if !matches!(action, "run" | "copy-recipe" | "preview") {
            return PluginActionOutcome::Error("Unknown pipeline action".into());
        }
        let result = match self.recipe(key, payload) {
            Ok((input, _)) if action == "copy-recipe" => {
                if cancelled() || self.backend.is_session_locked() {
                    return PluginActionOutcome::Error("Pipeline cancelled".into());
                }
                return PluginActionOutcome::CopyToClipboard {
                    text: input.into(),
                    concealed: false,
                    hud: Some("Pipeline recipe copied".into()),
                    hide_overlay: true,
                };
            }
            Ok((_, Recipe::Screen)) if action == "preview" => Err("Screen preview unavailable"),
            Ok((_, Recipe::Screen)) => {
                let stopped = || cancelled() || self.backend.is_session_locked();
                if !stopped()
                    && let Some(screen) = &self.screen
                {
                    return screen.run(&stopped);
                }
                Err("Pipeline cancelled")
            }
            Ok((
                _,
                Recipe::Text {
                    literal,
                    operations,
                },
            )) => self.run_text(literal, operations, cancelled),
            Err(error) => Err(error),
        };
        match result {
            Ok(text) if action == "preview" => {
                let fence = files::code_fence(&text);
                PluginActionOutcome::PushDetail {
                    title: "Pipeline Result".into(),
                    markdown: format!("{fence}\n{text}\n{fence}"),
                    metadata: vec![("Bytes".into(), text.len().to_string())],
                }
            }
            Ok(text) => PluginActionOutcome::CopyToClipboard {
                text,
                concealed: false,
                hud: Some("Copied pipeline result".into()),
                hide_overlay: true,
            },
            Err(error) => PluginActionOutcome::Error(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{ClipboardCapture, ClipboardSensitivity, MockPlatformBackend, OsProfile};

    fn config() -> AeroCastConfig {
        AeroCastConfig::parse_for_profile(
            r#"
            [clipboard]
            enabled = true
            excluded-apps = ["blocked"]
            [plugins."builtin.pipelines".preferences]
            pretty-json = "clipboard | format json | copy"
            invalid = "clipboard | sh | copy"
            [hotkeys]
            "builtin.pipelines:pretty-json" = "mod-shift-j"
        "#,
            OsProfile::Macos,
        )
        .unwrap()
    }

    fn capture() -> ClipboardCapture {
        ClipboardCapture {
            text: r#"{"n":1}"#.into(),
            sensitivity: ClipboardSensitivity::Normal,
            source_app_id: Some("editor".into()),
            echo_nonce: None,
        }
    }

    #[test]
    fn saved_command_uses_current_clipboard_and_configured_recipe() {
        let config = config();
        let backend = Arc::new(MockPlatformBackend::default());
        let plugin = plugin(&config, backend.clone());
        let rows = plugin.root_items();
        assert_eq!(rows.len(), 2);
        let key = &rows[1].stable_key;
        assert_eq!(config.hotkeys[key.as_str()], "mod-shift-j");
        assert!(rows[1].payload.is_empty());
        *backend.clipboard_capture.lock().unwrap() = Some(capture());
        let forged =
            BTreeMap::from([("recipe".into(), "text other | base64 encode | copy".into())]);
        assert!(matches!(plugin.execute(key, "copy-recipe", &forged, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "clipboard | format json | copy"));
        assert!(matches!(plugin.execute(key, "preview", &forged, None),
            PluginActionOutcome::PushDetail { markdown, .. } if markdown.contains("\"n\": 1")));
        *backend.clipboard_capture.lock().unwrap() = Some(capture());
        let PluginActionOutcome::CopyToClipboard { text, .. } =
            plugin.execute(key, "run", &forged, None)
        else {
            panic!("expected a copy request");
        };
        assert!(text.contains('\n'));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({"n":1})
        );
        assert!(backend.clipboard.lock().unwrap().is_none());
        assert!(matches!(
            plugin.execute(key, "other", &forged, None),
            PluginActionOutcome::Error(_)
        ));
    }

    #[test]
    fn interactive_reads_require_eligible_text_and_opt_in() {
        let mut config = config();
        let backend = Arc::new(MockPlatformBackend::default());
        let enabled = plugin(&config, backend.clone());
        let row = enabled.search(HINT, 1, &|| false).unwrap().remove(0);
        let denied = |provider: &dyn BuiltinPlugin| {
            assert!(matches!(
                provider.execute(&row.stable_key, "run", &row.payload, None),
                PluginActionOutcome::Error(_)
            ));
        };
        for sample in [
            ClipboardCapture {
                source_app_id: None,
                ..capture()
            },
            ClipboardCapture {
                source_app_id: Some("BLOCKED".into()),
                ..capture()
            },
            ClipboardCapture {
                sensitivity: ClipboardSensitivity::Concealed,
                ..capture()
            },
        ] {
            *backend.clipboard_capture.lock().unwrap() = Some(sample);
            denied(enabled.as_ref());
        }
        *backend.clipboard_capture.lock().unwrap() = Some(capture());
        config.clipboard.enabled = false;
        denied(plugin(&config, backend.clone()).as_ref());
        *backend.locked.lock().unwrap() = true;
        denied(enabled.as_ref());
    }

    #[test]
    fn only_complete_local_recipes_are_runnable() {
        let plugin = plugin(&config(), Arc::new(MockPlatformBackend::default()));
        assert_eq!(plugin.search("", 2, &|| false).unwrap().len(), 2);
        assert!(plugin.search(HINT, 1, &|| true).unwrap().is_empty());
        for input in [
            "clipboard | format json",
            "clipboard | copy | copy",
            "clipboard | sh | copy",
            "screenshot | translate",
            "screenshot | extract text | send | copy",
            "screenshot | extract text | translate | copy | copy",
        ] {
            assert!(plugin.search(input, 1, &|| false).is_err());
        }
        let row = plugin
            .search(
                "text Hello | base64 encode | base64 decode | copy",
                1,
                &|| false,
            )
            .unwrap()
            .remove(0);
        assert!(
            matches!(plugin.execute(&row.stable_key, "run", &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "Hello")
        );
    }

    #[test]
    fn dismiss_only_for_valid_screen_actions_and_respect_disabled_providers() {
        // Match config()'s OCR-capable profile regardless of installed Windows tools.
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        });
        let mut cfg = config();
        cfg.plugin_overrides
            .get_mut(ID)
            .unwrap()
            .preferences
            .insert("screen".into(), SCREEN.into());
        let provider = plugin(&cfg, backend.clone());
        let key = StableCommandKey::new(ID, "screen");
        let empty = BTreeMap::new();
        let mut disabled = cfg.clone();
        disabled.search.disabled_commands.insert("builtin.screenshots:ocr".into());
        assert!(!plugin(&disabled, backend.clone()).dismiss_before_execute(&key, "run", &empty));
        assert!(provider.dismiss_before_execute(&key, "run", &empty));
        assert!(!provider.dismiss_before_execute(&key, "search", &empty));
        assert!(provider.manifest().capabilities.network_domains.is_empty());
        for recipe in [SCREEN, "screenshot|extract text|translate|copy"] {
            let row = provider.search(recipe, 1, &|| false).unwrap().remove(0);
            assert!(provider.dismiss_before_execute(&row.stable_key, "run", &row.payload));
            assert!(!provider.dismiss_before_execute(
                &StableCommandKey::new(ID, "pretty-json"),
                "run",
                &row.payload
            ));
            assert!(matches!(
                provider.execute_cancellable(&row.stable_key, "run", &row.payload, None, &|| true),
                PluginActionOutcome::Error(_)
            ));
        }
        *backend.locked.lock().unwrap() = true;
        assert!(matches!(
            provider.execute(&key, "run", &empty, None),
            PluginActionOutcome::Error(_)
        ));
        for id in ["builtin.screenshots", "builtin.translate"] {
            let mut disabled = cfg.clone();
            disabled
                .plugin_overrides
                .entry(id.into())
                .or_default()
                .enabled = false;
            let p = plugin(&disabled, backend.clone());
            assert!(p.search(SCREEN, 1, &|| false).is_err());
            assert!(!p.root_items().iter().any(|r| r.stable_key == key));
            assert!(!p.dismiss_before_execute(&key, "run", &empty));
        }
    }

    #[test]
    fn only_offline_translation_of_ocr_reaches_the_clipboard() {
        struct Stage(&'static str);
        impl BuiltinPlugin for Stage {
            fn manifest(&self) -> PluginManifest {
                builtin_manifest(self.0, "Test", "", vec![])
            }
            fn execute(
                &self,
                key: &StableCommandKey,
                action: &str,
                payload: &BTreeMap<String, String>,
                _: Option<&str>,
            ) -> PluginActionOutcome {
                assert_eq!(key.plugin_id(), Some(self.0));
                let text = if self.0 == "builtin.screenshots" {
                    assert_eq!(key.command_id(), Some("ocr"));
                    assert_eq!(action, "run");
                    assert!(payload.is_empty());
                    "hello"
                } else {
                    assert_eq!(key.command_id(), Some("translate"));
                    assert_eq!(action, "offline");
                    assert_eq!(payload["provider"], "offline");
                    assert_eq!(payload["text"], "hello");
                    "hola"
                };
                PluginActionOutcome::CopyToClipboard {
                    text: text.into(),
                    concealed: true,
                    hud: None,
                    hide_overlay: true,
                }
            }
        }
        let screen = ScreenTranslation {
            screenshots: Box::new(Stage("builtin.screenshots")),
            translate: Box::new(Stage("builtin.translate")),
        };
        assert!(
            matches!(screen.run(&|| false), PluginActionOutcome::CopyToClipboard { text, concealed: true, hide_overlay: false, .. } if text == "hola")
        );
    }

    #[test]
    fn clipboard_read_propagates_cancellation_into_policy() {
        struct SlowClipboardBackend {
            inner: MockPlatformBackend,
            saw_cancel: Arc<AtomicBool>,
        }
        impl PlatformBackend for SlowClipboardBackend {
            fn profile(&self) -> OsProfile {
                self.inner.profile()
            }
            fn capabilities(&self) -> cast_platform::BackendCapabilities {
                self.inner.capabilities()
            }
            fn discover_apps(
                &self,
            ) -> Result<Vec<cast_platform::InstalledApp>, cast_platform::PlatformError>
            {
                self.inner.discover_apps()
            }
            fn launch_app(
                &self,
                app: &cast_platform::InstalledApp,
            ) -> Result<(), cast_platform::PlatformError> {
                self.inner.launch_app(app)
            }
            fn open_url_or_path(&self, target: &str) -> Result<(), cast_platform::PlatformError> {
                self.inner.open_url_or_path(target)
            }
            fn frontmost_app(&self) -> Option<cast_platform::FrontmostApp> {
                self.inner.frontmost_app()
            }
            fn read_filtered_text(&self, policy: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(1) {
                    if !policy.live() {
                        self.saw_cancel.store(true, Ordering::Release);
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Some(capture())
            }
            fn write_clipboard(
                &self,
                text: &str,
                concealed: bool,
                echo_nonce: [u8; 16],
            ) -> Result<(), cast_platform::PlatformError> {
                self.inner.write_clipboard(text, concealed, echo_nonce)
            }
            fn paste_to_origin_app(
                &self,
                expected: &cast_platform::FrontmostApp,
                text: &str,
                echo_nonce: [u8; 16],
            ) -> Result<cast_platform::PasteOutcome, cast_platform::PlatformError> {
                self.inner.paste_to_origin_app(expected, text, echo_nonce)
            }
            fn is_session_locked(&self) -> bool {
                self.inner.is_session_locked()
            }
        }

        let saw_cancel = Arc::new(AtomicBool::new(false));
        let backend = Arc::new(SlowClipboardBackend {
            inner: MockPlatformBackend::default(),
            saw_cancel: saw_cancel.clone(),
        });
        let provider = plugin(&config(), backend);
        let row = provider.search(HINT, 1, &|| false).unwrap().remove(0);
        let start = Instant::now();
        let outcome =
            provider.execute_cancellable(&row.stable_key, "run", &row.payload, None, &|| {
                start.elapsed() >= Duration::from_millis(30)
            });
        assert!(matches!(outcome, PluginActionOutcome::Error(_)));
        assert!(saw_cancel.load(Ordering::Acquire));
        assert!(start.elapsed() < Duration::from_millis(500));
    }
}
