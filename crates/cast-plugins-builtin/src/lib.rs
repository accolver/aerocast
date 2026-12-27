#![forbid(unsafe_code)]

//! Tier-0 Built-In Plugins dogfooding `cast-plugin-api`:
//! - `builtin.apps`: OS application launcher
//! - `builtin.calc`: Live inline calculator, unit & base converter
//! - `builtin.quicklinks`: Parameterized URL & local path quicklinks
//! - `builtin.aerogrid`: Sibling AeroGrid IPC integration (auto-hidden if AeroGrid is absent)
//! - `builtin.system`: Built-in AeroCast & system utility commands

use cast_config::AeroCastConfig;
use cast_core::{sanitize_quicklink_path, sanitize_quicklink_url};
use cast_ipc::discover_aerogrid_socket;
use cast_platform::{InstalledApp, PlatformBackend, SimWallTime};
use cast_plugin_api::{
    BuiltinPlugin, CapabilitySet, CatalogEntry, CommandContribution, CommandMode,
    InlineProviderResult, PluginActionOutcome, PluginId, PluginManifest, PluginRuntimeKind,
};
use cast_protocol::{
    Accessory, ActionId, ActionNode, IconSpec, ItemId, ListItem, StableCommandKey,
};
use cast_script::{parse_script_header, ScriptMode};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

#[cfg(test)]
mod file_tests;
mod files;

/// Returns all default Tier-0 built-in plugins conforming to `BuiltinPlugin`.
pub fn default_builtin_plugins(
    backend: Arc<dyn PlatformBackend>,
    config: AeroCastConfig,
) -> Vec<Box<dyn BuiltinPlugin>> {
    vec![
        Box::new(AppsPlugin {
            backend: Arc::clone(&backend),
        }),
        Box::new(CalcPlugin),
        Box::new(files::FilesPlugin(backend.clone())),
        Box::new(QuicklinksPlugin {
            config: config.clone(),
        }),
        Box::new(ScriptsPlugin {
            config: config.clone(),
        }),
        Box::new(SnippetsPlugin),
        Box::new(EmojiPlugin),
        Box::new(AeroGridPlugin { config }),
        Box::new(SystemPlugin { backend }),
    ]
}

fn builtin_manifest(
    id: &str,
    name: &str,
    description: &str,
    commands: Vec<CommandContribution>,
) -> PluginManifest {
    PluginManifest {
        id: PluginId::new(id),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        api_version: 1,
        runtime: PluginRuntimeKind::Builtin,
        description: description.into(),
        platforms: Vec::new(),
        replaces: None,
        commands,
        tools: Vec::new(),
        preferences: Vec::new(),
        capabilities: CapabilitySet::default(),
    }
}

/// Tier-0 Plugin: `builtin.apps`
pub struct AppsPlugin {
    backend: Arc<dyn PlatformBackend>,
}

impl BuiltinPlugin for AppsPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.apps",
            "Applications",
            "Discover and launch installed OS applications",
            vec![CommandContribution {
                id: "index".into(),
                title: "Installed Applications".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["app".into(), "launch".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let apps = self.backend.discover_apps().unwrap_or_default();
        apps.into_iter()
            .map(|app| {
                let path_str = app.path.to_string_lossy().to_string();
                let mut payload = BTreeMap::new();
                payload.insert("app_id".into(), app.app_id.clone());
                payload.insert("name".into(), app.name.clone());
                payload.insert("path".into(), path_str.clone());

                CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.apps", &app.app_id),
                    plugin_id: PluginId::new("builtin.apps"),
                    title: app.name.clone(),
                    subtitle: Some(path_str.clone()),
                    keywords: app.keywords,
                    icon: IconSpec::AppPath(path_str),
                    category: "Application".into(),
                    priority: 20,
                    actions: vec![
                        ActionNode {
                            id: ActionId("open".into()),
                            title: "Open Application".into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        },
                        ActionNode {
                            id: ActionId("copy_path".into()),
                            title: "Copy App Path".into(),
                            shortcut: Some("Mod+Enter".into()),
                            destructive: false,
                            section: None,
                        },
                        ActionNode {
                            id: ActionId("reveal".into()),
                            title: "Show in Finder / File Manager".into(),
                            shortcut: None,
                            destructive: false,
                            section: Some("Details".into()),
                        },
                    ],
                    payload,
                }
            })
            .collect()
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let path = payload.get("path").cloned().unwrap_or_default();
        let name = payload.get("name").cloned().unwrap_or_default();
        let app_id = payload.get("app_id").cloned().unwrap_or_default();

        match action_id {
            "copy_path" => PluginActionOutcome::CopyToClipboard {
                text: path,
                concealed: false,
                hud: Some("Copied App Path".into()),
                hide_overlay: true,
            },
            "reveal" => {
                let parent = std::path::Path::new(&path)
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or(path);
                PluginActionOutcome::OpenTarget {
                    target: parent,
                    hide_overlay: true,
                }
            }
            _ => {
                let app = InstalledApp {
                    app_id,
                    name: name.clone(),
                    path: path.into(),
                    keywords: Vec::new(),
                };
                match self.backend.launch_app(&app) {
                    Ok(()) => PluginActionOutcome::Done {
                        hide_overlay: true,
                        hud: Some(format!("Launched {name}")),
                        toast: None,
                    },
                    Err(e) => PluginActionOutcome::Error(e.to_string()),
                }
            }
        }
    }
}

/// Tier-0 Plugin: `builtin.calc`
pub struct CalcPlugin;

impl BuiltinPlugin for CalcPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.calc",
            "Calculator & Units",
            "Live decimal math, unit conversions, and programmer base conversions",
            vec![CommandContribution {
                id: "inline".into(),
                title: "Inline Calculator".into(),
                subtitle: None,
                mode: CommandMode::InlineProvider,
                keywords: vec!["calc".into(), "math".into(), "convert".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn inline_query(&self, query: &str, wall_now: SimWallTime) -> Option<InlineProviderResult> {
        let res = cast_calc::eval(query, wall_now)?;
        let key = StableCommandKey::new("builtin.calc", "inline");
        Some(InlineProviderResult {
            plugin_id: PluginId::new("builtin.calc"),
            item: ListItem {
                id: ItemId("inline:builtin.calc".into()),
                stable_key: key,
                title: format!("= {}", res.formatted),
                subtitle: Some(res.expression),
                icon: IconSpec::Badge {
                    text: "=".into(),
                    accent: "#6366F1".into(),
                },
                accessories: vec![Accessory {
                    text: res.category,
                    tag: true,
                }],
                actions: vec![
                    ActionNode {
                        id: ActionId("copy".into()),
                        title: "Copy Answer".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    },
                    ActionNode {
                        id: ActionId("paste".into()),
                        title: "Paste Answer".into(),
                        shortcut: Some("Mod+Enter".into()),
                        destructive: false,
                        section: None,
                    },
                ],
            },
            copy_value: res.copy_value,
        })
    }
}

/// Tier-0 Plugin: `builtin.quicklinks`
pub struct QuicklinksPlugin {
    config: AeroCastConfig,
}

impl BuiltinPlugin for QuicklinksPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.quicklinks",
            "Quicklinks",
            "Parameterized URL and local path shortcuts",
            vec![CommandContribution {
                id: "index".into(),
                title: "Quicklinks".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["url".into(), "web".into(), "link".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        self.config
            .quicklinks
            .iter()
            .map(|ql| {
                let mut payload = BTreeMap::new();
                if let Some(u) = &ql.url {
                    payload.insert("url".into(), u.clone());
                }
                if let Some(p) = &ql.path {
                    payload.insert("path".into(), p.clone());
                }
                let mut keywords = vec!["quicklink".into()];
                if let Some(a) = &ql.alias {
                    keywords.push(a.clone());
                }
                CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.quicklinks", &ql.id),
                    plugin_id: PluginId::new("builtin.quicklinks"),
                    title: ql.name.clone(),
                    subtitle: ql.url.clone().or_else(|| ql.path.clone()),
                    keywords,
                    icon: IconSpec::Badge {
                        text: "QL".into(),
                        accent: "#0EA5E9".into(),
                    },
                    category: "Quicklink".into(),
                    priority: 5,
                    actions: vec![
                        ActionNode {
                            id: ActionId("open".into()),
                            title: "Open Quicklink".into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        },
                        ActionNode {
                            id: ActionId("copy_url".into()),
                            title: "Copy URL".into(),
                            shortcut: Some("Mod+Enter".into()),
                            destructive: false,
                            section: None,
                        },
                    ],
                    payload,
                }
            })
            .collect()
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let arg = fallback_text.unwrap_or("");
        if let Some(url_tpl) = payload.get("url") {
            match sanitize_quicklink_url(url_tpl, arg, &self.config.security.allowed_url_schemes) {
                Ok(url) => {
                    if action_id == "copy_url" {
                        PluginActionOutcome::CopyToClipboard {
                            text: url,
                            concealed: false,
                            hud: Some("Copied URL".into()),
                            hide_overlay: true,
                        }
                    } else {
                        PluginActionOutcome::OpenTarget {
                            target: url,
                            hide_overlay: true,
                        }
                    }
                }
                Err(e) => PluginActionOutcome::Error(e),
            }
        } else if let Some(path_tpl) = payload.get("path") {
            let arg_opt = if path_tpl.contains("{argument name=\"query\"}") {
                Some(arg)
            } else {
                None
            };
            match sanitize_quicklink_path(path_tpl, arg_opt) {
                Ok(safe_path) => {
                    if action_id == "copy_url" {
                        PluginActionOutcome::CopyToClipboard {
                            text: safe_path,
                            concealed: false,
                            hud: Some("Copied Path".into()),
                            hide_overlay: true,
                        }
                    } else {
                        PluginActionOutcome::OpenTarget {
                            target: safe_path,
                            hide_overlay: true,
                        }
                    }
                }
                Err(e) => PluginActionOutcome::Error(e),
            }
        } else {
            PluginActionOutcome::Error("quicklink missing url/path".into())
        }
    }
}

/// Tier-1 Adapter Plugin: `builtin.scripts` (Raycast `@raycast.schemaVersion 1` Script Commands)
pub struct ScriptsPlugin {
    config: AeroCastConfig,
}

impl BuiltinPlugin for ScriptsPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.scripts",
            "Raycast Script Commands",
            "Indexes and runs @raycast.schemaVersion 1 scripts with zero shell interpolation",
            vec![CommandContribution {
                id: "index".into(),
                title: "Script Commands".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["script".into(), "bash".into(), "python".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut out = Vec::new();
        for dir_raw in &self.config.scripts.directories {
            let dir = expand_tilde(dir_raw);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Ok(src) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(meta) = parse_script_header(&src) else {
                    continue;
                };
                let rel = path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default();
                // Never execute a lossy reconstruction of a filesystem path.
                let Some(path) = path.to_str() else { continue };
                let mut payload = BTreeMap::new();
                payload.insert("path".into(), path.to_owned());
                payload.insert(
                    "mode".into(),
                    match meta.mode {
                        ScriptMode::FullOutput => "fullOutput",
                        ScriptMode::Compact => "compact",
                        ScriptMode::Silent => "silent",
                        ScriptMode::Inline => "inline",
                    }
                    .into(),
                );
                payload.insert(
                    "needs_confirmation".into(),
                    meta.needs_confirmation.to_string(),
                );
                out.push(CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.scripts", path),
                    plugin_id: PluginId::new("builtin.scripts"),
                    title: meta.title,
                    subtitle: meta.description.or(meta.package_name),
                    keywords: vec!["script".into(), rel],
                    icon: IconSpec::Badge {
                        text: "SH".into(),
                        accent: "#EC4899".into(),
                    },
                    category: "Script Command".into(),
                    priority: 10,
                    actions: vec![ActionNode {
                        id: ActionId("run".into()),
                        title: "Run Script".into(),
                        shortcut: Some("Enter".into()),
                        destructive: meta.needs_confirmation,
                        section: None,
                    }],
                    payload,
                });
            }
        }
        out
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        _action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(_stable_key, _action_id, payload, fallback_text, &|| false)
    }

    fn execute_cancellable(
        &self,
        _: &StableCommandKey,
        _: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let Some(path) = payload.get("path") else {
            return PluginActionOutcome::Error("script missing path".into());
        };
        let mode = payload.get("mode").map(String::as_str).unwrap_or("compact");
        let mut cmd = Command::new(path);
        cmd.env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for safe_var in ["PATH", "HOME", "USER", "LANG", "LC_ALL", "TERM", "TZ"] {
            if let Ok(v) = std::env::var(safe_var) {
                cmd.env(safe_var, v);
            }
        }
        if let Some(arg) = fallback_text {
            if !arg.is_empty() {
                cmd.arg(arg);
            }
        }
        cmd.env("AEROCAST_SCRIPT", "1");
        if let Some(parent) = std::path::Path::new(path).parent() {
            cmd.current_dir(parent);
        }
        let timeout =
            std::time::Duration::from_secs(self.config.scripts.default_timeout_secs.clamp(1, 300));
        let (status, stdout_buf, stderr_buf) = match run_script(cmd, timeout, cancelled) {
            Ok(output) => output,
            Err(e) => return PluginActionOutcome::Error(format!("Script failed: {e}")),
        };
        let stdout = String::from_utf8_lossy(&stdout_buf).trim().to_string();
        let stderr = String::from_utf8_lossy(&stderr_buf).trim().to_string();
        if !status.success() {
            return PluginActionOutcome::Error(format!(
                "Script exited {}: {}",
                status.code().unwrap_or(-1),
                if stderr.is_empty() { stdout } else { stderr }
            ));
        }
        match mode {
            "fullOutput" => PluginActionOutcome::PushDetail {
                title: std::path::Path::new(path)
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Script Output".into()),
                markdown: if stdout.is_empty() {
                    "(no output)".into()
                } else {
                    format!("```\n{stdout}\n```")
                },
                metadata: vec![("Exit Code".into(), "0".into())],
            },
            "silent" => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some(if stdout.is_empty() {
                    "Script completed".into()
                } else {
                    stdout
                }),
                toast: None,
            },
            _ => {
                let last_line = stdout
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Done")
                    .to_string();
                PluginActionOutcome::Done {
                    hide_overlay: false,
                    hud: None,
                    toast: Some(last_line),
                }
            }
        }
    }
}

// Keep draining beyond the display limit so a full pipe cannot stall the child.
async fn drain(mut pipe: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    const LIMIT: usize = 256 * 1024;
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buf[..n.min(LIMIT - bytes.len())]);
    }
}

fn run_script(
    cmd: Command,
    deadline: std::time::Duration,
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
    use std::io::Error;
    use tokio::time::{sleep, Duration};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        if cancelled() {
            return Err(Error::other("cancelled"));
        }
        let mut cmd = tokio::process::Command::from(cmd);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.kill_on_drop(true).spawn()?;
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::other("missing stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::other("missing stderr"))?;
        let result = tokio::select! {
            res = async { tokio::try_join!(child.wait(), drain(stdout), drain(stderr)) } => res,
            _ = sleep(deadline) => Err(Error::other("timed out")),
            _ = async { while !cancelled() { sleep(Duration::from_millis(20)).await; } } =>
                Err(Error::other("cancelled")),
        };
        if result.is_err() {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), child.kill()).await;
        }
        result
    })
}

/// Tier-0 Plugin: `builtin.snippets` (dotfiles-friendly text templates)
pub struct SnippetsPlugin;

impl BuiltinPlugin for SnippetsPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.snippets",
            "Snippets",
            "Expandable text templates from ~/.config/aerocast/snippets.toml",
            vec![CommandContribution {
                id: "index".into(),
                title: "Snippets".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["snippet".into(), "template".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let builtins = [
            ("shrug", "Shrug ¯\\_(ツ)_/¯", "¯\\_(ツ)_/¯", vec!["shrug", "kaomoji"]),
            ("lgtm", "LGTM Review Approval", "LGTM! Clean architecture and solid tests.", vec!["pr", "review", "lgtm"]),
            ("iso-date", "Today's ISO Date Template", "2026-12-26", vec!["date", "today"]),
        ];
        builtins
            .into_iter()
            .map(|(id, title, body, kws)| {
                let mut payload = BTreeMap::new();
                payload.insert("body".into(), body.into());
                CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.snippets", id),
                    plugin_id: PluginId::new("builtin.snippets"),
                    title: title.into(),
                    subtitle: Some(body.into()),
                    keywords: kws.into_iter().map(String::from).collect(),
                    icon: IconSpec::Badge {
                        text: "SN".into(),
                        accent: "#8B5CF6".into(),
                    },
                    category: "Snippet".into(),
                    priority: 4,
                    actions: vec![ActionNode {
                        id: ActionId("copy".into()),
                        title: "Copy Snippet".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                    payload,
                }
            })
            .collect()
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        _action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let body = payload.get("body").cloned().unwrap_or_default();
        PluginActionOutcome::CopyToClipboard {
            text: body,
            concealed: false,
            hud: Some("Snippet Copied".into()),
            hide_overlay: true,
        }
    }
}

/// Tier-0 Plugin: `builtin.emoji` (offline bundled Emoji & Unicode Symbol picker)
pub struct EmojiPlugin;

impl BuiltinPlugin for EmojiPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.emoji",
            "Emoji & Symbols",
            "Offline emoji and Unicode symbol picker",
            vec![CommandContribution {
                id: "picker".into(),
                title: "Emoji Picker".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["emoji".into(), "symbol".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let symbols = [
            ("rocket", "🚀", "Rocket", vec!["launch", "ship", "fast"]),
            ("sparkles", "✨", "Sparkles", vec!["magic", "new", "clean"]),
            ("fire", "🔥", "Fire", vec!["hot", "lit", "flame"]),
            ("check", "✅", "Check Mark", vec!["done", "pass", "ok"]),
            ("warning", "⚠️", "Warning", vec!["alert", "caution"]),
            ("lock", "🔒", "Locked", vec!["security", "crypto", "safe"]),
            ("arrow-right", "→", "Right Arrow", vec!["arrow", "next"]),
            ("cmd", "⌘", "Command Key", vec!["mac", "apple", "mod"]),
        ];
        symbols
            .into_iter()
            .map(|(id, glyph, name, kws)| {
                let mut payload = BTreeMap::new();
                payload.insert("glyph".into(), glyph.into());
                CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.emoji", id),
                    plugin_id: PluginId::new("builtin.emoji"),
                    title: format!("{glyph}  {name}"),
                    subtitle: Some("Emoji & Symbol".into()),
                    keywords: kws.into_iter().map(String::from).collect(),
                    icon: IconSpec::Emoji(glyph.into()),
                    category: "Symbol".into(),
                    priority: -5,
                    actions: vec![ActionNode {
                        id: ActionId("copy".into()),
                        title: "Copy Symbol".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                    payload,
                }
            })
            .collect()
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        _action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let glyph = payload.get("glyph").cloned().unwrap_or_default();
        PluginActionOutcome::CopyToClipboard {
            text: glyph.clone(),
            concealed: false,
            hud: Some(format!("Copied {glyph}")),
            hide_overlay: true,
        }
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

/// Tier-0 Plugin: `builtin.aerogrid`
pub struct AeroGridPlugin {
    config: AeroCastConfig,
}

impl BuiltinPlugin for AeroGridPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.aerogrid",
            "AeroGrid Window Manager",
            "Switch AeroGrid workspaces and windows over local IPC",
            vec![CommandContribution {
                id: "status".into(),
                title: "AeroGrid Commands".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["window".into(), "workspace".into(), "tiling".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if self.config.aerogrid.enabled == "off" {
            return Vec::new();
        }
        let sock = self
            .config
            .aerogrid
            .socket_path
            .as_deref()
            .map(std::path::PathBuf::from)
            .or_else(discover_aerogrid_socket);
        if sock.is_none() && self.config.aerogrid.enabled == "auto" {
            return Vec::new();
        }

        let cmds = [
            ("switch-window", "AeroGrid: Switch Window", "Fuzzy search managed windows"),
            ("switch-workspace", "AeroGrid: Switch Workspace", "Jump to an AeroGrid workspace"),
            ("balance-sizes", "AeroGrid: Balance Window Sizes", "Equalize splits in current workspace"),
            ("reload-config", "AeroGrid: Reload Config", "Reload ~/.aerogrid.toml"),
        ];

        cmds.into_iter()
            .map(|(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.aerogrid", id),
                plugin_id: PluginId::new("builtin.aerogrid"),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec!["aerogrid".into(), "wm".into(), "window".into()],
                icon: IconSpec::Badge {
                    text: "AG".into(),
                    accent: "#10B981".into(),
                },
                category: "AeroGrid".into(),
                priority: 12,
                actions: vec![ActionNode {
                    id: ActionId("run".into()),
                    title: "Run AeroGrid Command".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect()
    }

    fn execute(
        &self,
        stable_key: &StableCommandKey,
        _action_id: &str,
        _payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        PluginActionOutcome::Done {
            hide_overlay: true,
            hud: Some(format!("Dispatched {}", stable_key.as_str())),
            toast: None,
        }
    }
}

/// Tier-0 Plugin: `builtin.system`
pub struct SystemPlugin {
    backend: Arc<dyn PlatformBackend>,
}

impl BuiltinPlugin for SystemPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.system",
            "AeroCast & System Commands",
            "Diagnostics, config reload, and plugin inspection",
            vec![CommandContribution {
                id: "commands".into(),
                title: "System Commands".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["system".into(), "config".into(), "doctor".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let items = [
            ("doctor", "AeroCast Doctor", "Inspect platform capabilities, plugins, and IPC health"),
            ("open-config", "Open ~/.aerocast.toml", "Edit your declarative AeroCast config"),
            ("plugins", "Installed Plugins", "View loaded Tier 0–3 plugins and capabilities"),
        ];
        items
            .into_iter()
            .map(|(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.system", id),
                plugin_id: PluginId::new("builtin.system"),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec!["aerocast".into(), "settings".into(), id.into()],
                icon: IconSpec::Badge {
                    text: "AC".into(),
                    accent: "#F59E0B".into(),
                },
                category: "AeroCast".into(),
                priority: 8,
                actions: vec![ActionNode {
                    id: ActionId("run".into()),
                    title: "Run".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect()
    }

    fn execute(
        &self,
        stable_key: &StableCommandKey,
        _action_id: &str,
        _payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        match stable_key.command_id() {
            Some("doctor") => PluginActionOutcome::PushDetail {
                title: "AeroCast Doctor".into(),
                markdown: format!(
                    "# AeroCast Diagnostics\n\n- **OS Profile:** `{:?}`\n- **Capabilities:** `{:?}`\n- **Architecture:** Pluggable Microkernel (`aerocast-plugin-v1`)\n- **IPC Socket:** `{}`\n",
                    self.backend.profile(),
                    self.backend.capabilities(),
                    cast_ipc::default_socket_path().display()
                ),
                metadata: vec![
                    ("Profile".into(), format!("{:?}", self.backend.profile())),
                    ("Version".into(), env!("CARGO_PKG_VERSION").into()),
                ],
            },
            Some("open-config") => {
                let path = dirs_config_path();
                PluginActionOutcome::OpenTarget {
                    target: path,
                    hide_overlay: true,
                }
            }
            Some("plugins") => PluginActionOutcome::PushDetail {
                title: "Loaded Plugins".into(),
                markdown: "# Registered Plugins\n\n- `builtin.apps` (Tier 0 — Applications)\n- `builtin.calc` (Tier 0 — Calculator & Units)\n- `builtin.quicklinks` (Tier 0 — Quicklinks)\n- `builtin.aerogrid` (Tier 0 — AeroGrid IPC)\n- `builtin.system` (Tier 0 — System & Diagnostics)\n\nExternal plugins in `~/.config/aerocast/plugins/` are indexed statically at boot and activated lazily on demand.\n".into(),
                metadata: vec![
                    ("Protocol".into(), "aerocast-plugin-v1".into()),
                    ("Zero-Boot".into(), "Active (I11)".into()),
                ],
            },
            _ => PluginActionOutcome::Error("unknown system command".into()),
        }
    }
}

fn dirs_config_path() -> String {
    std::env::var("AEROCAST_CONFIG").unwrap_or_else(|_| {
        std::env::var("HOME")
            .map(|h| format!("{h}/.aerocast.toml"))
            .unwrap_or_else(|_| "~/.aerocast.toml".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    #[test]
    fn scripts_in_distinct_roots_have_distinct_keys() {
        let root = tempfile::tempdir().unwrap();
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        config.scripts.directories.clear();
        for name in ["alpha", "bravo"] {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("run.sh"),
                format!("# @raycast.schemaVersion 1\n# @raycast.title {name}\n# @raycast.mode compact\n")).unwrap();
            config
                .scripts
                .directories
                .push(dir.to_str().unwrap().into());
        }
        let items = ScriptsPlugin { config }.root_items();
        assert_eq!(items.len(), 2);
        assert_ne!(items[0].stable_key, items[1].stable_key);
    }

    #[cfg(unix)]
    #[test]
    fn drains_both_streams_and_bounds_wait_for_inherited_pipes() {
        use std::process::Stdio;
        use std::time::{Duration, Instant};
        let command = |script: &str| {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            cmd
        };
        let (status, out, err) = run_script(
            command("head -c 524288 /dev/zero >&2; head -c 524288 /dev/zero"),
            Duration::from_secs(5),
            &|| false,
        )
        .unwrap();
        assert!(status.success());
        assert_eq!((out.len(), err.len()), (262144, 262144));
        let start = Instant::now();
        let err =
            run_script(command("sleep 10 &"), Duration::from_millis(150), &|| false).unwrap_err();
        assert!(err.to_string().contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(3));
        let start = Instant::now();
        let err = run_script(command("sleep 10"), Duration::from_secs(5), &|| {
            start.elapsed() > Duration::from_millis(50)
        })
        .unwrap_err();
        assert!(err.to_string().contains("cancelled"));
    }

    #[test]
    fn default_builtin_plugins_dogfood_manifest_and_inline_calc() {
        let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let plugins = default_builtin_plugins(backend, cfg);
        assert!(plugins.len() >= 7);
        for p in &plugins {
            assert!(p.manifest().validate().is_ok());
            assert!(p.manifest().id.is_builtin());
        }
        let calc = plugins.iter().find(|p| p.manifest().id.as_str() == "builtin.calc").unwrap();
        let res = calc.inline_query("120 lb to kg", SimWallTime(0)).unwrap();
        assert!(res.item.title.contains("54.4311"));
    }

    #[test]
    fn quicklinks_plugin_blocks_javascript_and_path_traversal() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let ql = QuicklinksPlugin { config: cfg };
        let mut payload = BTreeMap::new();
        payload.insert("url".into(), "javascript:alert(1)".into());
        assert!(matches!(
            ql.execute(&StableCommandKey::new("builtin.quicklinks", "bad"), "open", &payload, Some("x")),
            PluginActionOutcome::Error(_)
        ));

        let mut path_payload = BTreeMap::new();
        path_payload.insert("path".into(), "~/dev/{argument name=\"query\"}".into());
        assert!(matches!(
            ql.execute(&StableCommandKey::new("builtin.quicklinks", "p"), "open", &path_payload, Some("../../etc/passwd")),
            PluginActionOutcome::Error(_)
        ));
    }
}
