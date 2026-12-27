#![forbid(unsafe_code)]

//! Declarative `~/.aerocast.toml` configuration with 2-axis 5-profile layering,
//! additive password-manager denylists, hard numeric bounds, and pluggable plugin overrides.

use cast_platform::OsProfile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralConfig {
    pub hotkey: String,
    pub theme: String,
    pub show_tray_icon: bool,
    pub start_at_login: bool,
    pub dismiss_on_blur: bool,
    pub clear_query_after_hide_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchConfig {
    pub default_currency: String,
    pub max_results: usize,
    pub show_calculator: bool,
    pub excluded_apps: Vec<String>,
    pub fallback_commands: Vec<String>,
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
                hotkey: "alt-space".into(),
                theme: "dark".into(),
                show_tray_icon: true,
                start_at_login: true,
                dismiss_on_blur: true,
                clear_query_after_hide_secs: 30,
            },
            search: SearchConfig {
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
                file: "~/.config/aerocast/snippets.toml".into(),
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

        if !errors.is_empty() {
            return Err(ConfigError::Validation(errors));
        }
        Ok(cfg)
    }

    pub fn is_plugin_enabled(&self, plugin_id: &str) -> bool {
        self.plugin_overrides
            .get(plugin_id)
            .map(|o| o.enabled)
            .unwrap_or(true)
    }
}

fn apply_layer(cfg: &mut AeroCastConfig, table: &toml::map::Map<String, toml::Value>, errors: &mut Vec<String>) {
    if let Some(general_tbl) = table.get("general").and_then(|v| v.as_table()) {
        if let Some(s) = general_tbl.get("hotkey").and_then(|v| v.as_str()) {
            cfg.general.hotkey = s.to_string();
        }
        if let Some(s) = general_tbl.get("theme").and_then(|v| v.as_str()) {
            cfg.general.theme = s.to_string();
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
                "enabled" | "allow-unknown-source" | "use-default-excluded-apps" => value.is_bool(),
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

    if let Some(aliases) = table.get("aliases").and_then(|v| v.as_table()) {
        for (k, v) in aliases {
            if let Some(val) = v.as_str() {
                if val.is_empty() {
                    cfg.aliases.remove(k);
                } else {
                    cfg.aliases.insert(k.clone(), val.to_string());
                }
            }
        }
    }

    if let Some(plugins) = table.get("plugins").and_then(|v| v.as_table()) {
        for (plugin_id, val) in plugins {
            if plugin_id == "runtime" {
                if let Some(rt) = val.as_table() {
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
                                "plugins.\"{plugin_id}\".preferences.\"{pk}\": secret/password preferences are forbidden in plaintext ~/.aerocast.toml; configure via GPUI Settings (stored in encrypted store.db)"
                            ));
                        } else if let Some(s) = pv.as_str() {
                            entry.preferences.insert(pk.clone(), s.to_string());
                        }
                    }
                }
            }
        }
    }

    if let Some(snippets) = table.get("snippets") {
        match snippets.as_table().map(|t| t.get("file")) {
            Some(None) => {}
            Some(Some(toml::Value::String(path))) if !path.trim().is_empty() => {
                cfg.snippets.file.clone_from(path);
            }
            _ => errors.push("snippets.file must be a nonempty path".into()),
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
        if !parsed.is_empty() {
            cfg.quicklinks = parsed;
        }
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
            "keepassxc.exe",
            "proton pass.exe",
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
}
