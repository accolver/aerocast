#![forbid(unsafe_code)]

//! Tier-0 Built-In Plugins dogfooding `cast-plugin-api`:
//! - `builtin.apps`: OS application launcher
//! - `builtin.calc`: Live inline calculator, unit & base converter
//! - `builtin.quicklinks`: Parameterized URL & local path quicklinks
//! - `builtin.aerogrid`: Sibling AeroGrid IPC integration (auto-hidden if AeroGrid is absent)
//! - `builtin.system`: Built-in AeroCast & system utility commands

mod emoji;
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
pub mod clipboard;

mod config_edit;
#[cfg(test)]
mod file_tests;
mod files;
mod markets;
use config_edit::edit_config;

mod ai;
mod browser;
mod calc_history;
mod calendar;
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
mod sync;
mod themes;
mod translate;
mod uninstaller;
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
        Box::new(files::FilesPlugin(backend.clone())),
        Box::new(clipboard::Clipboard(config.clipboard.enabled)),
        Box::new(QuicklinksPlugin {
            config: config.clone(),
        }),
        Box::new(ScriptsPlugin {
            config: config.clone(),
        }),
        Box::new(snippets),
        Box::new(EmojiPlugin),
        Box::new(AeroGridPlugin {
            config: config.clone(),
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
                    subtitle: None,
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
                        ActionNode {
                            id: ActionId("copy_name".into()),
                            title: "Copy App Name".into(),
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
    }
}

fn inline_answer(id: &str, res: cast_calc::CalcResult) -> InlineProviderResult {
    InlineProviderResult {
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

pub mod scripts;
pub use scripts::ScriptsPlugin;
#[cfg(all(test, unix))]
use scripts::run_script;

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
            (
                "switch-window",
                "AeroGrid: Switch Window",
                "Fuzzy search managed windows",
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

pub mod system;

struct SettingsPane {
    id: &'static str,
    title: &'static str,
    keywords: &'static [&'static str],
    url: &'static str,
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
                    .map(|&(id, title, subtitle, _)| (id, title, subtitle)),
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
                    destructive: system::command(id).is_some_and(|cmd| cmd.destructive()),
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect();

        if self.backend.profile() == cast_platform::OsProfile::Macos {
            entries.extend(MACOS_SETTINGS_PANES.iter().map(|pane| CatalogEntry {
                stable_key: StableCommandKey::new("builtin.system", pane.id),
                plugin_id: PluginId::new("builtin.system"),
                title: pane.title.into(),
                subtitle: Some("System Settings".into()),
                keywords: pane.keywords.iter().map(|k| (*k).into()).collect(),
                icon: IconSpec::AppPath("/System/Applications/System Settings.app".into()),
                category: "System Settings".into(),
                priority: 6,
                actions: vec![ActionNode {
                    id: ActionId("open".into()),
                    title: "Open Settings Pane".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            }));
        }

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
        if action_id == "eject-disk" {
            let disk = payload.get("disk").map(String::as_str).unwrap_or("");
            return system::eject_disk_outcome(self.backend.as_ref(), disk, cancelled);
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
            Some(id)
                if self.backend.profile() == cast_platform::OsProfile::Macos
                    && action_id == "open" =>
            {
                if let Some(pane) = MACOS_SETTINGS_PANES.iter().find(|p| p.id == id) {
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
        for name in ["alpha", "bravo"] {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(
                dir.join("run.sh"),
                format!(
                    "# @raycast.schemaVersion 1\n# @raycast.title {name}\n# @raycast.mode compact\n"
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(
                    dir.join("run.sh"),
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
