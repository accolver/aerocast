#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_types,
    reason = "Native plugins measure real I/O deadlines, cache ages and filesystem timestamps; simulated clocks are for pure core crates"
)]

//! Tier-0 Built-In Plugins dogfooding `cast-plugin-api`:
//! - `builtin.apps`: OS application launcher
//! - `builtin.calc`: Live inline calculator, unit & base converter
//! - `builtin.quicklinks`: Parameterized URL & local path quicklinks
//! - `builtin.aerogrid`: Sibling AeroGrid IPC integration (auto-hidden if AeroGrid is absent)
//! - `builtin.system`: Built-in AeroCast & system utility commands

mod emoji;
#[cfg(unix)]
#[path = "../../system_runner.rs"]
mod system_runner;
pub use emoji::EmojiPlugin;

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
use cast_script::{ScriptMode, parse_script_header};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

fn curl_command() -> Command {
    #[cfg(windows)]
    let mut cmd = Command::new(r"C:\Windows\System32\curl.exe");
    #[cfg(not(windows))]
    let mut cmd = Command::new("/usr/bin/curl");
    // -q must be first to ignore curlrc. Bypass inherited proxy settings too.
    cmd.args(["-q", "--noproxy", "*"]);
    cmd
}

fn clear_transport_environment(cmd: &mut Command) {
    cmd.env_clear();
    // Winsock needs SystemRoot to load its providers, even for loopback.
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
}

#[test]
fn audit_curl_ignores_proxy_and_path() {
    let cmd = curl_command();
    assert!(std::path::Path::new(cmd.get_program()).is_absolute());
    assert!(
        cmd.get_args()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|args| args == ["--noproxy", "*"])
    );
}
pub mod clipboard;
pub mod connections;

mod config_edit;
#[cfg(test)]
mod file_tests;
mod files;
mod markets;
use config_edit::edit_config;

mod ai;
mod app_commands;
mod browser;
mod calc_history;
mod calendar;
pub use calendar::{ConnectedEvents, LauncherCalendar, ValidatedEventForm, validate_event_form};
pub use calendar::auto_join::{AutoJoin, JoinedMeetings};
pub use calendar::widgets::DesktopWidgets;
mod camera;
mod contacts;
mod datetime;
mod dev;
mod dictionary;
mod favorites;
mod focus;
mod math;
mod menu_items;
mod notes;
mod numbers;
mod pipelines;
mod raycast;
mod repositories;
pub mod screenshots;
mod settings;
mod shortcuts;
mod store;
pub mod sync;
mod themes;
pub use themes::preview_theme;
mod todoist;
pub use todoist::quick_add_form as todoist_quick_add_form;
mod translate;
mod uninstaller;
#[cfg(windows)]
mod win_files;
mod windows;
mod workspaces;

pub mod snippets;
pub use snippets::SnippetsPlugin;

/// Returns all default Tier-0 built-in plugins conforming to `BuiltinPlugin`.
pub fn default_builtin_plugins(
    backend: Arc<dyn PlatformBackend>,
    config: AeroCastConfig,
) -> Vec<Box<dyn BuiltinPlugin>> {
    let snippets = SnippetsPlugin::load(&config).unwrap_or_else(|error| {
        tracing::warn!("{error}");
        SnippetsPlugin::default()
    });
    builtins_with_snippets(backend, config, snippets)
}

/// Use precisely the catalog validated during staging, without a second file read.
pub fn builtins_with_snippets(
    backend: Arc<dyn PlatformBackend>,
    config: AeroCastConfig,
    snippets: SnippetsPlugin,
) -> Vec<Box<dyn BuiltinPlugin>> {
    let mut providers: Vec<Box<dyn BuiltinPlugin>> = vec![
        Box::new(AppsPlugin {
            backend: Arc::clone(&backend),
        }),
        Box::new(files::FilesPlugin::new(backend.clone(), &config)),
        Box::new(clipboard::Clipboard(config.clipboard.enabled)),
        Box::new(QuicklinksPlugin {
            config: config.clone(),
        }),
        Box::new(ScriptsPlugin {
            config: config.clone(),
        }),
        Box::new(snippets),
        Box::new(EmojiPlugin::new(&config)),
        Box::new(AeroGridPlugin {
            config: config.clone(),
            client: aerogrid_client(),
        }),
        Box::new(SystemPlugin {
            backend: backend.clone(),
        }),
    ];
    let rates = markets::rates(&config);
    providers.extend(markets::plugins_with_rates(&config, rates.clone()));
    providers.push(calc_history::plugin_with_rates(
        &config,
        backend.clone(),
        rates,
    ));
    for factory in [
        ai::plugin,
        browser::plugin,
        calendar::plugin,
        calendar::widgets::plugin,
        camera::plugin,
        contacts::plugin,
        datetime::plugin,
        dev::plugin,
        dictionary::plugin,
        favorites::plugin,
        focus::plugin,
        math::plugin,
        menu_items::plugin,
        notes::plugin,
        numbers::plugin,
        pipelines::plugin,
        raycast::plugin,
        repositories::plugin,
        screenshots::plugin,
        shortcuts::plugin,
        store::plugin,
        sync::plugin,
        themes::plugin,
        todoist::plugin,
        translate::plugin,
        uninstaller::plugin,
        windows::plugin,
        workspaces::plugin,
    ] {
        providers.push(factory(&config, backend.clone()));
    }
    providers.push(settings::plugin(&config, backend, &providers));
    providers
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
            "Launch installed applications and run their native commands",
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
        let mut reserved = apps
            .iter()
            .map(|app| StableCommandKey::new("builtin.apps", &app.app_id))
            .collect();
        apps.into_iter()
            .flat_map(|app| {
                let path_str = app.path.to_string_lossy().to_string();
                let mut payload = BTreeMap::new();
                payload.insert("app_id".into(), app.app_id.clone());
                payload.insert("name".into(), app.name.clone());
                payload.insert("path".into(), path_str.clone());

                let mut entry = CatalogEntry {
                    stable_key: StableCommandKey::new("builtin.apps", &app.app_id),
                    plugin_id: PluginId::new("builtin.apps"),
                    title: app.name.clone(),
                    subtitle: None,
                    keywords: Vec::new(),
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
                        ActionNode {
                            id: ActionId("copy_name".into()),
                            title: "Copy App Name".into(),
                            shortcut: None,
                            destructive: false,
                            section: Some("Details".into()),
                        },
                    ],
                    payload,
                };
                if app.path.as_os_str().is_empty() {
                    // A packaged application may have only a shell identity.
                    entry.icon = IconSpec::Symbol("app-window".into());
                    entry.actions.retain(|a| !matches!(a.id.0.as_str(), "copy_path" | "reveal"));
                }
                let mirrors =
                    app_commands::attach(self.backend.as_ref(), &app, &mut entry, &mut reserved);
                entry.keywords = app.keywords;
                std::iter::once(entry).chain(mirrors)
            })
            .collect()
    }

    fn execute(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let Some(app_id) = payload.get("app_id").filter(|id| !id.is_empty()) else {
            return PluginActionOutcome::Error("Missing application ID".into());
        };
        let parent = StableCommandKey::new("builtin.apps", app_id);
        if let Some(id) = payload.get("app_command") {
            if id != action_id || *stable_key != app_commands::key(&parent, id) {
                return PluginActionOutcome::Error("Invalid application command".into());
            }
            return app_commands::execute(self.backend.as_ref(), app_id, action_id);
        }
        if *stable_key != parent {
            return PluginActionOutcome::Error("Invalid application key".into());
        }
        let path = payload.get("path").cloned().unwrap_or_default();
        let name = payload.get("name").cloned().unwrap_or_default();

        match action_id {
            "copy_path" => PluginActionOutcome::CopyToClipboard {
                text: path,
                concealed: false,
                hud: Some("Copied App Path".into()),
                hide_overlay: true,
            },
            "copy_name" => {
                if name.is_empty() {
                    PluginActionOutcome::Error("Missing application name".into())
                } else {
                    PluginActionOutcome::CopyToClipboard {
                        text: name,
                        concealed: false,
                        hud: Some("Copied App Name".into()),
                        hide_overlay: true,
                    }
                }
            }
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
            "open" => {
                let app = InstalledApp {
                    app_id: app_id.clone(),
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
            _ => app_commands::execute(self.backend.as_ref(), app_id, action_id),
        }
    }

    fn submit_action_form(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        app_commands::submit(self.backend.as_ref(), stable_key, action_id, values, cancelled)
    }
}

/// Tier-0 Plugin: `builtin.calc`
pub struct CalcPlugin(pub String, pub markets::Rates);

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
        let res = self.1.eval(query, wall_now, &self.0)?;
        Some(inline_answer("builtin.calc", res))
    }
}

/// The calculator badge carries the expression accent to the list renderer.
pub fn style_calculation(config: &AeroCastConfig, answer: &mut InlineProviderResult) {
    let pref = |key: &str| config.plugin_overrides.get("builtin.calc")?.preferences.get(key);
    if pref("syntax").is_some_and(|s| s == "false") {
        answer.item.icon = IconSpec::Symbol("=".into());
    } else if let Some(color) = pref("syntax-color")
        && cast_protocol::appearance::color(color).is_some()
        && let IconSpec::Badge { accent, .. } = &mut answer.item.icon
    {
        accent.clone_from(color);
    }
}

/// Apply the display preference without changing the canonical answer used
/// by copy, paste, or a later `ans` expression.
pub fn format_answer(config: &AeroCastConfig, answer: &mut InlineProviderResult) {
    if let Some(value) = answer.item.title.strip_prefix("= ")
        && let Some(display) = numbers::format_result(
            config,
            value,
            &answer.copy_value,
            answer
                .item
                .accessories
                .first()
                .map_or("", |a| a.text.as_str()),
        )
    {
        answer.item.title = format!("= {display}");
        update_formatted_action(answer);
    }
}

fn result_action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: None,
        destructive: false,
        section: None,
    }
}

fn alternate_value(answer: &mut InlineProviderResult, id: &'static str, title: &str, value: &str) {
    if value.is_empty() || value == answer.copy_value {
        return;
    }
    if !answer.item.actions.iter().any(|a| a.id.0 == id) {
        answer.item.actions.push(result_action(id, title));
        answer.action_values.insert(id.into(), value.into());
    }
}

fn update_formatted_action(answer: &mut InlineProviderResult) {
    answer.item.actions.retain(|a| a.id.0 != "copy-formatted");
    answer.action_values.remove("copy-formatted");
    if let Some(formatted) = answer.item.title.strip_prefix("= ")
        && formatted != answer.copy_value
    {
        answer.action_values.insert("copy-formatted".into(), formatted.into());
        answer.item.actions.push(result_action("copy-formatted", "Copy Formatted Answer"));
    }
}

fn inline_answer(id: &str, res: cast_calc::CalcResult) -> InlineProviderResult {
    let mut answer = InlineProviderResult {
        plugin_id: PluginId::new(id),
        item: ListItem {
            id: ItemId(format!("inline:{id}")),
            stable_key: StableCommandKey::new(id, "inline"),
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
        action_values: BTreeMap::new(),
    };
    if id == "builtin.dev" {
        answer.item.actions.push(result_action("copy-expression", "Copy Original Query"));
    } else {
        answer.item.actions.extend([
            result_action("copy-expression", "Copy Expression"),
            result_action("copy-equation", "Copy Expression and Answer"),
        ]);
        update_formatted_action(&mut answer);
        if matches!(id, "builtin.calc" | "builtin.math" | "builtin.calc-history")
            && let Ok(n) = answer.copy_value.parse::<u64>()
        {
            alternate_value(&mut answer, "copy-hex", "Copy as Hexadecimal", &format!("{n:#X}"));
            alternate_value(&mut answer, "copy-binary", "Copy as Binary", &format!("{n:#b}"));
            alternate_value(&mut answer, "copy-octal", "Copy as Octal", &format!("{n:#o}"));
        }
    }
    answer
}

/// Tier-0 Plugin: `builtin.quicklinks`
pub struct QuicklinksPlugin {
    config: AeroCastConfig,
}

const QUICKLINK_QUERY: &str = "{argument name=\"query\"}";

fn quicklink_actions(url: bool, parameterized: bool) -> Vec<ActionNode> {
    let node = |id: &str, title: &str, shortcut: Option<&str>| ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: shortcut.map(String::from),
        destructive: false,
        section: (id != "open").then(|| "Copy".into()),
    };
    let kind = if url { "URL" } else { "Path" };
    let resolved = if parameterized { "Resolved " } else { "" };
    let mut actions = vec![
        node("open", "Open Quicklink", Some("Enter")),
        node(
            if url { "copy_url" } else { "copy_path" },
            &format!("Copy {resolved}{kind}"),
            Some("Mod+Enter"),
        ),
    ];
    if url {
        actions.push(node("copy_markdown", "Copy as Markdown Link", None));
    }
    if parameterized {
        actions.push(node("copy_template", &format!("Copy {kind} Template"), None));
    }
    actions.push(node("copy_name", "Copy Quicklink Name", None));
    actions
}

fn quicklink_markdown(name: &str, target: &str) -> String {
    let mut label = String::new();
    for ch in name.chars() {
        if "\\[]`*_<>~&".contains(ch) {
            label.push('\\');
        }
        label.push(if ch.is_control() { ' ' } else { ch });
    }
    let href = target.replace('(', "%28").replace(')', "%29").replace(' ', "%20");
    format!("[{label}]({href})")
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
                    icon: IconSpec::Symbol("link".into()),
                    category: "Quicklink".into(),
                    priority: 5,
                    actions: quicklink_actions(
                        ql.url.is_some(),
                        ql.url.as_ref().or(ql.path.as_ref()).is_some_and(|s| s.contains(QUICKLINK_QUERY)),
                    ),
                    payload,
                }
            })
            .collect()
    }

    fn execute(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        let Some(ql) = self.config.quicklinks.iter().find(|ql| {
            StableCommandKey::new("builtin.quicklinks", &ql.id) == *stable_key
                && ql.url.as_ref() == payload.get("url")
                && ql.path.as_ref() == payload.get("path")
        }) else {
            return PluginActionOutcome::Error("Quicklink unavailable".into());
        };
        let Some(template) = ql.url.as_ref().or(ql.path.as_ref()) else {
            return PluginActionOutcome::Error("Quicklink missing URL or path".into());
        };
        let url = ql.url.is_some();
        let parameterized = template.contains(QUICKLINK_QUERY);
        // Copying the configured template or name never substitutes the current search.
        let arg = if matches!(action_id, "copy_template" | "copy_name") {
            "placeholder"
        } else if parameterized {
            fallback_text.unwrap_or_default()
        } else {
            ""
        };
        let resolved = if url {
            sanitize_quicklink_url(template, arg, &self.config.security.allowed_url_schemes)
        } else {
            sanitize_quicklink_path(template, parameterized.then_some(arg))
        };
        let target = match resolved {
            Ok(value) => value,
            Err(e) => return PluginActionOutcome::Error(e),
        };
        let (text, hud) = match action_id {
            "open" => return PluginActionOutcome::OpenTarget { target, hide_overlay: true },
            "copy_url" if url => (target, "Copied URL"),
            "copy_path" | "copy_url" if !url => (target, "Copied path"),
            "copy_markdown" if url => (quicklink_markdown(&ql.name, &target), "Copied Markdown link"),
            "copy_template" if parameterized => (template.clone(), "Copied template"),
            "copy_name" => (ql.name.clone(), "Copied name"),
            _ => return PluginActionOutcome::Error("Unsupported quicklink action".into()),
        };
        PluginActionOutcome::CopyToClipboard {
            text,
            concealed: false,
            hud: Some(hud.into()),
            hide_overlay: true,
        }
    }
}

#[cfg(test)]
mod quicklink_action_tests {
    use super::*;

    #[test]
    fn resolved_links_encode_input_and_templates_preserve_placeholders() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
        config.quicklinks[0].name = "Find [docs]".into();
        config.quicklinks[0].url = Some(format!("https://example.org/(find)?q={QUICKLINK_QUERY}"));
        let plugin = QuicklinksPlugin { config };
        let row = &plugin.root_items()[0];
        let run = |id| plugin.execute(&row.stable_key, id, &row.payload, Some("a & b"));
        for (action, expected) in [
            ("copy_url", "https://example.org/(find)?q=a%20%26%20b"),
            ("copy_markdown", r"[Find \[docs\]](https://example.org/%28find%29?q=a%20%26%20b)"),
            ("copy_template", row.payload["url"].as_str()),
            ("copy_name", "Find [docs]"),
        ] {
            assert!(row.actions.iter().any(|a| a.id.0 == action));
            assert!(matches!(run(action), PluginActionOutcome::CopyToClipboard { text, .. } if text == expected));
        }
        assert!(matches!(run("copy_path"), PluginActionOutcome::Error(_)));
        assert!(matches!(run("unknown"), PluginActionOutcome::Error(_)));
    }

    #[test]
    fn paths_offer_path_actions_and_validate_only_resolved_arguments() {
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
        config.quicklinks[0].url = None;
        config.quicklinks[0].path = Some(format!("~/dev/{QUICKLINK_QUERY}"));
        config.quicklinks[1].url = Some("https://example.org".into());
        let plugin = QuicklinksPlugin { config };
        let rows = plugin.root_items();
        let row = &rows[0];
        assert!(row.actions.iter().any(|a| a.id.0 == "copy_path"));
        assert!(!row.actions.iter().any(|a| a.id.0 == "copy_markdown"));
        assert!(!rows[1].actions.iter().any(|a| a.id.0 == "copy_template"));
        let run = |id, query| plugin.execute(&row.stable_key, id, &row.payload, Some(query));
        assert!(matches!(run("copy_path", "../bad"), PluginActionOutcome::Error(_)));
        assert!(matches!(run("copy_path", "docs"), PluginActionOutcome::CopyToClipboard { text, .. } if text == "~/dev/docs"));
        assert!(matches!(run("copy_template", "../bad"), PluginActionOutcome::CopyToClipboard { text, .. } if text == row.payload["path"]));
    }
}

pub mod scripts;
pub use scripts::ScriptsPlugin;
#[cfg(all(test, unix))]
use scripts::run_script;

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

// Both adapters entrust the client with the AeroGrid session. Never search PATH
// (including the current directory) or pass an unqualified name to `env`.
fn aerogrid_client() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        select_aerogrid_client(
            [
                "/usr/bin/aerospace",
                "/opt/homebrew/bin/aerospace",
                "/usr/local/bin/aerospace",
                "/run/current-system/sw/bin/aerospace",
                "/Applications/AeroGrid.app/Contents/MacOS/aerospace",
            ]
            .into_iter()
            .map(PathBuf::from),
        )
    }
    #[cfg(not(unix))]
    None
}

#[cfg(unix)]
fn select_aerogrid_client(mut candidates: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let user = rustix::process::geteuid().as_raw();
    candidates.find(|path| {
        path.is_absolute()
            && path.metadata().is_ok_and(|m| {
                m.is_file()
                    && (m.uid() == 0 || m.uid() == user)
                    && m.mode() & 0o111 != 0
                    && m.mode() & 0o022 == 0
            })
    })
}

/// Tier-0 Plugin: `builtin.aerogrid`
pub struct AeroGridPlugin {
    config: AeroCastConfig,
    client: Option<PathBuf>,
}

impl AeroGridPlugin {
    // As in workspaces, let the sibling client handle the IPC handshake and token.
    fn request(&self, args: &[&str], cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
        if self.config.aerogrid.enabled == "off" || cancelled() {
            return Err("AeroGrid command unavailable".into());
        }
        let client = self
            .client
            .as_ref()
            .ok_or("Install the AeroGrid aerospace client")?;
        let socket = self
            .config
            .aerogrid
            .socket_path
            .as_deref()
            .map(expand_tilde)
            .or_else(discover_aerogrid_socket)
            .filter(|p| p.is_absolute())
            .ok_or("No AeroGrid socket found")?;
        let mut cmd = Command::new(client);
        cmd.env("AEROSPACE_SOCKET", socket).args(args);
        dictionary::run_bounded_cmd(cmd, std::time::Duration::from_secs(3), cancelled)
            .ok_or_else(|| "AeroGrid command failed or timed out".into())
    }

    fn chooser(
        &self,
        windows: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PluginActionOutcome, String> {
        let (label, list, format) = if windows {
            (
                "Window",
                "list-windows",
                "%{window-id} %{app-name} %{window-title}",
            )
        } else {
            ("Workspace", "list-workspaces", "%{workspace}")
        };
        let data = self.request(&[list, "--all", "--format", format, "--json"], cancelled)?;
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&data).map_err(|_| "Invalid AeroGrid response")?;
        let options: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                if windows {
                    let id = row["window-id"].as_u64()?.to_string();
                    let app = row["app-name"].as_str().unwrap_or("Window");
                    let title = row["window-title"].as_str().unwrap_or("");
                    let text = format!("{app} — {title}")
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(160)
                        .collect::<String>();
                    Some((id, text))
                } else {
                    let name = row["workspace"].as_str()?;
                    (!name.trim().is_empty()
                        && name.len() <= 256
                        && !name.chars().any(char::is_control))
                    .then(|| (name.to_owned(), name.to_owned()))
                }
            })
            .take(256)
            .collect();
        let value = options
            .first()
            .ok_or("No AeroGrid targets available")?
            .0
            .clone();
        Ok(PluginActionOutcome::PushForm {
            title: format!("Switch {label}"),
            submit_label: "Switch".into(),
            fields: vec![cast_protocol::FormField {
                id: "target".into(),
                label: label.into(),
                placeholder: String::new(),
                kind: cast_protocol::FormFieldKind::Dropdown { options },
                value,
                required: true,
            }],
        })
    }

    fn dispatch(&self, args: &[&str], cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
        match self.request(args, cancelled) {
            Ok(_) => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: None,
                toast: None,
            },
            Err(e) => PluginActionOutcome::Error(e),
        }
    }
}

impl BuiltinPlugin for AeroGridPlugin {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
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
        );
        manifest.capabilities.exec_binaries.push("aerospace".into());
        manifest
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
        if (sock.is_none() || self.client.is_none()) && self.config.aerogrid.enabled == "auto" {
            return Vec::new();
        }

        let cmds = [
            (
                "switch-window",
                "AeroGrid: Switch Window",
                "Choose a managed window",
            ),
            (
                "switch-workspace",
                "AeroGrid: Switch Workspace",
                "Jump to an AeroGrid workspace",
            ),
            (
                "balance-sizes",
                "AeroGrid: Balance Window Sizes",
                "Equalize splits in current workspace",
            ),
            (
                "reload-config",
                "AeroGrid: Reload Config",
                "Reload ~/.aerogrid.toml",
            ),
        ];

        cmds.into_iter()
            .map(|(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.aerogrid", id),
                plugin_id: PluginId::new("builtin.aerogrid"),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec!["aerogrid".into(), "wm".into(), "window".into()],
                icon: IconSpec::Symbol("layout-grid".into()),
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
        action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(stable_key, action_id, payload, fallback_text, &|| false)
    }

    fn execute_cancellable(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        _payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if action_id != "run" || stable_key.plugin_id() != Some("builtin.aerogrid") {
            return PluginActionOutcome::Error("Invalid AeroGrid action".into());
        }
        match stable_key.command_id() {
            Some(id @ ("balance-sizes" | "reload-config")) => self.dispatch(&[id], cancelled),
            Some(id @ ("switch-window" | "switch-workspace")) => self
                .chooser(id == "switch-window", cancelled)
                .unwrap_or_else(PluginActionOutcome::Error),
            _ => PluginActionOutcome::Error("Unknown AeroGrid command".into()),
        }
    }

    fn submit_form(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let target = values.get("target").map(String::as_str).unwrap_or_default();
        match key.as_str() {
            "builtin.aerogrid:switch-window" if target.parse::<u64>().is_ok() => {
                self.dispatch(&["focus", "--window-id", target], cancelled)
            }
            "builtin.aerogrid:switch-workspace"
                if !target.trim().is_empty()
                    && target.len() <= 256
                    && !target.chars().any(char::is_control) =>
            {
                self.dispatch(&["workspace", "--", target], cancelled)
            }
            _ => PluginActionOutcome::Error("Invalid AeroGrid target".into()),
        }
    }
}

pub mod system;

use cast_platform::settings::SettingsPane;

fn settings_panes(profile: cast_platform::OsProfile) -> &'static [SettingsPane] {
    match profile {
        cast_platform::OsProfile::Macos => MACOS_SETTINGS_PANES,
        cast_platform::OsProfile::Windows => cast_platform::settings::WINDOWS,
        _ => &[],
    }
}

const MACOS_SETTINGS_PANES: &[SettingsPane] = &[
    SettingsPane {
        id: "settings-software-update",
        title: "Software Update",
        keywords: &[
            "update",
            "upgrade",
            "macos",
            "os",
            "patch",
            "version",
            "system settings",
        ],
        url: "x-apple.systempreferences:com.apple.Software-Update-Settings.extension",
    },
    SettingsPane {
        id: "settings-wifi",
        title: "Wi-Fi",
        keywords: &["wifi", "wireless", "internet", "network", "ssid"],
        url: "x-apple.systempreferences:com.apple.wifi-settings-extension",
    },
    SettingsPane {
        id: "settings-bluetooth",
        title: "Bluetooth",
        keywords: &["headphones", "airpods", "wireless", "devices"],
        url: "x-apple.systempreferences:com.apple.BluetoothSettings",
    },
    SettingsPane {
        id: "settings-network",
        title: "Network",
        keywords: &["vpn", "ethernet", "dns", "ip", "proxy", "firewall"],
        url: "x-apple.systempreferences:com.apple.Network-Settings.extension",
    },
    SettingsPane {
        id: "settings-sound",
        title: "Sound",
        keywords: &[
            "audio",
            "volume",
            "microphone",
            "mic",
            "speakers",
            "output",
            "input",
        ],
        url: "x-apple.systempreferences:com.apple.Sound-Settings.extension",
    },
    SettingsPane {
        id: "settings-displays",
        title: "Displays",
        keywords: &[
            "monitor",
            "screen",
            "resolution",
            "brightness",
            "night shift",
            "refresh rate",
        ],
        url: "x-apple.systempreferences:com.apple.Displays-Settings.extension",
    },
    SettingsPane {
        id: "settings-notifications",
        title: "Notifications",
        keywords: &["alerts", "banners", "dnd", "focus"],
        url: "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
    },
    SettingsPane {
        id: "settings-appearance",
        title: "Appearance",
        keywords: &["dark mode", "light mode", "theme", "accent color"],
        url: "x-apple.systempreferences:com.apple.Appearance-Settings.extension",
    },
    SettingsPane {
        id: "settings-keyboard",
        title: "Keyboard",
        keywords: &[
            "shortcuts",
            "hotkeys",
            "keybindings",
            "input sources",
            "dictation",
        ],
        url: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension",
    },
    SettingsPane {
        id: "settings-trackpad",
        title: "Trackpad",
        keywords: &["gestures", "scroll", "tap to click", "mouse"],
        url: "x-apple.systempreferences:com.apple.Trackpad-Settings.extension",
    },
    SettingsPane {
        id: "settings-mouse",
        title: "Mouse",
        keywords: &["pointer", "cursor", "scroll"],
        url: "x-apple.systempreferences:com.apple.Mouse-Settings.extension",
    },
    SettingsPane {
        id: "settings-battery",
        title: "Battery",
        keywords: &["power", "energy", "low power", "charging"],
        url: "x-apple.systempreferences:com.apple.Battery-Settings.extension",
    },
    SettingsPane {
        id: "settings-privacy",
        title: "Privacy & Security",
        keywords: &[
            "permissions",
            "accessibility",
            "screen recording",
            "camera",
            "microphone",
            "filevault",
            "gatekeeper",
        ],
        url: "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension",
    },
    SettingsPane {
        id: "settings-lock-screen",
        title: "Lock Screen",
        keywords: &["screensaver", "sleep", "password", "timeout"],
        url: "x-apple.systempreferences:com.apple.Lock-Screen-Settings.extension",
    },
    SettingsPane {
        id: "settings-users",
        title: "Users & Groups",
        keywords: &["accounts", "login", "password", "admin"],
        url: "x-apple.systempreferences:com.apple.Users-Groups-Settings.extension",
    },
    SettingsPane {
        id: "settings-general",
        title: "General Settings",
        keywords: &["about", "airdrop", "time machine", "system settings"],
        url: "x-apple.systempreferences:com.apple.systempreferences.GeneralSettings",
    },
    SettingsPane {
        id: "settings-storage",
        title: "Storage",
        keywords: &["disk", "space", "cleanup", "drive"],
        url: "x-apple.systempreferences:com.apple.settings.Storage",
    },
    SettingsPane {
        id: "settings-login-items",
        title: "Login Items & Extensions",
        keywords: &["startup", "autostart", "launch agents", "background"],
        url: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
    },
    SettingsPane {
        id: "settings-desktop-dock",
        title: "Desktop & Dock",
        keywords: &[
            "dock",
            "stage manager",
            "hot corners",
            "mission control",
            "spaces",
            "menubar",
        ],
        url: "x-apple.systempreferences:com.apple.Desktop-Settings.extension",
    },
    SettingsPane {
        id: "settings-printers",
        title: "Printers & Scanners",
        keywords: &["print", "printer", "scanner"],
        url: "x-apple.systempreferences:com.apple.Print-Scan-Settings.extension",
    },
    SettingsPane {
        id: "settings-date-time",
        title: "Date & Time",
        keywords: &["clock", "timezone", "24 hour"],
        url: "x-apple.systempreferences:com.apple.Date-Time-Settings.extension",
    },
    SettingsPane {
        id: "settings-accessibility",
        title: "Accessibility",
        keywords: &["zoom", "voiceover", "display", "motion", "contrast"],
        url: "x-apple.systempreferences:com.apple.Accessibility-Settings.extension",
    },
];

/// Tier-0 Plugin: `builtin.system`
pub struct SystemPlugin {
    backend: Arc<dyn PlatformBackend>,
}

impl BuiltinPlugin for SystemPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.system",
            "AeroCast & System Commands",
            "System controls, audio, processes, config and diagnostics",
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
            (
                "doctor",
                "AeroCast Doctor",
                "Inspect platform capabilities, plugins, and IPC health",
            ),
            (
                "plugins",
                "Installed Plugins",
                "View loaded Tier 0–3 plugins and capabilities",
            ),
            (
                "battery-status",
                "Battery Status",
                "Show current battery charge and power state",
            ),
            (
                "eject-disks",
                "Eject Disks",
                "Choose a removable volume to unmount and eject",
            ),
        ];
        let mut entries: Vec<CatalogEntry> = items
            .into_iter()
            .chain(
                system::COMMANDS
                    .iter()
                    .map(|&(id, title, subtitle, ref cmd)| {
                        let subtitle =
                            system::unavailable(cmd, self.backend.profile()).unwrap_or(subtitle);
                        (id, title, subtitle)
                    }),
            )
            .map(|(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.system", id),
                plugin_id: PluginId::new("builtin.system"),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec![
                    "aerocast".into(),
                    "settings".into(),
                    id.into(),
                    subtitle.into(),
                ],
                icon: IconSpec::Symbol(system::icon_name(id).into()),
                category: "AeroCast".into(),
                priority: 8,
                actions: system::actions(id, title, self.backend.profile()),
                payload: BTreeMap::new(),
            })
            .collect();

        let profile = self.backend.profile();
        entries.extend(settings_panes(profile).iter().map(|pane| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.system", pane.id),
                plugin_id: PluginId::new("builtin.system"),
                title: pane.title.into(),
                subtitle: Some("System Settings".into()),
                keywords: pane.keywords.iter().map(|k| (*k).into()).collect(),
                icon: if profile == cast_platform::OsProfile::Macos {
                    IconSpec::AppPath("/System/Applications/System Settings.app".into())
                } else {
                    IconSpec::Symbol("settings".into())
                },
                category: "System Settings".into(),
                priority: 6,
                actions: system::actions(pane.id, pane.title, profile),
                payload: BTreeMap::new(),
        }));

        entries
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.system:eject-disks" && action == "run")
            .then_some("Choose a removable disk to eject…")
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        system::search_disks(self.backend.as_ref(), query, limit, cancelled)
    }

    fn execute(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(stable_key, action_id, payload, fallback_text, &|| false)
    }

    fn execute_cancellable(
        &self,
        stable_key: &StableCommandKey,
        action_id: &str,
        payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if stable_key.plugin_id() != Some("builtin.system") {
            return PluginActionOutcome::Error("unknown system command".into());
        }
        if action_id == "eject-disk"
            && stable_key
                .command_id()
                .is_some_and(|id| id.starts_with("eject-disk-"))
        {
            let disk = payload.get("disk").map(String::as_str).unwrap_or("");
            return system::eject_disk_outcome(self.backend.as_ref(), disk, cancelled);
        }
        if action_id != "run"
            && !(action_id == "open"
                && stable_key.command_id().is_some_and(|id| id.starts_with("settings-")))
        {
            return system::execute_related(
                self.backend.as_ref(),
                stable_key.command_id().unwrap_or_default(),
                action_id,
                cancelled,
            );
        }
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
            Some("battery-status") => {
                system::battery_status_outcome(self.backend.as_ref(), cancelled)
            }
            Some("eject-disks") => PluginActionOutcome::PushSearch {
                placeholder: "Choose a removable disk to eject…".into(),
            },
            Some("confetti") => system::confetti_outcome(),
            Some(id) if action_id == "open" => {
                if let Some(pane) = settings_panes(self.backend.profile()).iter().find(|p| p.id == id) {
                    PluginActionOutcome::OpenTarget {
                        target: pane.url.into(),
                        hide_overlay: true,
                    }
                } else {
                    PluginActionOutcome::Error("unknown system command".into())
                }
            }
            _ => PluginActionOutcome::Error("unknown system command".into()),
        }
    }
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
        let script = if cfg!(windows) { "run.py" } else { "run.sh" };
        for name in ["alpha", "bravo"] {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(
                dir.join(script),
                format!(
                    "# @raycast.schemaVersion 1\n# @raycast.title {name}\n# @raycast.mode compact\n"
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(
                    dir.join(script),
                    std::fs::Permissions::from_mode(0o700),
                )
                .unwrap();
            }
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
    fn apps_plugin_omits_file_path_subtitle_while_preserving_path_actions() {
        let app_path = PathBuf::from("/Applications/Safari.app");
        let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend {
            apps: std::sync::Mutex::new(vec![InstalledApp {
                app_id: "com.apple.Safari".into(),
                name: "Safari".into(),
                path: app_path.clone(),
                keywords: vec!["browser".into()],
            }]),
            ..Default::default()
        });
        let plugin = AppsPlugin { backend };
        let items = plugin.root_items();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.title, "Safari");
        assert_eq!(item.subtitle, None);
        assert_eq!(item.icon, IconSpec::AppPath("/Applications/Safari.app".into()));
        assert_eq!(
            item.payload.get("path").map(String::as_str),
            Some("/Applications/Safari.app")
        );
        assert_eq!(
            plugin.execute(&item.stable_key, "copy_path", &item.payload, None),
            PluginActionOutcome::CopyToClipboard {
                text: "/Applications/Safari.app".into(),
                concealed: false,
                hud: Some("Copied App Path".into()),
                hide_overlay: true,
            }
        );
    }

    #[test]
    fn audit_grid_unavailable() {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        config.aerogrid.enabled = "always".into();
        config.aerogrid.socket_path = Some("/nonexistent/aerogrid.sock".into());
        let grid = AeroGridPlugin {
            config,
            client: None,
        };
        for entry in grid.root_items() {
            assert!(matches!(
                grid.execute(&entry.stable_key, "run", &entry.payload, None),
                PluginActionOutcome::Error(_)
            ));
        }
    }

    #[test]
    #[cfg(unix)]
    fn grid_client_ignores_relative_and_unsafe_candidates() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut candidates = vec![PathBuf::from("aerospace"), dir.path().to_owned()];
        for mode in [0o600, 0o777, 0o775, 0o755, 0o700] {
            let path = dir.path().join(format!("{mode}"));
            std::fs::write(&path, []).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            candidates.push(path);
        }
        assert_eq!(select_aerogrid_client(candidates[..5].iter().cloned()), None);
        assert_eq!(
            select_aerogrid_client(candidates.iter().cloned()),
            Some(candidates[5].clone())
        );
    }

    #[test]
    #[cfg(unix)]
    fn audit_grid_client_dispatch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let client = dir.path().join("aerospace");
        std::fs::write(
            &client,
            r#"#!/bin/sh
[ "$AEROSPACE_SOCKET" = "/tmp/mock.socket" ] || exit 9
case "$1" in
  list-workspaces) echo '[{"workspace":"Space One"}]' ;;
  list-windows) echo '[{"window-id":7,"app-name":"Editor","window-title":"File"}]' ;;
  workspace) [ "$2" = "--" ] && [ "$3" = "Space One" ] ;;
  focus) [ "$2" = "--window-id" ] && [ "$3" = "7" ] ;;
  balance-sizes) exit 0 ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        config.aerogrid.socket_path = Some("/tmp/mock.socket".into());
        let grid = AeroGridPlugin {
            config,
            client: Some(client),
        };
        let key = |id| StableCommandKey::new("builtin.aerogrid", id);
        let run = |id| grid.execute(&key(id), "run", &BTreeMap::new(), None);
        assert!(matches!(
            run("balance-sizes"),
            PluginActionOutcome::Done { .. }
        ));
        assert!(matches!(
            run("reload-config"),
            PluginActionOutcome::Error(_)
        ));
        for (id, target) in [("switch-workspace", "Space One"), ("switch-window", "7")] {
            let PluginActionOutcome::PushForm { fields, .. } = run(id) else {
                panic!("expected chooser")
            };
            assert_eq!(fields[0].value, target);
            let values = BTreeMap::from([(fields[0].id.clone(), target.into())]);
            assert!(matches!(
                grid.submit_form(&key(id), &values, &|| false),
                PluginActionOutcome::Done { .. }
            ));
        }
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
        let calc = plugins
            .iter()
            .find(|p| p.manifest().id.as_str() == "builtin.calc")
            .unwrap();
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
            ql.execute(
                &StableCommandKey::new("builtin.quicklinks", "bad"),
                "open",
                &payload,
                Some("x")
            ),
            PluginActionOutcome::Error(_)
        ));

        let mut path_payload = BTreeMap::new();
        path_payload.insert("path".into(), "~/dev/{argument name=\"query\"}".into());
        assert!(matches!(
            ql.execute(
                &StableCommandKey::new("builtin.quicklinks", "p"),
                "open",
                &path_payload,
                Some("../../etc/passwd")
            ),
            PluginActionOutcome::Error(_)
        ));
    }

    #[test]
    fn system_plugin_macos_settings_panes_gated_by_profile_and_closed_table() {
        let mac_backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        });
        let mac_plugin = SystemPlugin {
            backend: mac_backend,
        };
        let mac_items = mac_plugin.root_items();
        let pane_item = mac_items
            .iter()
            .find(|item| item.stable_key.command_id() == Some("settings-software-update"))
            .expect("settings-software-update should be exposed on macOS");
        assert_eq!(pane_item.title, "Software Update");
        assert_eq!(pane_item.subtitle.as_deref(), Some("System Settings"));
        assert_eq!(pane_item.category, "System Settings");
        assert_eq!(pane_item.priority, 6);
        assert_eq!(
            pane_item.icon,
            IconSpec::AppPath("/System/Applications/System Settings.app".into())
        );

        let key = StableCommandKey::new("builtin.system", "settings-software-update");
        let mut spoofed_payload = BTreeMap::new();
        spoofed_payload.insert("url".into(), "file:///etc/passwd".into());
        assert_eq!(
            mac_plugin.execute(&key, "open", &spoofed_payload, None),
            PluginActionOutcome::OpenTarget {
                target: "x-apple.systempreferences:com.apple.Software-Update-Settings.extension"
                    .into(),
                hide_overlay: true,
            }
        );
        assert!(matches!(
            mac_plugin.execute(&key, "run", &BTreeMap::new(), None),
            PluginActionOutcome::Error(_)
        ));

        let linux_backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::LinuxWaylandLayerShell),
            ..Default::default()
        });
        let linux_plugin = SystemPlugin {
            backend: linux_backend,
        };
        assert!(!linux_plugin.root_items().iter().any(|item| {
            item.stable_key
                .command_id()
                .is_some_and(|id| id.starts_with("settings-"))
        }));
        assert!(matches!(
            linux_plugin.execute(&key, "open", &BTreeMap::new(), None),
            PluginActionOutcome::Error(_)
        ));
    }
}
