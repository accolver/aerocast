#![forbid(unsafe_code)]

//! Declarative `~/.aerocast.toml` configuration with 2-axis 5-profile layering,
//! additive password-manager denylists, hard numeric bounds, and pluggable plugin overrides.

use cast_platform::OsProfile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
mod shortcuts;
pub use shortcuts::shortcut_label;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AeroCastConfig {
    pub config_version: u32,
    pub general: GeneralConfig,
    pub search: SearchConfig,
    pub security: SecurityConfig,
    pub ipc: IpcConfig,
    pub clipboard: ClipboardConfig,
    pub scripts: ScriptsConfig,
    pub snippets: SnippetsConfig,
    pub extensions: ExtensionsConfig,
    pub calendar: CalendarConfig,
    pub sync: SyncConfig,
    pub aerogrid: AeroGridConfig,
    pub plugins_runtime: PluginRuntimeConfig,
    pub plugin_overrides: BTreeMap<String, PluginOverrideConfig>,
    pub aliases: BTreeMap<String, String>,
    pub hotkeys: BTreeMap<String, String>,
    pub quicklinks: Vec<QuicklinkConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetsConfig {
    pub file: String,
    pub auto_expand: bool,
    #[serde(default = "default_trigger")]
    pub expand_trigger: String,
    #[serde(default = "default_boundary")]
    pub word_boundary: String,
    #[serde(default)]
    pub expand_delay_ms: u16,
    #[serde(default = "default_on")]
    pub paste_on_expand: bool,
    pub expand_excluded_apps: Vec<String>,
}

fn default_on() -> bool {
    true
}

fn default_trigger() -> String {
    "delimiter".into()
}

fn default_boundary() -> String {
    "exact".into()
}

impl SnippetsConfig {
    /// Builds the effective snippet auto-expansion denylist for `profile`, always merging
    /// built-in password manager exclusions with user-configured `expand_excluded_apps`.
    pub fn effective_expand_excluded_apps(&self, profile: OsProfile) -> Vec<String> {
        let mut merged = default_excluded_apps(profile);
        for app in &self.expand_excluded_apps {
            let norm = app.to_ascii_lowercase();
            if !merged.contains(&norm) {
                merged.push(norm);
            }
        }
        merged
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionsConfig {
    pub directories: Vec<String>,
    pub node_path: Option<String>,
    pub auto_reload: bool,
    pub memory_limit_mb: usize,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarConfig {
    pub sources: Vec<String>,
    pub eventkit: String,
    pub feeds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConfig {
    pub include: Vec<String>,
    #[serde(default = "backup_off")]
    pub backup_frequency: String,
}

fn backup_off() -> String {
    "off".into()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EscapeBehavior {
    #[default]
    Clear,
    Hide,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NavigationMode {
    #[default]
    Default,
    Vim,
    Emacs,
    Both,
}

impl NavigationMode {
    pub const CHOICES: [&'static str; 4] = ["default", "vim", "emacs", "both"];

    pub fn as_str(self) -> &'static str {
        Self::CHOICES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherDisplay {
    #[default]
    Primary,
    Pointer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default)]
    pub auto_switch_input_source: bool,
    #[serde(default)]
    pub show_hyper: bool,
    #[serde(default)]
    pub display: LauncherDisplay,
    #[serde(default)]
    pub navigation_mode: NavigationMode,
    #[serde(default)]
    pub escape_behavior: EscapeBehavior,
    #[serde(default = "default_on")]
    pub page_navigation: bool,
    pub hotkey: String,
    pub theme: String,
    pub show_tray_icon: bool,
    pub start_at_login: bool,
    pub dismiss_on_blur: bool,
    pub clear_query_after_hide_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchConfig {
    #[serde(default)]
    pub search_history: bool,
    #[serde(default = "default_on")]
    pub include_files: bool,
    #[serde(default)]
    pub include_contacts: bool,
    #[serde(default = "default_sensitivity")]
    pub sensitivity: String,
    #[serde(default)]
    pub disabled_commands: std::collections::BTreeSet<String>,
    pub currency_refresh: String,
    pub default_currency: String,
    pub max_results: usize,
    pub show_calculator: bool,
    pub excluded_apps: Vec<String>,
    pub fallback_commands: Vec<String>,
}

fn default_sensitivity() -> String {
    "medium".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityConfig {
    pub allowed_url_schemes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcConfig {
    pub allow_cli_clipboard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardConfig {
    pub enabled: bool,
    #[serde(default = "default_on")]
    pub auto_ocr: bool,
    #[serde(default = "default_on")]
    pub recognize_types: bool,
    pub max_items: usize,
    pub max_item_mb: usize,
    pub max_total_mb: usize,
    pub retention_days: u32,
    pub default_action: String,
    pub allow_unknown_source: bool,
    pub use_default_excluded_apps: bool,
    pub excluded_apps: Vec<String>,
    pub allow_apps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptsConfig {
    pub directories: Vec<String>,
    pub default_timeout_secs: u64,
    pub allow_windows_batch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AeroGridConfig {
    pub enabled: String,
    pub socket_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginRuntimeConfig {
    pub idle_reap_secs: u64,
    pub default_memory_limit_mb: usize,
    pub inline_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginOverrideConfig {
    pub enabled: bool,
    pub priority: i32,
    pub prefix: Option<String>,
    pub preferences: BTreeMap<String, String>,
}

impl Default for PluginOverrideConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            priority: 0,
            prefix: None,
            preferences: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuicklinkConfig {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub path: Option<String>,
    pub alias: Option<String>,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("TOML parse error: {0}")]
    Parse(String),
    #[error("config validation failed:\n{}", .0.join("\n"))]
    Validation(Vec<String>),
}

impl AeroCastConfig {
    /// Embedded defaults resolved for a specific OS profile (Layer A).
    pub fn default_for_profile(profile: OsProfile) -> Self {
        let mut aliases = BTreeMap::new();
        aliases.insert("builtin.clipboard:history".into(), "cb".into());
        aliases.insert("builtin.aerogrid:switch-window".into(), "w".into());

        let mut hotkeys = BTreeMap::new();
        hotkeys.insert("builtin.clipboard:history".into(), "mod-shift-v".into());

        Self {
            config_version: 1,
            general: GeneralConfig {
                navigation_mode: NavigationMode::default(),
                escape_behavior: EscapeBehavior::default(),
                page_navigation: true,
                hotkey: "alt-space".into(),
                theme: "dark".into(),
                show_tray_icon: true,
                start_at_login: false,
                display: LauncherDisplay::Primary,
                auto_switch_input_source: false,
                show_hyper: false,
                dismiss_on_blur: true,
                clear_query_after_hide_secs: 30,
            },
            search: SearchConfig {
                search_history: false,
                include_files: true,
                include_contacts: false,
                sensitivity: default_sensitivity(),
                disabled_commands: Default::default(),
                currency_refresh: "off".into(),
                default_currency: "USD".into(),
                max_results: 50,
                show_calculator: true,
                excluded_apps: Vec::new(),
                fallback_commands: vec!["builtin.quicklinks:web-search".into()],
            },
            security: SecurityConfig {
                allowed_url_schemes: vec!["https".into(), "http".into(), "mailto".into()],
            },
            ipc: IpcConfig {
                allow_cli_clipboard: false,
            },
            clipboard: ClipboardConfig {
                auto_ocr: true,
                recognize_types: true,
                enabled: false,
                max_items: 1000,
                max_item_mb: 10,
                max_total_mb: 250,
                retention_days: 30,
                default_action: "paste".into(),
                allow_unknown_source: true,
                use_default_excluded_apps: true,
                excluded_apps: default_excluded_apps(profile),
                allow_apps: Vec::new(),
            },
            scripts: ScriptsConfig {
                directories: vec!["~/.config/aerocast/scripts".into()],
                default_timeout_secs: 30,
                allow_windows_batch: false,
            },
            aerogrid: AeroGridConfig {
                enabled: "auto".into(),
                socket_path: None,
            },
            plugins_runtime: PluginRuntimeConfig {
                idle_reap_secs: 60,
                default_memory_limit_mb: 64,
                inline_timeout_ms: 25,
            },
            plugin_overrides: BTreeMap::new(),
            aliases,
            hotkeys,
            snippets: SnippetsConfig {
                expand_trigger: default_trigger(),
                word_boundary: default_boundary(),
                expand_delay_ms: 0,
                paste_on_expand: true,
                file: "~/.config/aerocast/snippets.toml".into(),
                auto_expand: false,
                expand_excluded_apps: Vec::new(),
            },
            extensions: ExtensionsConfig {
                directories: vec!["~/.config/aerocast/plugins".into()],
                node_path: None,
                auto_reload: false,
                memory_limit_mb: 128,
                timeout_secs: 30,
            },
            calendar: CalendarConfig {
                sources: Vec::new(),
                eventkit: "auto".into(),
                feeds: Vec::new(),
            },
            sync: SyncConfig {
                backup_frequency: backup_off(),
                include: vec![
                    "config".into(),
                    "snippets".into(),
                    "favorites".into(),
                    "workspaces".into(),
                ],
            },
            quicklinks: vec![
                QuicklinkConfig {
                    id: "web-search".into(),
                    name: "Web Search (DuckDuckGo)".into(),
                    url: Some("https://duckduckgo.com/?q={argument name=\"query\"}".into()),
                    path: None,
                    alias: Some("ddg".into()),
                },
                QuicklinkConfig {
                    id: "github-search".into(),
                    name: "Search GitHub".into(),
                    url: Some("https://github.com/search?q={argument name=\"query\"}".into()),
                    path: None,
                    alias: Some("gh".into()),
                },
            ],
        }
    }

    /// Parses `~/.aerocast.toml` with 2-axis layering onto `profile` defaults and strict bounds checking.
    pub fn parse_for_profile(toml_src: &str, profile: OsProfile) -> Result<Self, ConfigError> {
        let mut cfg = Self::default_for_profile(profile);
        let raw: toml::Value = toml::from_str(toml_src).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let Some(root) = raw.as_table() else {
            return Err(ConfigError::Parse("root must be a TOML table".into()));
        };

        let mut errors = Vec::new();
        if let Some(v) = root.get("config-version").and_then(|v| v.as_integer()) {
            if v != 1 {
                errors.push(format!("unsupported config-version {v}; expected 1"));
            }
            cfg.config_version = v as u32;
        }

        // Keep explicit exclusions separate from defaults until all layers are applied.
        cfg.clipboard.excluded_apps.clear();
        apply_layer(&mut cfg, root, &mut errors);

        // Apply `[os.<family>]` overlay if present
        if let Some(os) = root.get("os") {
            let os_tbl = os
                .as_table()
                .ok_or_else(|| ConfigError::Parse("os must be a table".into()))?;
            if let Some(family) = os_tbl.get(profile.family()) {
                let fam_tbl = family
                    .as_table()
                    .ok_or_else(|| ConfigError::Parse("os family must be a table".into()))?;
                apply_layer(&mut cfg, fam_tbl, &mut errors);
            }
        }

        // Additive normalized password-manager denylist
        let allowed: Vec<String> = cfg
            .clipboard
            .allow_apps
            .iter()
            .map(|a| a.to_ascii_lowercase())
            .collect();
        if cfg.clipboard.use_default_excluded_apps {
            let mut merged = default_excluded_apps(profile);
            for app in &cfg.clipboard.excluded_apps {
                let norm = app.to_ascii_lowercase();
                if !merged.contains(&norm) {
                    merged.push(norm);
                }
            }
            merged.retain(|a| !allowed.contains(a));
            cfg.clipboard.excluded_apps = merged;
        } else {
            cfg.clipboard.excluded_apps = cfg
                .clipboard
                .excluded_apps
                .iter()
                .map(|a| a.to_ascii_lowercase())
                .filter(|a| !allowed.contains(a))
                .collect();
        }

        // Hard numeric bounds
        if !(2..=10_000).contains(&cfg.clipboard.max_items) {
            errors.push("clipboard.max-items must be within 2..=10000".into());
        }
        if !(1..=50).contains(&cfg.clipboard.max_item_mb) {
            errors.push("clipboard.max-item-mb must be within 1..=50".into());
        }
        if !(10..=1024).contains(&cfg.clipboard.max_total_mb) {
            errors.push("clipboard.max-total-mb must be within 10..=1024".into());
        }
        if cfg.clipboard.max_item_mb > cfg.clipboard.max_total_mb {
            errors.push("clipboard.max-item-mb cannot exceed clipboard.max-total-mb".into());
        }
        if !(1..=300).contains(&cfg.scripts.default_timeout_secs) {
            errors.push("scripts.default-timeout-secs must be within 1..=300".into());
        }
        if !(5..=200).contains(&cfg.search.max_results) {
            errors.push("search.max-results must be within 5..=200".into());
        }
        if !(10..=600).contains(&cfg.plugins_runtime.idle_reap_secs) {
            errors.push("plugins.runtime.idle-reap-secs must be within 10..=600".into());
        }
        if !(16..=256).contains(&cfg.plugins_runtime.default_memory_limit_mb) {
            errors.push("plugins.runtime.default-memory-limit-mb must be within 16..=256".into());
        }
        if !(16..=1024).contains(&cfg.extensions.memory_limit_mb) {
            errors.push("extensions.memory-limit-mb must be within 16..=1024".into());
        }
        if !(1..=300).contains(&cfg.extensions.timeout_secs) {
            errors.push("extensions.timeout-secs must be within 1..=300".into());
        }

        let mut ids = std::collections::HashSet::new();
        for ql in &cfg.quicklinks {
            if !ids.insert(&ql.id) {
                errors.push(format!("duplicate quicklink id '{}'", ql.id));
            }
            if ql.url.is_some() && ql.path.is_some() {
                errors.push(format!(
                    "quicklink '{}' cannot set both `url` and `path`",
                    ql.id
                ));
            }
            if ql.url.is_none() && ql.path.is_none() {
                errors.push(format!(
                    "quicklink '{}' must set either `url` or `path`",
                    ql.id
                ));
            }
        }

        // A suggested alias must never displace an existing user binding or
        // undo an explicit empty-string removal on either layer.
        const TASK_SEARCH: &str = "builtin.todoist:search";
        let defines_alias = |layer: &toml::Value| {
            layer.get("aliases").and_then(|a| a.get(TASK_SEARCH)).is_some()
        };
        if cfg.is_plugin_enabled("builtin.todoist")
            && !defines_alias(&raw)
            && !raw.get("os").and_then(|os| os.get(profile.family())).is_some_and(defines_alias)
            && !cfg.aliases.values().any(|a| a.eq_ignore_ascii_case("t"))
            && !cfg.quicklinks.iter().filter_map(|q| q.alias.as_ref()).any(|a| a.eq_ignore_ascii_case("t"))
        {
            cfg.aliases.insert(TASK_SEARCH.into(), "t".into());
        }
        shortcuts::validate(&cfg, &mut errors);
        if !errors.is_empty() {
            return Err(ConfigError::Validation(errors));
        }
        Ok(cfg)
    }

    pub fn is_plugin_enabled(&self, plugin_id: &str) -> bool {
        self.plugin_overrides
            .get(plugin_id)
            .map(|o| o.enabled)
            .unwrap_or(plugin_id != "builtin.todoist")
    }
}

fn apply_layer(cfg: &mut AeroCastConfig, table: &toml::map::Map<String, toml::Value>, errors: &mut Vec<String>) {
    if let Some(general_tbl) = table.get("general").and_then(|v| v.as_table()) {
        if let Some(value) = general_tbl.get("display") {
            match value.clone().try_into() {
                Ok(display) => cfg.general.display = display,
                Err(_) => errors.push("general.display must be primary or pointer".into()),
            }
        }
        if let Some(value) = general_tbl.get("escape-behavior") {
            match value.clone().try_into() {
                Ok(behavior) => cfg.general.escape_behavior = behavior,
                Err(_) => errors.push("general.escape-behavior must be clear or hide".into()),
            }
        }
        if let Some(value) = general_tbl.get("navigation-mode") {
            match value.clone().try_into::<NavigationMode>() {
                Ok(mode) => cfg.general.navigation_mode = mode,
                Err(_) => errors.push(
                    "general.navigation-mode must be default, vim, emacs or both".into(),
                ),
            }
        }
        if let Some(value) = general_tbl.get("hotkey") {
            match value.as_str() {
                Some(s) => cfg.general.hotkey = s.to_string(),
                None => errors.push("general.hotkey must be a string".into()),
            }
        }
        if let Some(s) = general_tbl.get("theme").and_then(|v| v.as_str()) {
            cfg.general.theme = s.to_string();
        }
        for (key, field) in [
            ("show-tray-icon", &mut cfg.general.show_tray_icon),
            ("auto-switch-input-source", &mut cfg.general.auto_switch_input_source),
            ("show-hyper", &mut cfg.general.show_hyper),
            ("page-navigation", &mut cfg.general.page_navigation),
            ("start-at-login", &mut cfg.general.start_at_login),
        ] {
            if let Some(value) = general_tbl.get(key) {
                match value.as_bool() {
                    Some(enabled) => *field = enabled,
                    None => errors.push(format!("general.{key} must be a boolean")),
                }
            }
        }
        if let Some(b) = general_tbl.get("dismiss-on-blur").and_then(|v| v.as_bool()) {
            cfg.general.dismiss_on_blur = b;
        }
        if let Some(n) = general_tbl
            .get("clear-query-after-hide-secs")
            .and_then(|v| v.as_integer())
        {
            cfg.general.clear_query_after_hide_secs = n.max(0) as u64;
        }
    }

    if let Some(search) = table.get("search").and_then(|v| v.as_table()) {
        for (name, field) in [
            ("search-history", &mut cfg.search.search_history),
            ("include-files", &mut cfg.search.include_files),
            ("include-contacts", &mut cfg.search.include_contacts),
        ] {
            if let Some(value) = search.get(name) {
                match value.as_bool() {
                    Some(enabled) => *field = enabled,
                    None => errors.push(format!("search.{name} must be a boolean")),
                }
            }
        }
        if let Some(value) = search.get("sensitivity") {
            match value.as_str() {
                Some(level @ ("low" | "medium" | "high")) => cfg.search.sensitivity = level.into(),
                _ => errors.push("search.sensitivity must be low, medium or high".into()),
            }
        }
        if let Some(value) = search.get("disabled-commands") {
            match value.as_array().and_then(|items| {
                items.iter().map(|v| v.as_str().filter(|id| {
                    *id != "builtin.settings:search" && !id.chars().any(char::is_control)
                        && id.split_once(':').is_some_and(|(p, c)| !p.is_empty() && !c.is_empty())
                }).map(str::to_owned)).collect::<Option<_>>()
            }) {
                Some(ids) => cfg.search.disabled_commands = ids,
                None => errors.push("search.disabled-commands requires command IDs; Settings must remain accessible".into()),
            }
        }
        if let Some(value) = search.get("excluded-apps") {
            match value.as_array().and_then(|items| {
                items.iter().map(|v| v.as_str().map(str::trim)
                    .filter(|s| !s.is_empty()).map(str::to_owned)).collect::<Option<Vec<_>>>()
            }) {
                Some(ids) => cfg.search.excluded_apps = ids,
                None => errors.push("search.excluded-apps must be an array of application IDs".into()),
            }
        }
        if let Some(value) = search.get("currency-refresh") {
            match value.as_str() {
                Some(mode @ ("off" | "manual" | "daily")) => cfg.search.currency_refresh = mode.into(),
                _ => errors.push("search.currency-refresh must be off, manual or daily".into()),
            }
        }
        if let Some(value) = search.get("default-currency") {
            match value.as_str().and_then(|s| cast_calc::currency::lookup(s.trim())) {
                Some(currency) => cfg.search.default_currency = currency.code.into(),
                None => errors.push("search.default-currency must be a supported currency code, e.g. USD or EUR".into()),
            }
        }
        if let Some(n) = search.get("max-results").and_then(|v| v.as_integer()) {
            cfg.search.max_results = n.max(0) as usize;
        }
        if let Some(b) = search.get("show-calculator").and_then(|v| v.as_bool()) {
            cfg.search.show_calculator = b;
        }
        if let Some(arr) = search.get("fallback-commands").and_then(|v| v.as_array()) {
            cfg.search.fallback_commands = arr.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        }
    }

    if let Some(sec) = table.get("security").and_then(|v| v.as_table()) {
        if let Some(arr) = sec.get("allowed-url-schemes").and_then(|v| v.as_array()) {
            cfg.security.allowed_url_schemes = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_ascii_lowercase()))
                .collect();
        }
    }

    if let Some(ipc) = table.get("ipc").and_then(|v| v.as_table()) {
        if let Some(b) = ipc.get("allow-cli-clipboard").and_then(|v| v.as_bool()) {
            cfg.ipc.allow_cli_clipboard = b;
        }
    }

    if let Some(scripts) = table.get("scripts").and_then(|v| v.as_table()) {
        if let Some(arr) = scripts.get("directories").and_then(|v| v.as_array()) {
            cfg.scripts.directories = arr.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        }
        if let Some(n) = scripts.get("default-timeout-secs").and_then(|v| v.as_integer()) {
            cfg.scripts.default_timeout_secs = n.max(0) as u64;
        }
        if let Some(b) = scripts.get("allow-windows-batch").and_then(|v| v.as_bool()) {
            cfg.scripts.allow_windows_batch = b;
        }
    }

    if table.get("clipboard").is_some_and(|v| !v.is_table()) {
        errors.push("clipboard must be a table".into());
    }
    if let Some(clip) = table.get("clipboard").and_then(|v| v.as_table()) {
        for (key, value) in clip {
            let valid = match key.as_str() {
                "enabled" | "allow-unknown-source" | "use-default-excluded-apps"
                | "auto-ocr" | "recognize-types" => value.is_bool(),
                "max-items" | "max-total-mb" | "max-item-mb" | "retention-days" => {
                    value.is_integer()
                }
                "allow-apps" | "excluded-apps" => value.as_array().is_some_and(|items| {
                    items.iter().all(|v| {
                        v.as_str()
                            .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
                    })
                }),
                "default-action" => matches!(value.as_str(), Some("paste" | "copy")),
                _ => false,
            };
            if !valid {
                errors.push(format!("invalid clipboard setting: {key}"));
            }
        }
        if let Some(action) = clip.get("default-action").and_then(|v| v.as_str()) {
            cfg.clipboard.default_action = action.into();
        }
        if let Some(days) = clip.get("retention-days") {
            match days.as_integer().and_then(|n| u32::try_from(n).ok()) {
                Some(n) if n > 0 => cfg.clipboard.retention_days = n,
                _ => errors.push("clipboard.retention-days must be a positive integer".into()),
            }
        }
        if let Some(b) = clip.get("enabled").and_then(|v| v.as_bool()) {
            cfg.clipboard.enabled = b;
        }
        if let Some(b) = clip.get("auto-ocr").and_then(|v| v.as_bool()) {
            cfg.clipboard.auto_ocr = b;
        }
        if let Some(b) = clip.get("recognize-types").and_then(|v| v.as_bool()) {
            cfg.clipboard.recognize_types = b;
        }
        if let Some(b) = clip.get("allow-unknown-source").and_then(|v| v.as_bool()) {
            cfg.clipboard.allow_unknown_source = b;
        }
        if let Some(n) = clip.get("max-items").and_then(|v| v.as_integer()) {
            cfg.clipboard.max_items = n.max(0) as usize;
        }
        if let Some(n) = clip.get("max-item-mb").and_then(|v| v.as_integer()) {
            cfg.clipboard.max_item_mb = n.max(0) as usize;
        }
        if let Some(n) = clip.get("max-total-mb").and_then(|v| v.as_integer()) {
            cfg.clipboard.max_total_mb = n.max(0) as usize;
        }
        if let Some(b) = clip.get("use-default-excluded-apps").and_then(|v| v.as_bool()) {
            cfg.clipboard.use_default_excluded_apps = b;
        }
        if let Some(arr) = clip.get("excluded-apps").and_then(|v| v.as_array()) {
            for s in arr.iter().filter_map(|v| v.as_str()) {
                cfg.clipboard.excluded_apps.push(s.to_ascii_lowercase());
            }
        }
        if let Some(arr) = clip.get("allow-apps").and_then(|v| v.as_array()) {
            cfg.clipboard.allow_apps = arr.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        }
    }

    shortcuts::layer(cfg, table, errors);

    if let Some(plugins) = table.get("plugins").and_then(|v| v.as_table()) {
        for (plugin_id, val) in plugins {
            if plugin_id == "runtime" {
                if let Some(rt) = val.as_table() {
                    if let Some(value) = rt.get("inline-timeout-ms") {
                        match value.as_integer() {
                            Some(n @ 1..=1000) => cfg.plugins_runtime.inline_timeout_ms = n as u64,
                            _ => errors.push("plugins.runtime.inline-timeout-ms must be within 1..=1000".into()),
                        }
                    }
                    if let Some(n) = rt.get("idle-reap-secs").and_then(|v| v.as_integer()) {
                        cfg.plugins_runtime.idle_reap_secs = n.max(0) as u64;
                    }
                    if let Some(n) = rt.get("default-memory-limit-mb").and_then(|v| v.as_integer()) {
                        cfg.plugins_runtime.default_memory_limit_mb = n.max(0) as usize;
                    }
                }
                continue;
            }
            if let Some(pt) = val.as_table() {
                let entry = cfg.plugin_overrides.entry(plugin_id.clone()).or_default();
                if let Some(enabled) = pt.get("enabled") {
                    match enabled.as_bool() {
                        Some(b) => entry.enabled = b,
                        None => errors.push(format!("invalid enabled flag for '{plugin_id}'")),
                    }
                }
                if let Some(n) = pt.get("priority").and_then(|v| v.as_integer()) {
                    match i32::try_from(n) {
                        Ok(priority) => entry.priority = priority,
                        Err(_) => errors.push(format!("invalid priority for '{plugin_id}'")),
                    }
                }
                if let Some(s) = pt.get("prefix").and_then(|v| v.as_str()) {
                    entry.prefix = Some(s.to_string());
                }
                if let Some(prefs) = pt.get("preferences").and_then(|v| v.as_table()) {
                    for (pk, pv) in prefs {
                        let lower_k = pk.to_ascii_lowercase();
                        let looks_secret = [
                            "password",
                            "secret",
                            "token",
                            "api-key",
                            "api_key",
                            "apikey",
                            "passphrase",
                            "credential",
                            "private-key",
                            "private_key",
                            "bearer",
                            "cookie",
                            "jwt",
                        ]
                        .iter()
                        .any(|needle| lower_k.contains(needle));
                        if looks_secret {
                            errors.push(format!(
                                "plugins.\"{plugin_id}\".preferences.\"{pk}\": secret/password preferences are forbidden in plaintext ~/.aerocast.toml; use aerocast plugin set-password for extension passwords"
                            ));
                        } else if let Some(s) = pv.as_str() {
                            entry.preferences.insert(pk.clone(), s.to_string());
                        } else {
                            errors.push(format!(
                                "plugins.\"{plugin_id}\".preferences.\"{pk}\" must be a string"
                            ));
                        }
                    }
                }
            }
        }
    }

    if let Some(aerogrid) = table.get("aerogrid") {
        let empty = toml::Table::new();
        let ag = aerogrid.as_table().unwrap_or_else(|| {
            errors.push("aerogrid must be a table".into());
            &empty
        });
        if let Some(value) = ag.get("enabled") {
            match value.as_str() {
                Some(mode @ ("auto" | "always" | "off")) => cfg.aerogrid.enabled = mode.into(),
                _ => errors.push("aerogrid.enabled must be auto, always or off".into()),
            }
        }
        if let Some(value) = ag.get("socket-path") {
            match value.as_str() {
                Some(path) if path.trim().is_empty() => cfg.aerogrid.socket_path = None,
                Some(path) => cfg.aerogrid.socket_path = Some(path.to_string()),
                None => errors.push("aerogrid.socket-path must be a string".into()),
            }
        }
    }

    if let Some(snippets) = table.get("snippets") {
        if let Some(tbl) = snippets.as_table() {
            if let Some(file_val) = tbl.get("file") {
                match file_val.as_str() {
                    Some(path) if !path.trim().is_empty() => cfg.snippets.file = path.to_string(),
                    _ => errors.push("snippets.file must be a nonempty path".into()),
                }
            }
            if let Some(value) = tbl.get("expand-trigger") {
                match value.as_str() {
                    Some(mode @ ("delimiter" | "immediate")) => cfg.snippets.expand_trigger = mode.into(),
                    _ => errors.push("snippets.expand-trigger must be delimiter or immediate".into()),
                }
            }
            if let Some(value) = tbl.get("word-boundary") {
                match value.as_str() {
                    Some(mode @ ("exact" | "word" | "anywhere")) => cfg.snippets.word_boundary = mode.into(),
                    _ => errors.push("snippets.word-boundary must be exact, word or anywhere".into()),
                }
            }
            if let Some(value) = tbl.get("expand-delay-ms") {
                match value.as_integer() {
                    Some(ms @ 0..=2000) => cfg.snippets.expand_delay_ms = ms as u16,
                    _ => errors.push("snippets.expand-delay-ms must be 0–2000".into()),
                }
            }
            if let Some(value) = tbl.get("paste-on-expand") {
                match value.as_bool() {
                    Some(b) => cfg.snippets.paste_on_expand = b,
                    None => errors.push("snippets.paste-on-expand must be a boolean".into()),
                }
            }
            if let Some(auto_val) = tbl.get("auto-expand") {
                match auto_val.as_bool() {
                    Some(b) => cfg.snippets.auto_expand = b,
                    None => errors.push("snippets.auto-expand must be a boolean".into()),
                }
            }
            if let Some(excl_val) = tbl.get("expand-excluded-apps") {
                match excl_val.as_array() {
                    Some(items)
                        if items.iter().all(|v| {
                            v.as_str()
                                .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
                        }) =>
                    {
                        for s in items.iter().filter_map(|v| v.as_str()) {
                            let norm = s.to_ascii_lowercase();
                            if !cfg.snippets.expand_excluded_apps.contains(&norm) {
                                cfg.snippets.expand_excluded_apps.push(norm);
                            }
                        }
                    }
                    _ => errors.push(
                        "snippets.expand-excluded-apps must be an array of non-empty strings".into(),
                    ),
                }
            }
        } else {
            errors.push("snippets must be a table".into());
        }
    }

    if let Some(extensions) = table.get("extensions") {
        if let Some(ext) = extensions.as_table() {
            if let Some(dirs_val) = ext.get("directories") {
                match dirs_val.as_array() {
                    Some(items)
                        if items.iter().all(|v| {
                            v.as_str()
                                .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
                        }) =>
                    {
                        cfg.extensions.directories = items
                            .iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                    }
                    _ => errors.push(
                        "extensions.directories must be an array of non-empty strings".into(),
                    ),
                }
            }
            if let Some(node_val) = ext.get("node-path") {
                match node_val.as_str() {
                    Some(path) if path.trim().is_empty() => cfg.extensions.node_path = None,
                    Some(path) => cfg.extensions.node_path = Some(path.to_string()),
                    None => errors.push("extensions.node-path must be a string".into()),
                }
            }
            if let Some(reload_val) = ext.get("auto-reload") {
                match reload_val.as_bool() {
                    Some(b) => cfg.extensions.auto_reload = b,
                    None => errors.push("extensions.auto-reload must be a boolean".into()),
                }
            }
            if let Some(mem_val) = ext.get("memory-limit-mb") {
                match mem_val.as_integer().and_then(|n| usize::try_from(n).ok()) {
                    Some(n) => cfg.extensions.memory_limit_mb = n,
                    None => {
                        errors.push("extensions.memory-limit-mb must be a non-negative integer".into())
                    }
                }
            }
            if let Some(timeout_val) = ext.get("timeout-secs") {
                match timeout_val.as_integer().and_then(|n| u64::try_from(n).ok()) {
                    Some(n) => cfg.extensions.timeout_secs = n,
                    None => {
                        errors.push("extensions.timeout-secs must be a non-negative integer".into())
                    }
                }
            }
        } else {
            errors.push("extensions must be a table".into());
        }
    }

    if let Some(calendar) = table.get("calendar") {
        if let Some(cal) = calendar.as_table() {
            if let Some(sources_val) = cal.get("sources") {
                match sources_val.as_array() {
                    Some(items)
                        if items.iter().all(|v| {
                            v.as_str()
                                .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
                        }) =>
                    {
                        cfg.calendar.sources = items
                            .iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                    }
                    _ => errors.push("calendar.sources must be an array of non-empty strings".into()),
                }
            }
            if let Some(ek_val) = cal.get("eventkit") {
                match ek_val.as_str() {
                    Some(mode @ ("auto" | "always" | "off")) => cfg.calendar.eventkit = mode.into(),
                    _ => errors.push("calendar.eventkit must be auto, always or off".into()),
                }
            }
            if let Some(feeds_val) = cal.get("feeds") {
                match feeds_val.as_array() {
                    Some(items)
                        if items.iter().all(|v| {
                            v.as_str().is_some_and(|s| {
                                !s.trim().is_empty()
                                    && s.trim() == s
                                    && !s.chars().any(char::is_control)
                            })
                        }) =>
                    {
                        cfg.calendar.feeds = items
                            .iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect();
                    }
                    _ => errors.push("calendar.feeds must be an array of non-empty strings".into()),
                }
            }
        } else {
            errors.push("calendar must be a table".into());
        }
    }

    if let Some(sync) = table.get("sync") {
        if let Some(sync_tbl) = sync.as_table() {
            if let Some(frequency) = sync_tbl.get("backup-frequency") {
                match frequency.as_str() {
                    Some(value @ ("off" | "daily" | "weekly")) => {
                        cfg.sync.backup_frequency = value.into();
                    }
                    _ => errors.push("sync.backup-frequency must be off, daily or weekly".into()),
                }
            }
            if let Some(inc_val) = sync_tbl.get("include") {
                match inc_val.as_array() {
                    Some(items) => {
                        let mut parsed = Vec::new();
                        let mut valid = true;
                        for item in items {
                            match item.as_str().map(|s| s.to_ascii_lowercase()) {
                                Some(k)
                                    if matches!(
                                        k.as_str(),
                                        "config" | "snippets" | "favorites" | "workspaces"
                                    ) =>
                                {
                                    if !parsed.contains(&k) {
                                        parsed.push(k);
                                    }
                                }
                                _ => {
                                    valid = false;
                                    break;
                                }
                            }
                        }
                        if valid {
                            cfg.sync.include = parsed;
                        } else {
                            errors.push(
                                "sync.include entries must be one of config, snippets, favorites, workspaces"
                                    .into(),
                            );
                        }
                    }
                    None => errors.push("sync.include must be an array of strings".into()),
                }
            }
        } else {
            errors.push("sync must be a table".into());
        }
    }

    if let Some(qls) = table.get("quicklinks").and_then(|v| v.as_array()) {
        let mut parsed = Vec::new();
        for item in qls {
            if let Some(t) = item.as_table() {
                let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if id.is_empty() || name.is_empty() {
                    errors.push("quicklink entry requires non-empty `id` and `name`".into());
                    continue;
                }
                parsed.push(QuicklinkConfig {
                    id,
                    name,
                    url: t.get("url").and_then(|v| v.as_str()).map(String::from),
                    path: t.get("path").and_then(|v| v.as_str()).map(String::from),
                    alias: t.get("alias").and_then(|v| v.as_str()).map(String::from),
                });
            }
        }
        cfg.quicklinks = parsed;
    }
}

pub fn default_excluded_apps(profile: OsProfile) -> Vec<String> {
    match profile {
        OsProfile::Macos => vec![
            "com.1password.1password",
            "com.agilebits.onepassword7",
            "com.bitwarden.desktop",
            "org.keepassxc.keepassxc",
            "com.apple.passwords",
            "me.proton.pass.electron",
            "com.dashlane.dashlane",
        ],
        OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome | OsProfile::LinuxX11 => {
            vec![
                "1password",
                "com.onepassword.onepassword",
                "bitwarden",
                "com.bitwarden.desktop",
                "org.keepassxc.keepassxc",
                "keepassxc",
                "proton-pass",
                "me.proton.pass",
                "me.proton.pass.electron",
                "com.apple.passwords",
                "com.dashlane.dashlane",
                "com.1password.1password",
                "dashlane",
            ]
        }
        OsProfile::Windows => vec![
            "1password.exe",
            "bitwarden.exe",
            "keepass.exe",
            "keepassxc.exe",
            "proton pass.exe",
            "protonpass.exe",
            "passwords.exe",
            "icloudpasswords.exe",
            "dashlane.exe",
        ],
    }
    .into_iter()
    .map(String::from)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_currency_is_validated_and_layered() {
        let parse = |src| AeroCastConfig::parse_for_profile(src, OsProfile::Macos);
        assert_eq!(parse("").unwrap().search.default_currency, "USD");
        let src = "[search]\ndefault-currency='EUR'\n[os.macos.search]\ndefault-currency='gbp'";
        assert_eq!(parse(src).unwrap().search.default_currency, "GBP");
        assert!(parse("[search]\ndefault-currency='XYZ'").is_err());
        assert!(parse("[search]\ndefault-currency=0").is_err());
    }

    #[test]
    fn additive_denylist_preserves_password_managers_across_all_5_profiles() {
        let src = r#"
config-version = 1
[clipboard]
excluded-apps = ["com.example.secretapp"]
"#;
        for profile in OsProfile::ALL {
            let cfg = AeroCastConfig::parse_for_profile(src, profile).unwrap();
            assert!(cfg.clipboard.excluded_apps.contains(&"com.example.secretapp".into()));
            assert!(cfg.clipboard.excluded_apps.len() >= 6);
        }
    }

    #[test]
    fn duplicate_quicklinks_are_rejected() {
        let link = "[[quicklinks]]\nid='test'\nname='Test'\nurl='https://example.org'\n";
        let err = AeroCastConfig::parse_for_profile(&link.repeat(2), OsProfile::Macos).unwrap_err();
        assert!(err.to_string().contains("duplicate quicklink"));
    }

    #[test]
    fn rejects_plaintext_secret_plugin_preferences() {
        let src = r#"
[plugins."ext.github".preferences]
api-token = "ghp_should_be_rejected"
"#;
        assert!(AeroCastConfig::parse_for_profile(src, OsProfile::Macos).is_err());
    }

    #[test]
    fn aerogrid_config_is_parsed_validated_and_layered() {
        let src = r#"
[aerogrid]
enabled = "always"
socket-path = "/tmp/base.sock"
[os.macos.aerogrid]
enabled = "off"
socket-path = ""
"#;
        let linux = AeroCastConfig::parse_for_profile(src, OsProfile::LinuxX11).unwrap();
        assert_eq!(linux.aerogrid.enabled, "always");
        assert_eq!(linux.aerogrid.socket_path.as_deref(), Some("/tmp/base.sock"));
        let mac = AeroCastConfig::parse_for_profile(src, OsProfile::Macos).unwrap();
        assert_eq!(mac.aerogrid.enabled, "off");
        assert_eq!(mac.aerogrid.socket_path, None);
        assert!(AeroCastConfig::parse_for_profile("[aerogrid]\nenabled='maybe'", OsProfile::Macos).is_err());
        assert!(AeroCastConfig::parse_for_profile("[aerogrid]\nsocket-path=123", OsProfile::Macos).is_err());
    }

    #[test]
    fn rejects_non_string_plugin_preferences() {
        let src = r#"
[plugins."builtin.ai".preferences]
chat = true
"#;
        assert!(AeroCastConfig::parse_for_profile(src, OsProfile::Macos).is_err());
    }

    #[test]
    fn snippets_extensions_calendar_and_sync_parse_and_layer_by_os() {
        let defaults = AeroCastConfig::default_for_profile(OsProfile::Macos);
        assert!(!defaults.snippets.auto_expand);
        assert!(defaults.snippets.expand_excluded_apps.is_empty());
        assert!(
            defaults
                .snippets
                .effective_expand_excluded_apps(OsProfile::Macos)
                .contains(&"com.1password.1password".into())
        );
        assert_eq!(defaults.extensions.memory_limit_mb, 128);
        assert_eq!(defaults.extensions.timeout_secs, 30);
        assert_eq!(defaults.calendar.eventkit, "auto");
        assert_eq!(
            defaults.sync.include,
            vec!["config", "snippets", "favorites", "workspaces"]
        );

        let src = r#"
[snippets]
file = "~/my-snippets.toml"
auto-expand = true
expand-excluded-apps = ["com.example.vault"]

[extensions]
directories = ["~/.config/aerocast/plugins", "/opt/aerocast/ext"]
node-path = "/usr/local/bin/node"
auto-reload = true
memory-limit-mb = 256
timeout-secs = 45

[calendar]
sources = ["/tmp/work.ics"]
eventkit = "always"
feeds = ["https://calendar.example.com/feed.ics"]

[sync]
include = ["config", "snippets"]

[os.linux.snippets]
auto-expand = false
expand-excluded-apps = ["org.gnome.Terminal"]

[os.linux.extensions]
node-path = ""
memory-limit-mb = 64

[os.linux.calendar]
eventkit = "off"

[os.linux.sync]
include = ["config", "favorites", "workspaces"]
"#;
        let mac = AeroCastConfig::parse_for_profile(src, OsProfile::Macos).unwrap();
        assert_eq!(mac.snippets.file, "~/my-snippets.toml");
        assert!(mac.snippets.auto_expand);
        assert_eq!(mac.snippets.expand_excluded_apps, vec!["com.example.vault"]);
        let effective_mac = mac.snippets.effective_expand_excluded_apps(OsProfile::Macos);
        assert!(effective_mac.contains(&"com.example.vault".into()));
        assert!(effective_mac.contains(&"com.bitwarden.desktop".into()));
        assert_eq!(mac.extensions.node_path.as_deref(), Some("/usr/local/bin/node"));
        assert!(mac.extensions.auto_reload);
        assert_eq!(mac.extensions.memory_limit_mb, 256);
        assert_eq!(mac.extensions.timeout_secs, 45);
        assert_eq!(mac.calendar.sources, vec!["/tmp/work.ics"]);
        assert_eq!(mac.calendar.eventkit, "always");
        assert_eq!(mac.calendar.feeds, vec!["https://calendar.example.com/feed.ics"]);
        assert_eq!(mac.sync.include, vec!["config", "snippets"]);

        let linux = AeroCastConfig::parse_for_profile(src, OsProfile::LinuxX11).unwrap();
        assert!(!linux.snippets.auto_expand);
        assert_eq!(
            linux.snippets.expand_excluded_apps,
            vec!["com.example.vault", "org.gnome.terminal"]
        );
        assert_eq!(linux.extensions.node_path, None);
        assert_eq!(linux.extensions.memory_limit_mb, 64);
        assert_eq!(linux.calendar.eventkit, "off");
        assert_eq!(linux.sync.include, vec!["config", "favorites", "workspaces"]);

        // Validation rejects bad values
        assert!(AeroCastConfig::parse_for_profile("[calendar]\neventkit = 'nope'", OsProfile::Macos).is_err());
        assert!(AeroCastConfig::parse_for_profile("[sync]\ninclude = ['clipboard']", OsProfile::Macos).is_err());
        assert!(AeroCastConfig::parse_for_profile("[extensions]\nmemory-limit-mb = 8", OsProfile::Macos).is_err());
        assert!(AeroCastConfig::parse_for_profile("[extensions]\ntimeout-secs = 0", OsProfile::Macos).is_err());
        assert!(AeroCastConfig::parse_for_profile("[snippets]\nauto-expand = 'yes'", OsProfile::Macos).is_err());
    }

    #[test]
    fn hyper_hotkeys_validate_and_detect_conflicts() {
        let ok = r#"
[general]
hotkey = "meh-space"

[hotkeys]
"builtin.files:search" = "hyper-k"
"builtin.clipboard:history" = "mod-shift-v"
"#;
        let cfg = AeroCastConfig::parse_for_profile(ok, OsProfile::Macos).unwrap();
        assert_eq!(cfg.general.hotkey, "meh-space");
        assert_eq!(cfg.hotkeys["builtin.files:search"], "hyper-k");

        // Conflict: hyper-k == mod-ctrl-alt-shift-k
        let conflict = r#"
[hotkeys]
"builtin.files:search" = "hyper-k"
"builtin.quicklinks:web-search" = "mod-ctrl-alt-shift-k"
"#;
        assert!(AeroCastConfig::parse_for_profile(conflict, OsProfile::Macos).is_err());
    }

    #[test]
    fn rejects_modifier_only_double_taps_for_each_effective_binding() {
        for profile in OsProfile::ALL {
            let raw = "[general]\nhotkey='Double+Shift'\n[hotkeys]\n'files:search'='double-cmd'";
            let err = AeroCastConfig::parse_for_profile(raw, profile).unwrap_err().to_string();
            for key in ["general.hotkey", "files:search"] {
                assert!(err.contains(&format!("{key}: modifier-only double taps")), "{err}");
            }
            let overridden = format!(
                "{raw}\n[os.{0}.general]\nhotkey='ctrl-space'\n[os.{0}.hotkeys]\n'files:search'=''",
                profile.family()
            );
            AeroCastConfig::parse_for_profile(&overridden, profile).unwrap();
        }
    }
}
