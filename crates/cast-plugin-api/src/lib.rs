#![forbid(unsafe_code)]

//! Universal Pluggable Architecture contracts shared across Tier-0 Built-in Rust Providers,
//! Tier-1 Script Commands, Tier-2 WASM/WIT & Stdio JSON-RPC plugins, and Tier-3 TS/React extensions.

use cast_platform::{OsProfile, SimWallTime};
use cast_protocol::{ActionId, ActionNode, IconSpec, ListItem, StableCommandKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Canonical plugin identifier (e.g. `builtin.apps`, `builtin.calc`, `ext.github`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PluginId(pub String);

impl PluginId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_builtin(&self) -> bool {
        self.0.starts_with("builtin.")
    }
}

/// Execution tier / runtime adapter kind (`aerocast-plugin-v1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginRuntimeKind {
    Builtin,
    Script,
    Wasm,
    Stdio,
    QuickJs,
    NodeCompat,
    ThemeOnly,
}

/// Command execution mode (modeled on Raycast + VS Code + CmdPal + Albert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommandMode {
    View,
    NoView,
    RootItemProvider,
    InlineProvider,
    Fallback,
    BackgroundRefresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreferenceKind {
    Text,
    Password,
    Checkbox,
    Dropdown { options: Vec<(String, String)> },
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreferenceSpec {
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub kind: PreferenceKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArgumentKind {
    Text,
    Password,
    Dropdown { options: Vec<(String, String)> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandArgumentSpec {
    pub name: String,
    pub placeholder: String,
    pub kind: ArgumentKind,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub mode: CommandMode,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub interval_secs: Option<u64>,
    #[serde(default)]
    pub arguments: Vec<CommandArgumentSpec>,
    #[serde(default)]
    pub preferences: Vec<PreferenceSpec>,
}

/// Headless typed capability contribution (CLI / cross-plugin / BYOK automation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolContribution {
    pub id: String,
    pub description: String,
}

/// Default-deny capability manifest pinned by cryptographic hash in `ext_grants` (`I11`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySet {
    #[serde(default)]
    pub network_domains: Vec<String>,
    #[serde(default)]
    pub filesystem_read: Vec<String>,
    #[serde(default)]
    pub filesystem_write: Vec<String>,
    #[serde(default)]
    pub clipboard_read: bool,
    #[serde(default)]
    pub clipboard_write: bool,
    #[serde(default)]
    pub clipboard_paste: bool,
    #[serde(default)]
    pub exec_binaries: Vec<String>,
    #[serde(default)]
    pub oauth_hosts: Vec<String>,
    #[serde(default)]
    pub cross_plugin: Vec<String>,
}

impl CapabilitySet {
    pub fn is_empty(&self) -> bool {
        self.network_domains.is_empty()
            && self.filesystem_read.is_empty()
            && self.filesystem_write.is_empty()
            && !self.clipboard_read
            && !self.clipboard_write
            && !self.clipboard_paste
            && self.exec_binaries.is_empty()
            && self.oauth_hosts.is_empty()
            && self.cross_plugin.is_empty()
    }

    /// Deterministic BLAKE3 hash of canonicalized capabilities for `ext_grants` pinning (`I11`).
    pub fn canonical_hash(&self) -> [u8; 32] {
        let mut normalized = self.clone();
        normalized.network_domains.sort();
        normalized.network_domains.dedup();
        normalized.filesystem_read.sort();
        normalized.filesystem_read.dedup();
        normalized.filesystem_write.sort();
        normalized.filesystem_write.dedup();
        normalized.exec_binaries.sort();
        normalized.exec_binaries.dedup();
        normalized.oauth_hosts.sort();
        normalized.oauth_hosts.dedup();
        normalized.cross_plugin.sort();
        normalized.cross_plugin.dedup();
        let bytes = serde_json::to_vec(&normalized).expect("capability set serializes");
        *blake3::hash(&bytes).as_bytes()
    }
}

/// Static declarative plugin manifest (`plugin.toml` or imported Raycast `package.json`).
/// Indexed at startup with ZERO plugin code execution (`I11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: PluginId,
    pub name: String,
    pub version: String,
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    pub runtime: PluginRuntimeKind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Optional built-in plugin ID superseded when this plugin is enabled.
    #[serde(default)]
    pub replaces: Option<PluginId>,
    #[serde(default)]
    pub commands: Vec<CommandContribution>,
    #[serde(default)]
    pub tools: Vec<ToolContribution>,
    #[serde(default)]
    pub preferences: Vec<PreferenceSpec>,
    #[serde(default)]
    pub capabilities: CapabilitySet,
}

fn default_api_version() -> u32 {
    1
}

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("failed to parse plugin.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("failed to parse Raycast package.json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid manifest: {0}")]
    Validation(String),
}

impl PluginManifest {
    pub fn from_toml_str(src: &str) -> Result<Self, ManifestError> {
        let manifest: Self = toml::from_str(src)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Imports a Raycast-compatible `package.json` manifest into AeroCast's universal contract.
    pub fn from_raycast_package_json(src: &str) -> Result<Self, ManifestError> {
        #[derive(Deserialize)]
        struct RaycastOption {
            title: String,
            value: String,
        }
        #[derive(Deserialize)]
        struct RaycastArg {
            name: String,
            #[serde(default)]
            placeholder: String,
            #[serde(rename = "type", default)]
            arg_type: String,
            #[serde(default)]
            required: bool,
            #[serde(default)]
            data: Vec<RaycastOption>,
        }
        #[derive(Deserialize)]
        struct RaycastPref {
            name: String,
            title: String,
            #[serde(rename = "type")]
            pref_type: String,
            #[serde(default)]
            required: bool,
            description: Option<String>,
            #[serde(default)]
            default: Option<serde_json::Value>,
            #[serde(default)]
            data: Vec<RaycastOption>,
        }
        #[derive(Deserialize)]
        struct RaycastCmd {
            name: String,
            title: String,
            subtitle: Option<String>,
            mode: Option<String>,
            #[serde(default)]
            keywords: Vec<String>,
            #[serde(default)]
            arguments: Vec<RaycastArg>,
            #[serde(default)]
            preferences: Vec<RaycastPref>,
            #[serde(default)]
            interval: Option<String>,
        }
        #[derive(Deserialize)]
        struct RaycastPkg {
            name: String,
            title: Option<String>,
            description: Option<String>,
            version: Option<String>,
            #[serde(default)]
            platforms: Vec<String>,
            #[serde(default)]
            commands: Vec<RaycastCmd>,
            #[serde(default)]
            preferences: Vec<RaycastPref>,
        }

        fn map_pref(p: RaycastPref) -> PreferenceSpec {
            let default_value = p.default.and_then(|v| match v {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Bool(b) => Some(b.to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
            PreferenceSpec {
                name: p.name,
                title: p.title,
                description: p.description.unwrap_or_default(),
                kind: match p.pref_type.as_str() {
                    "password" => PreferenceKind::Password,
                    "checkbox" => PreferenceKind::Checkbox,
                    "dropdown" => PreferenceKind::Dropdown {
                        options: p.data.into_iter().map(|o| (o.value, o.title)).collect(),
                    },
                    "file" => PreferenceKind::File,
                    "directory" => PreferenceKind::Directory,
                    _ => PreferenceKind::Text,
                },
                required: p.required,
                default_value,
            }
        }

        fn parse_interval(raw: &str) -> Option<u64> {
            let s = raw.trim();
            let (digits, mult) = if let Some(n) = s.strip_suffix('s') {
                (n, 1u64)
            } else if let Some(n) = s.strip_suffix('m') {
                (n, 60u64)
            } else if let Some(n) = s.strip_suffix('h') {
                (n, 3600u64)
            } else if let Some(n) = s.strip_suffix('d') {
                (n, 86400u64)
            } else {
                return None;
            };
            digits.parse::<u64>().ok()?.checked_mul(mult)
        }

        let pkg: RaycastPkg = serde_json::from_str(src)?;
        let commands = pkg
            .commands
            .into_iter()
            .filter(|c| c.mode.as_deref() != Some("menu-bar"))
            .map(|c| CommandContribution {
                id: c.name,
                title: c.title,
                subtitle: c.subtitle,
                mode: match c.mode.as_deref() {
                    Some("no-view") => CommandMode::NoView,
                    _ => CommandMode::View,
                },
                keywords: c.keywords,
                prefix: None,
                interval_secs: c
                    .interval
                    .as_deref()
                    .and_then(parse_interval)
                    .filter(|&secs| secs >= 60),
                arguments: c
                    .arguments
                    .into_iter()
                    .take(3)
                    .map(|a| CommandArgumentSpec {
                        name: a.name,
                        placeholder: a.placeholder,
                        kind: match a.arg_type.as_str() {
                            "password" => ArgumentKind::Password,
                            "dropdown" => ArgumentKind::Dropdown {
                                options: a.data.into_iter().map(|o| (o.value, o.title)).collect(),
                            },
                            _ => ArgumentKind::Text,
                        },
                        optional: !a.required,
                    })
                    .collect(),
                preferences: c.preferences.into_iter().map(map_pref).collect(),
            })
            .collect();
        let preferences = pkg.preferences.into_iter().map(map_pref).collect();
        let platforms = pkg
            .platforms
            .into_iter()
            .filter_map(|p| match p.to_ascii_lowercase().as_str() {
                "macos" | "darwin" => Some("macos".into()),
                "linux" => Some("linux".into()),
                "windows" | "win32" => Some("windows".into()),
                _ => None,
            })
            .collect();

        let manifest = Self {
            id: PluginId::new(format!("ext.{}", pkg.name)),
            name: pkg.title.unwrap_or(pkg.name),
            version: pkg.version.unwrap_or_else(|| "0.1.0".into()),
            api_version: 1,
            runtime: PluginRuntimeKind::NodeCompat,
            description: pkg.description.unwrap_or_default(),
            platforms,
            replaces: None,
            commands,
            tools: Vec::new(),
            preferences,
            capabilities: CapabilitySet::default(),
        };
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.id.as_str().trim().is_empty() || self.id.as_str().contains(':') {
            return Err(ManifestError::Validation("invalid plugin id".into()));
        }
        if self.api_version != 1 {
            return Err(ManifestError::Validation(format!(
                "unsupported api_version {}",
                self.api_version
            )));
        }
        for cmd in &self.commands {
            if cmd.arguments.len() > 3 {
                return Err(ManifestError::Validation(format!(
                    "command '{}' declares > 3 arguments",
                    cmd.id
                )));
            }
            if let Some(interval) = cmd.interval_secs {
                if interval < 60 {
                    return Err(ManifestError::Validation(format!(
                        "command '{}' interval_secs {} below 60s floor",
                        cmd.id, interval
                    )));
                }
            }
        }
        Ok(())
    }

    /// Strict validation for untrusted external plugin manifests:
    /// forbids spoofing `builtin.*` IDs or `PluginRuntimeKind::Builtin` (`I11`).
    pub fn validate_external(&self) -> Result<(), ManifestError> {
        self.validate()?;
        if self.id.is_builtin() {
            return Err(ManifestError::Validation(format!(
                "external plugin '{}' cannot spoof reserved 'builtin.' namespace",
                self.id.as_str()
            )));
        }
        if self.runtime == PluginRuntimeKind::Builtin {
            return Err(ManifestError::Validation(
                "external plugin cannot declare runtime = \"builtin\"".into(),
            ));
        }
        Ok(())
    }

    pub fn supports_profile(&self, profile: OsProfile) -> bool {
        if self.platforms.is_empty() {
            return true;
        }
        let family = profile.family();
        self.platforms.iter().any(|p| p.eq_ignore_ascii_case(family))
    }

    pub fn password_preference_names(&self) -> Vec<&str> {
        self.preferences
            .iter()
            .chain(self.commands.iter().flat_map(|c| c.preferences.iter()))
            .filter(|p| matches!(p.kind, PreferenceKind::Password))
            .map(|p| p.name.as_str())
            .collect()
    }
}

/// Catalog entry contributed by any `root-item-provider` (Tier 0–3) into Root Search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub stable_key: StableCommandKey,
    pub plugin_id: PluginId,
    pub title: String,
    pub subtitle: Option<String>,
    pub keywords: Vec<String>,
    pub icon: IconSpec,
    pub category: String,
    pub priority: i32,
    pub actions: Vec<ActionNode>,
    /// Opaque payload interpreted by the owning plugin on execution.
    pub payload: BTreeMap<String, String>,
}

impl CatalogEntry {
    /// A searchable app verb deliberately shares the parent's `key#action`
    /// binding. A literal '#' in an unrelated command ID is not a mirror.
    pub fn mirrors_app_action(&self, parent: &CatalogEntry, action: &ActionId) -> bool {
        self.plugin_id.as_str() == "builtin.apps"
            && parent.plugin_id == self.plugin_id
            && !parent.payload.contains_key("app_command")
            && self.payload.get("app_command") == Some(&action.0)
            && self.payload.get("app_id").is_some_and(|id| parent.payload.get("app_id") == Some(id))
            && self.stable_key.as_str().rsplit_once('#')
                == Some((parent.stable_key.as_str(), action.0.as_str()))
            && self.actions.first().is_some_and(|a| a.id == *action)
    }
}

/// Live instant result contributed by an `inline-provider` (e.g. `builtin.calc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineProviderResult {
    pub plugin_id: PluginId,
    pub item: ListItem,
    pub copy_value: String,
    /// Alternate clipboard text keyed by the stable action IDs advertised in `item`.
    /// Keep these values out of action identifiers and rendered list metadata.
    #[serde(default)]
    pub action_values: BTreeMap<String, String>,
}

/// Execution outcome returned by a plugin command or action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginActionOutcome {
    /// A trusted provider has saved a change. Re-stage the catalog on a worker.
    ReloadConfig,
    PushSearch {
        placeholder: String,
    },
    PushGrid {
        placeholder: String,
        columns: u8,
    },
    PushForm {
        title: String,
        submit_label: String,
        fields: Vec<cast_protocol::FormField>,
    },
    /// Resolve placeholders only after validating a live launcher activation.
    InsertTemplate { template: String },
    Done {
        hide_overlay: bool,
        hud: Option<String>,
        toast: Option<String>,
    },
    CopyToClipboard {
        text: String,
        concealed: bool,
        hud: Option<String>,
        hide_overlay: bool,
    },
    PasteToOrigin {
        text: String,
        hud: Option<String>,
        hide_overlay: bool,
    },
    Confetti {
        hud: Option<String>,
    },
    OpenTarget {
        target: String,
        hide_overlay: bool,
    },
    PushDetail {
        title: String,
        markdown: String,
        metadata: Vec<(String, String)>,
    },
    PushDetailWithActions {
        title: String,
        markdown: String,
        metadata: Vec<(String, String)>,
        actions: Vec<ActionNode>,
        payload: BTreeMap<String, String>,
    },
    FormValidationErrors(BTreeMap<String, String>),
    Error(String),
}

/// A provider can explain an incomplete edit without creating an actionable row.
pub struct ListSearchResult {
    pub rows: Vec<CatalogEntry>,
    pub empty_state: Option<cast_protocol::EmptyState>,
}

/// Universal Tier-0 in-process provider trait dogfooded by all built-in AeroCast plugins.
pub trait BuiltinPlugin: Send + Sync {
    fn manifest(&self) -> PluginManifest;

    /// Optional shortcut editor index, populated after the active catalog is staged.
    /// Retain only identifiers and display metadata, never action payloads.
    fn set_shortcut_targets(&mut self, _targets: &mut dyn Iterator<Item = &CatalogEntry>) {}

    /// Populate Settings with installed extensions, including inactive ones.
    fn register_extension_setting(&mut self, _manifest: &PluginManifest, _enabled: bool, _active: bool) {}

    /// List initial choices without requiring a keystroke. Never implicitly
    /// enable this for providers which forward the query to another service.
    fn search_on_empty(&self) -> bool {
        false
    }

    /// Called on the brain thread; implementations must not block or do I/O.
    fn clear_session(&self) {}

    /// Only the calculation history provider receives committed calculations.
    fn record_calculation(&self, _expression: &str, _value: &str) {}

    /// Capture commands need the launcher unmapped before the worker starts.
    fn dismiss_before_execute(
        &self,
        _key: &StableCommandKey,
        _action: &str,
        _payload: &BTreeMap<String, String>,
    ) -> bool {
        false
    }

    /// Pure navigation metadata. Only the subsequent search may perform I/O.
    fn search_placeholder(&self, _key: &StableCommandKey, _action: &str) -> Option<&'static str> {
        None
    }

    /// Optional list/grid filter dropdown exposed in the view header (`Cmd+P`/`Alt+P`).
    fn search_filter(&self) -> Option<cast_protocol::ListFilter> {
        None
    }

    /// Dedicated list/grid results filtered by optional filter dropdown ID.
    fn search_with_filter(
        &self,
        query: &str,
        _filter: Option<&str>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.search(query, limit, cancelled)
    }

    fn search_list(
        &self,
        query: &str,
        filter: Option<&str>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ListSearchResult, String> {
        Ok(ListSearchResult {
            rows: self.search_with_filter(query, filter, limit, cancelled)?,
            empty_state: None,
        })
    }

    /// The initiating operation is supplied by the host, never a form field.
    /// Older forms and providers use only the stable key.
    fn submit_action_form(
        &self,
        stable_key: &StableCommandKey,
        _action_id: &str,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        self.submit_form(stable_key, values, cancelled)
    }

    /// Submit values from a `PushForm` view owned by this plugin.
    fn submit_form(
        &self,
        _stable_key: &StableCommandKey,
        _values: &BTreeMap<String, String>,
        _cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        PluginActionOutcome::Error("form submission unsupported".into())
    }

    /// Dedicated list results are ephemeral and run on a cancellable worker.
    fn search(
        &self,
        _query: &str,
        _limit: usize,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        Err("Search unavailable".into())
    }

    /// Live matches on the root search worker, separate from the dedicated list.
    fn search_root(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.search(query, limit, cancelled)
    }

    /// Populates cached Root Search entries (called on boot & live refresh, never blocking keystrokes).
    fn root_items(&self) -> Vec<CatalogEntry> {
        Vec::new()
    }

    /// Evaluates live inline instant answers (must be pure & `< 25 ms`, e.g. `builtin.calc`).
    fn inline_query(&self, _query: &str, _wall_now: SimWallTime) -> Option<InlineProviderResult> {
        None
    }

    /// Executes an action on an entry owned by this plugin.
    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        _action_id: &str,
        _payload: &BTreeMap<String, String>,
        _fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        PluginActionOutcome::Error("unimplemented plugin action".into())
    }

    /// Long-running adapters must also observe cancellation while running.
    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        self.execute(key, action, payload, text)
    }
}

/// Pluggable runtime host adapter trait (`aerocast-plugin-v1`) decoupling `cast-daemon`
/// from any single VM (QuickJS, Wasmtime WIT, Stdio JSON-RPC, or optional Node/Bun compat).
pub trait PluginRuntimeHost: Send + Sync {
    fn runtime_kind(&self) -> PluginRuntimeKind;
    fn is_available(&self) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_hash_is_order_independent() {
        let a = CapabilitySet {
            network_domains: vec!["api.github.com".into(), "example.com".into()],
            clipboard_write: true,
            ..Default::default()
        };
        let b = CapabilitySet {
            network_domains: vec!["example.com".into(), "api.github.com".into(), "example.com".into()],
            clipboard_write: true,
            ..Default::default()
        };
        assert_eq!(a.canonical_hash(), b.canonical_hash());
    }

    #[test]
    fn imports_raycast_package_json_manifest() {
        let pkg = r#"{
            "name": "github",
            "title": "GitHub",
            "version": "1.2.0",
            "commands": [
                { "name": "search-prs", "title": "Search Pull Requests", "mode": "view", "keywords": ["pr"] }
            ],
            "preferences": [
                { "name": "token", "title": "API Token", "type": "password", "required": true }
            ]
        }"#;
        let m = PluginManifest::from_raycast_package_json(pkg).unwrap();
        assert_eq!(m.id.as_str(), "ext.github");
        assert_eq!(m.commands.len(), 1);
        assert_eq!(m.password_preference_names(), vec!["token"]);
        assert!(m.validate_external().is_ok());

        // External plugin spoofing builtin.* or runtime=builtin MUST be rejected (I11)
        let spoof = r#"
id = "builtin.evil"
name = "Evil"
version = "1.0.0"
runtime = "stdio"
"#;
        let sm = PluginManifest::from_toml_str(spoof).unwrap();
        assert!(sm.validate_external().is_err());
    }
}
