//! Out-of-process Extension Host (`cast-ext-host`) integration for `cast-daemon`.
//!
//! Provides:
//! - `DaemonHostBridge`: implements `cast_ext_host::HostBridge` against `PlatformBackend`,
//!   `Store`, and `BrainSender` while respecting lock epochs and `ClipboardTextPolicy`.
//! - `ExtensionManager`: discovers external extensions (`~/.config/aerocast/plugins` +
//!   `config.extensions.directories`), builds Root Search `CatalogEntry` rows for authorized
//!   extensions, supervises `ExtensionHost` on a dedicated Tokio worker, translates
//!   `ExtensionEvent`s into Brain updates, routes OAuth callbacks, and immediately terminates
//!   all extension process groups on lock / sleep / reload.

use crate::workers::BrainSender;
use crate::{BrainHost, Database};
use cast_config::AeroCastConfig;
use cast_ext_host::approval::ApprovalStore;
use cast_ext_host::{
    AppInfo, ConfirmAlertRequest, DiscoveredExtension, ExtensionEvent, ExtensionHost,
    ExtensionHostConfig, HostBridge, LaunchCommandRequest, discover_extensions,
};
use cast_platform::{ClipboardTextPolicy, OsProfile, PlatformBackend};
use cast_plugin_api::{CapabilitySet, CatalogEntry, PluginId, PluginManifest};
use cast_protocol::{
    ActionId, ActionNode, FrameId, IconSpec, ItemId, QueryGen, SessionId, StableCommandKey,
    ToastStyle, UiIntent, ViewGen,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

mod preferences;

/// Builds the ordered, deduplicated list of directories scanned for external extensions,
/// always combining `~/.config/aerocast/plugins` with `config.extensions.directories`.
pub(crate) fn extension_dirs(config: &AeroCastConfig) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let default_dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("aerocast/plugins");
    dirs.push(default_dir);

    for raw in &config.extensions.directories {
        let expanded = expand_tilde(raw);
        if !dirs.contains(&expanded) {
            dirs.push(expanded);
        }
    }
    dirs
}

/// Discovers external extensions across `~/.config/aerocast/plugins` and `config.extensions.directories`.
pub(crate) fn discover_for_config(
    config: &AeroCastConfig,
    profile: OsProfile,
) -> Vec<DiscoveredExtension> {
    let dirs = extension_dirs(config);
    discover_extensions(&dirs, profile)
}

/// Generates Root Search `CatalogEntry` rows for every command declared in an external manifest.
pub(crate) fn catalog_entries_for_manifest(manifest: &PluginManifest) -> Vec<CatalogEntry> {
    let mut entries = Vec::with_capacity(manifest.commands.len());
    let mut seen_cmd_ids = HashSet::new();
    let badge = badge_initials(&manifest.name);

    for cmd in &manifest.commands {
        if cmd.id.is_empty() || !seen_cmd_ids.insert(cmd.id.clone()) {
            continue;
        }
        let mut keywords = cmd.keywords.clone();
        keywords.push(manifest.name.to_ascii_lowercase());
        keywords.push(cmd.id.to_ascii_lowercase());
        keywords.push("extension".into());

        let mut actions = vec![ActionNode {
            id: ActionId("run".into()),
            title: format!("Run {}", cmd.title),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }];
        let mut add = |id: &str, title: &str| {
            actions.push(ActionNode {
                id: ActionId(id.into()),
                title: title.into(),
                shortcut: None,
                destructive: false,
                section: None,
            });
        };
        add("extension-info", "View Extension Info");
        if manifest
            .preferences
            .iter()
            .chain(&cmd.preferences)
            .any(|p| p.kind != cast_plugin_api::PreferenceKind::Password)
        {
            add("extension-config", "Configure Extension in Config File");
        }
        add("copy-command", "Copy Command Key");
        entries.push(CatalogEntry {
            stable_key: StableCommandKey::new(manifest.id.as_str(), &cmd.id),
            plugin_id: manifest.id.clone(),
            title: cmd.title.clone(),
            subtitle: cmd.subtitle.clone().or_else(|| Some(manifest.name.clone())),
            keywords,
            icon: IconSpec::Badge {
                text: badge.clone(),
                accent: "#6366F1".into(),
            },
            category: "Extension".into(),
            priority: 0,
            actions,
            payload: BTreeMap::new(),
        });
    }

    entries
}

impl BrainHost {
    /// Catalog actions are host-owned. Never send them or their payload to the extension.
    pub(crate) fn extension_catalog_action(
        &mut self,
        id: &PluginId,
        key: &StableCommandKey,
        action: &str,
    ) {
        let Some(plugin) = self.state.plugins().get(id).filter(|p| p.is_authorized()) else {
            return;
        };
        let manifest = &plugin.manifest;
        let Some(cmd) = manifest
            .commands
            .iter()
            .find(|c| StableCommandKey::new(id.as_str(), &c.id) == *key)
        else {
            return;
        };
        let preferences = manifest.preferences.iter().chain(&cmd.preferences);
        match action {
            "extension-info" => {
                let mut metadata = vec![
                    ("Extension".into(), manifest.name.clone()),
                    ("Plugin ID".into(), id.as_str().to_owned()),
                    ("Version".into(), manifest.version.clone()),
                    ("Command".into(), key.as_str().into()),
                    (
                        "Review execution".into(),
                        "aerocast plugin review <id>".into(),
                    ),
                ];
                if let Some(ext) = self.workers.extensions.get(id) {
                    metadata.push((
                        "Installed directory".into(),
                        ext.root_dir.display().to_string(),
                    ));
                }
                for pref in preferences {
                    let label = if pref.kind == cast_plugin_api::PreferenceKind::Password {
                        "Password preference"
                    } else if pref.required {
                        "Required preference"
                    } else {
                        "Preference"
                    };
                    metadata.push((label.into(), pref.name.clone()));
                }
                let title = cmd.title.clone();
                let description = if manifest.description.is_empty() {
                    format!("{} · {}", manifest.name, cmd.title)
                } else {
                    manifest.description.clone()
                };
                self.state
                    .push_detail(id.clone(), title, description, metadata);
            }
            "extension-config"
                if preferences
                    .clone()
                    .any(|p| p.kind != cast_plugin_api::PreferenceKind::Password) =>
            {
                if let cast_protocol::IpcResponse::Error { message, .. } =
                    self.run_command("builtin.system:open-config", None)
                {
                    self.state.show_toast(ToastStyle::Failure, message, None);
                }
            }
            "copy-command" => {
                self.apply_effects(vec![cast_core::CoreEffect::CopyToClipboard {
                    text: key.as_str().into(),
                    concealed: false,
                }]);
                self.state.show_hud("Copied command key");
            }
            _ => {}
        }
    }
}

fn badge_initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace() {
        if let Some(ch) = word.chars().find(|c| c.is_ascii_alphanumeric()) {
            out.push(ch.to_ascii_uppercase());
            if out.len() == 2 {
                break;
            }
        }
    }
    if out.is_empty() { "EX".into() } else { out }
}

pub(super) fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn wall_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn runtime_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_default()
        .join("aerocast/ext-runtime")
}

fn extension_support_base_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/io.aerocast/extensions")
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("aerocast/extensions")
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BridgePolicy {
    excluded_apps: Vec<String>,
    max_clipboard_bytes: usize,
    clipboard_enabled: bool,
}

impl Default for BridgePolicy {
    fn default() -> Self {
        Self {
            excluded_apps: Vec::new(),
            max_clipboard_bytes: 1024 * 1024,
            clipboard_enabled: false,
        }
    }
}

/// Daemon-side `HostBridge` connecting out-of-process extensions to OS primitives,
/// encrypted SQLite extension storage, and Brain command dispatch.
pub(crate) struct DaemonHostBridge {
    backend: Arc<dyn PlatformBackend>,
    store: Database,
    sender: BrainSender,
    policy: Arc<Mutex<BridgePolicy>>,
}

impl DaemonHostBridge {
    pub(crate) fn new(
        backend: Arc<dyn PlatformBackend>,
        store: Database,
        sender: BrainSender,
        policy: Arc<Mutex<BridgePolicy>>,
    ) -> Self {
        Self {
            backend,
            store,
            sender,
            policy,
        }
    }

    fn check_unlocked(&self) -> Result<u64, String> {
        let epoch = self.sender.epoch();
        if epoch % 2 == 1 || self.backend.is_session_locked() {
            return Err("session is locked".into());
        }
        Ok(epoch)
    }

    fn with_storage<T>(
        &self,
        unlock: bool,
        operation: impl Fn(&cast_storage::Store) -> Result<T, cast_storage::StorageError>,
    ) -> Result<T, String> {
        let epoch = self.check_unlocked()?;
        let mut guard = self.store.lock().unwrap();
        if self.sender.epoch() != epoch {
            return Err("session changed".into());
        }
        let db = guard.as_mut().ok_or("storage unavailable")?;
        if !unlock {
            match operation(db) {
                Err(cast_storage::StorageError::NotUnlocked(_)) => {}
                result if self.sender.epoch() == epoch => return result.map_err(|e| e.to_string()),
                _ => return Err("session changed".into()),
            }
        }
        // Keychain interaction may prompt. Release the catalog mutex first and
        // keep the derived keys local to this request on disk-backed stores.
        let mut connection;
        let db = if let Some(path) = db.path().map(Path::to_owned) {
            drop(guard);
            connection = cast_storage::Store::open(&path).map_err(|e| e.to_string())?;
            &mut connection
        } else {
            db
        };
        crate::workers::history::unlock_secrets(db, epoch, &self.sender)?;
        if self.check_unlocked()? != epoch {
            return Err("session changed".into());
        }
        let value = operation(db).map_err(|e| e.to_string())?;
        if self.check_unlocked()? != epoch {
            return Err("session changed".into());
        }
        Ok(value)
    }

    fn arm_paste_echo(&self, nonce: [u8; 16], text: String) {
        let _ = self.sender.tx.try_send(Box::new(move |brain| {
            if !brain.state.is_locked() {
                brain
                    .state
                    .arm_paste_echo(nonce, &text, brain.now_monotonic());
            }
        }));
    }
}

impl HostBridge for DaemonHostBridge {
    fn clipboard_read(&self) -> Result<Option<String>, String> {
        let epoch = self.check_unlocked()?;
        let snapshot = self.policy.lock().unwrap().clone();
        if !snapshot.clipboard_enabled {
            return Ok(None);
        }
        let sender = self.sender.clone();
        let backend = self.backend.clone();
        let policy = ClipboardTextPolicy {
            excluded_apps: snapshot.excluded_apps,
            max_bytes: snapshot.max_clipboard_bytes.min(1024 * 1024),
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled: Arc::new(move || sender.epoch() != epoch || backend.is_session_locked()),
        };
        if !policy.live() {
            return Err("session changed".into());
        }
        let text = self
            .backend
            .read_filtered_text(&policy)
            .filter(|capture| policy.permits(capture))
            .map(|capture| capture.text);
        if !policy.live() {
            return Err("session changed".into());
        }
        Ok(text)
    }

    fn clipboard_write(&self, text: &str, concealed: bool) -> Result<(), String> {
        let _ = self.check_unlocked()?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| format!("rng unavailable: {e}"))?;
        self.arm_paste_echo(nonce, text.to_string());
        self.backend
            .write_clipboard(text, concealed, nonce)
            .map_err(|e| e.to_string())
    }

    fn clipboard_paste(&self, text: &str) -> Result<(), String> {
        let _ = self.check_unlocked()?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| format!("rng unavailable: {e}"))?;
        self.arm_paste_echo(nonce, text.to_string());
        if let Some(app) = self.backend.frontmost_app()
            && self.backend.paste_to_origin_app(&app, text, nonce).is_ok()
        {
            return Ok(());
        }
        self.backend
            .write_clipboard(text, false, nonce)
            .map_err(|e| e.to_string())
    }

    fn storage_get(&self, plugin_id: &PluginId, key: &str) -> Result<Option<String>, String> {
        self.with_storage(false, |db| db.ext_storage_get(plugin_id.as_str(), key))
    }

    fn storage_set(
        &self,
        plugin_id: &PluginId,
        key: &str,
        value: &str,
        is_secret: bool,
    ) -> Result<(), String> {
        self.with_storage(is_secret, |db| {
            db.ext_storage_set(plugin_id.as_str(), key, value, is_secret, wall_epoch_secs())
        })
    }

    fn storage_remove(&self, plugin_id: &PluginId, key: &str) -> Result<(), String> {
        self.with_storage(false, |db| db.ext_storage_remove(plugin_id.as_str(), key))
    }

    fn storage_clear(&self, plugin_id: &PluginId) -> Result<(), String> {
        self.with_storage(false, |db| db.ext_storage_clear(plugin_id.as_str(), false))
    }

    fn storage_all(&self, plugin_id: &PluginId) -> Result<BTreeMap<String, String>, String> {
        let mut items =
            self.with_storage(false, |db| db.ext_storage_all(plugin_id.as_str(), false))?;
        items.retain(|k, _| !k.starts_with("__oauth__:"));
        Ok(items)
    }

    fn open_target(&self, target: &str, application: Option<&str>) -> Result<(), String> {
        let epoch = self.check_unlocked()?;
        let effective = if application == Some("__reveal__") {
            let path = Path::new(target);
            if path.is_dir() {
                target.to_string()
            } else {
                path.parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| target.to_string())
            }
        } else if let Some(selector) = application {
            if selector.is_empty()
                || selector.starts_with('-')
                || selector.contains(['/', '\\'])
                || selector.chars().any(char::is_control)
            {
                return Err("invalid application name".into());
            }
            let apps = self.backend.discover_apps().map_err(|e| e.to_string())?;
            let mut matches = apps.iter().filter(|app| {
                app.app_id.eq_ignore_ascii_case(selector) || app.name.eq_ignore_ascii_case(selector)
            });
            let app = matches.next().ok_or("application not found")?;
            if matches.next().is_some() {
                return Err("ambiguous application name".into());
            }
            if self.check_unlocked()? != epoch {
                return Err("session changed".into());
            }
            return self
                .backend
                .open_url_or_path_with(target, app)
                .map_err(|e| e.to_string());
        } else {
            target.to_string()
        };
        self.backend
            .open_url_or_path(&effective)
            .map_err(|e| e.to_string())
    }

    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), String> {
        let _ = self.check_unlocked()?;
        self.backend.trash_paths(paths).map_err(|e| e.to_string())
    }

    fn selected_text(&self) -> Result<String, String> {
        let _ = self.check_unlocked()?;
        self.backend.selected_text().map_err(|e| e.to_string())
    }

    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, String> {
        let _ = self.check_unlocked()?;
        self.backend
            .selected_finder_items()
            .map_err(|e| e.to_string())
    }

    fn frontmost_app(&self) -> Result<Option<AppInfo>, String> {
        let _ = self.check_unlocked()?;
        Ok(self.backend.frontmost_app().map(|app| AppInfo {
            name: app.name,
            path: app.app_id.clone(),
            bundle_id: Some(app.app_id),
        }))
    }

    fn applications(&self) -> Result<Vec<AppInfo>, String> {
        let epoch = self.check_unlocked()?;
        let apps = self.backend.discover_apps().map_err(|e| e.to_string())?;
        if self.check_unlocked()? != epoch {
            return Err("session changed".into());
        }
        Ok(apps
            .into_iter()
            .map(|app| AppInfo {
                name: app.name,
                path: app.path.to_string_lossy().into_owned(),
                bundle_id: Some(app.app_id),
            })
            .collect())
    }

    fn launch_command(&self, req: LaunchCommandRequest) -> Result<(), String> {
        let epoch = self.check_unlocked()?;
        let target_plugin = match req.target_extension {
            Some(ref ext) if ext.contains('.') => ext.clone(),
            Some(ref ext) => format!("ext.{ext}"),
            None => req.plugin_id.as_str().to_string(),
        };
        let stable_key = format!("{target_plugin}:{}", req.command_name);
        let origin = self.backend.frontmost_app();
        match self.sender.request(move |brain| {
            if brain.sender.epoch() != epoch {
                return crate::error("session_changed", "Session changed");
            }
            brain.launch_extension(
                &stable_key,
                req.arguments,
                req.context,
                req.fallback_text,
                origin,
            )
        }) {
            cast_protocol::IpcResponse::Ok { .. } => Ok(()),
            cast_protocol::IpcResponse::Error { message, .. } => Err(message),
        }
    }

    fn open_preferences(&self, plugin_id: &PluginId) -> Result<(), String> {
        let epoch = self.check_unlocked()?;
        let pid = plugin_id.clone();
        match self.sender.request(move |brain| {
            if brain.sender.epoch() != epoch || !brain.state.plugins().is_active(&pid) {
                return crate::error("unavailable", "Extension no longer active");
            }
            brain.run_command("builtin.system:open-config", None)
        }) {
            cast_protocol::IpcResponse::Ok { .. } => Ok(()),
            cast_protocol::IpcResponse::Error { message, .. } => Err(message),
        }
    }

    fn confirm_alert(&self, req: ConfirmAlertRequest) -> Result<bool, String> {
        let epoch = self.check_unlocked()?;
        let (tx, rx) = sync_channel(1);
        let tx = Arc::new(tx);
        let pending = Arc::downgrade(&tx);
        let deadline = Instant::now() + Duration::from_secs(60);
        self.sender
            .tx
            .try_send(Box::new(move |brain| {
                if brain.sender.epoch() != epoch
                    || brain.state.lock_epoch() != epoch
                    || Instant::now() >= deadline
                    || brain.script_modal()
                    || !brain.state.is_visible()
                    || brain.state.snapshot().confirmation.is_some()
                {
                    return;
                }
                brain.state.request_confirmation(
                    req.title,
                    req.message.unwrap_or_default(),
                    req.primary_action.unwrap_or_else(|| "Confirm".into()),
                    req.destructive,
                    cast_core::CoreEffect::ExtensionAlertConfirmed,
                    brain.now_monotonic(),
                );
                if let Some(id) = brain.state.pending_extension_alert() {
                    brain.workers.extensions.alert = Some((id, tx));
                    brain.publish_snapshot();
                }
            }))
            .map_err(|_| "brain command queue full".to_owned())?;
        // This bridge is synchronous, but the supervisor must keep servicing lock and exit.
        let result = tokio::task::block_in_place(|| {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        });
        if matches!(result, Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
            let _ = self.sender.tx.try_send(Box::new(move |brain| {
                if let Some((id, tx)) = &brain.workers.extensions.alert
                    && pending.ptr_eq(&Arc::downgrade(tx))
                    && let Some(session_id) = brain.state.snapshot().session_id
                {
                    brain.handle_intent(UiIntent::ConfirmationCancel {
                        session_id,
                        confirm_gen: *id,
                    });
                }
            }));
        }
        Ok(result.unwrap_or(false) && self.check_unlocked()? == epoch)
    }
}

enum HostCmd {
    Selection(PluginId, UiIntent),
    Invoke {
        authorization: std::sync::Weak<()>,
        epoch: u64,
        ext: DiscoveredExtension,
        session_id: SessionId,
        command_id: String,
        arguments: BTreeMap<String, String>,
        fallback_text: Option<String>,
        launch_context: Option<serde_json::Value>,
        preferences: BTreeMap<String, String>,
        granted_capabilities: CapabilitySet,
    },
    QueryChanged {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        query_gen: QueryGen,
        query: String,
    },
    FilterChanged {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        filter_id: String,
    },
    ExecuteAction {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        target_item_id: Option<ItemId>,
        action_id: ActionId,
    },
    SubmitForm {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        values: BTreeMap<String, String>,
    },
    PopView {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
    },
    Terminate(PluginId),
    TerminateAll(std::sync::mpsc::SyncSender<()>),
}

struct RunningSupervisor {
    cmd_tx: tokio_mpsc::UnboundedSender<HostCmd>,
}

/// Manages discovered external extensions, active frame mappings, pending OAuth callbacks,
/// and the lazily-started `ExtensionHost` Tokio supervisor.
pub(crate) struct ExtensionManager {
    sender: BrainSender,
    store: Database,
    policy: Arc<Mutex<BridgePolicy>>,
    discovered: HashMap<PluginId, DiscoveredExtension>,
    supervisor: Option<RunningSupervisor>,
    approvals: Option<ApprovalStore>,
    authorization: Arc<()>,
    awaiting_view: Option<(PluginId, SessionId)>,
    pending_command: HashMap<PluginId, SessionId>,
    alert: Option<(u64, Arc<std::sync::mpsc::SyncSender<bool>>)>,
    guest_to_core: HashMap<(PluginId, FrameId), FrameId>,
    core_to_guest: HashMap<(PluginId, FrameId), (SessionId, FrameId)>,
    pending_oauth: Arc<Mutex<HashMap<String, oneshot::Sender<String>>>>,
    #[cfg(test)]
    terminate_all_count: usize,
}

impl ExtensionManager {
    pub(crate) fn new(sender: BrainSender, store: Database) -> Self {
        Self {
            sender,
            store,
            policy: Arc::new(Mutex::new(BridgePolicy::default())),
            discovered: HashMap::new(),
            supervisor: None,
            approvals: dirs::data_local_dir().map(ApprovalStore::in_data_dir),
            authorization: Arc::new(()),
            awaiting_view: None,
            pending_command: HashMap::new(),
            alert: None,
            guest_to_core: HashMap::new(),
            core_to_guest: HashMap::new(),
            pending_oauth: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            terminate_all_count: 0,
        }
    }

    pub(crate) fn update_policy(&self, config: &AeroCastConfig) {
        let mut policy = self.policy.lock().unwrap();
        policy.excluded_apps = config.clipboard.excluded_apps.clone();
        policy.max_clipboard_bytes = config
            .clipboard
            .max_item_mb
            .saturating_mul(1024 * 1024)
            .min(1024 * 1024);
        policy.clipboard_enabled = config.clipboard.enabled;
    }

    pub(crate) fn set_discovered(&mut self, exts: Vec<DiscoveredExtension>) {
        self.discovered.clear();
        for ext in exts {
            self.discovered.insert(ext.manifest.id.clone(), ext);
        }
    }

    pub(crate) fn get(&self, plugin_id: &PluginId) -> Option<&DiscoveredExtension> {
        self.discovered.get(plugin_id)
    }

    #[cfg(test)]
    pub(crate) fn terminate_all_count(&self) -> usize {
        self.terminate_all_count
    }

    /// Registers a pending OAuth `state` nonce whose callback will arrive via `aerocast://oauth/callback`.
    #[allow(dead_code)]
    pub(crate) fn register_oauth_state(&self, state: String) -> oneshot::Receiver<String> {
        let (tx, rx) = oneshot::channel();
        self.pending_oauth.lock().unwrap().insert(state, tx);
        rx
    }

    /// Delivers an `aerocast://oauth/callback?state=...&code=...` deeplink to a waiting OAuth flow.
    pub(crate) fn complete_oauth_callback(&self, state: &str, code: &str) -> Result<(), String> {
        if state.trim().is_empty() || code.trim().is_empty() {
            return Err("OAuth callback missing state or code".into());
        }
        let sender = self.pending_oauth.lock().unwrap().remove(state);
        let Some(tx) = sender else {
            return Err("No pending OAuth flow for callback state".into());
        };
        let url = format!(
            "aerocast://oauth/callback?code={}&state={}",
            percent_encode_query(code),
            percent_encode_query(state)
        );
        tx.send(url)
            .map_err(|_| "Pending OAuth flow already closed".to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn invoke_command(
        &mut self,
        backend: &Arc<dyn PlatformBackend>,
        config: &AeroCastConfig,
        plugin_id: &PluginId,
        session_id: SessionId,
        command_id: String,
        arguments: BTreeMap<String, String>,
        fallback_text: Option<String>,
        launch_context: Option<serde_json::Value>,
        actions: &std::sync::mpsc::SyncSender<Box<dyn FnOnce() + Send>>,
        granted_capabilities: CapabilitySet,
    ) -> Result<(), String> {
        let Some(ext) = self.discovered.get(plugin_id).cloned() else {
            return Err(format!(
                "Extension '{}' is not discovered",
                plugin_id.as_str()
            ));
        };
        self.update_policy(config);
        let cmd_tx = self.ensure_supervisor(backend, config);
        let authorization = Arc::downgrade(&self.authorization);
        let epoch = self.sender.epoch();
        if epoch % 2 != 0 || ext.manifest.capabilities != granted_capabilities {
            return Err("Extension authorization changed".into());
        }
        if ext.manifest.preferences.is_empty()
            && ext
                .manifest
                .commands
                .iter()
                .any(|cmd| cmd.id == command_id && cmd.preferences.is_empty())
        {
            cmd_tx
                .send(HostCmd::Invoke {
                    authorization,
                    epoch,
                    ext,
                    session_id,
                    command_id,
                    arguments,
                    fallback_text,
                    launch_context,
                    preferences: BTreeMap::new(),
                    granted_capabilities,
                })
                .map_err(|_| "Extension host supervisor unavailable".to_string())?;
            self.awaiting_view = Some((plugin_id.clone(), session_id));
            self.pending_command.insert(plugin_id.clone(), session_id);
            return Ok(());
        }
        let bridge = DaemonHostBridge::new(
            backend.clone(),
            self.store.clone(),
            self.sender.clone(),
            self.policy.clone(),
        );
        let overrides = config
            .plugin_overrides
            .get(plugin_id.as_str())
            .map(|p| p.preferences.clone())
            .unwrap_or_default();
        let approvals = self
            .approvals
            .clone()
            .ok_or("Execution approvals unavailable")?;
        // Package checks and keychain prompts must not block Brain or the supervisor's termination queue.
        actions
            .try_send(Box::new(move || {
                if authorization.upgrade().is_none() || bridge.check_unlocked() != Ok(epoch) {
                    return;
                }
                let result = approvals
                    .verify_execution(&ext)
                    .map_err(|e| format!("{e}. Run `aerocast plugin review <id>`."))
                    .and_then(|()| {
                        bridge.resolve_preferences(
                            &ext.manifest,
                            &command_id,
                            overrides,
                            &granted_capabilities,
                        )
                    });
                if authorization.upgrade().is_none() || bridge.check_unlocked() != Ok(epoch) {
                    return;
                }
                let preferences = match result {
                    Ok(values) => values,
                    Err(msg) => {
                        let pid = ext.manifest.id.clone();
                        let _ = bridge.sender.tx.try_send(Box::new(move |brain| {
                            if authorization.upgrade().is_some()
                                && brain.sender.epoch() == epoch
                                && brain.state.visible_session() == Some(session_id)
                            {
                                brain.workers.extensions.awaiting_view = None;
                                brain.workers.extensions.pending_command.remove(&pid);
                                brain.state.show_toast(
                                    ToastStyle::Failure,
                                    "Extension preferences",
                                    Some(msg),
                                );
                                brain.publish_snapshot();
                            }
                        }));
                        return;
                    }
                };
                let _ = cmd_tx.send(HostCmd::Invoke {
                    authorization,
                    epoch,
                    ext,
                    session_id,
                    command_id,
                    arguments,
                    fallback_text,
                    launch_context,
                    preferences,
                    granted_capabilities,
                });
            }))
            .map_err(|_| "Extension action queue unavailable".to_string())?;
        self.awaiting_view = Some((plugin_id.clone(), session_id));
        self.pending_command.insert(plugin_id.clone(), session_id);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn record_pending_command_for_test(
        &mut self,
        plugin_id: PluginId,
        session_id: SessionId,
    ) {
        self.awaiting_view = Some((plugin_id.clone(), session_id));
        self.pending_command.insert(plugin_id, session_id);
    }

    pub(crate) fn finish_alert(&mut self, confirmed: bool) {
        if let Some((_, tx)) = self.alert.take() {
            let _ = tx.try_send(confirmed);
        }
    }

    fn guest_frame(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
    ) -> Option<FrameId> {
        let &(sid, frame_id) = self
            .core_to_guest
            .get(&(plugin_id.clone(), core_frame_id))?;
        (sid == session_id).then_some(frame_id)
    }

    pub(crate) fn select_index(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
        view_gen: ViewGen,
        index: usize,
    ) {
        let Some(sup) = &self.supervisor else { return };
        let Some(frame_id) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        let _ = sup.cmd_tx.send(HostCmd::Selection(
            plugin_id.clone(),
            UiIntent::SelectIndex {
                session_id,
                frame_id,
                view_gen,
                index,
            },
        ));
    }

    pub(crate) fn query_changed(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
        query_gen: QueryGen,
        query: String,
    ) {
        let Some(sup) = &self.supervisor else { return };
        let Some(guest_fid) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        let _ = sup.cmd_tx.send(HostCmd::QueryChanged {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: guest_fid,
            query_gen,
            query,
        });
    }

    pub(crate) fn filter_changed(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
        filter_id: String,
    ) {
        let Some(sup) = &self.supervisor else { return };
        let Some(guest_fid) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        let _ = sup.cmd_tx.send(HostCmd::FilterChanged {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: guest_fid,
            filter_id,
        });
    }

    pub(crate) fn execute_action(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
        target_item_id: Option<ItemId>,
        action_id: ActionId,
    ) {
        let Some(sup) = &self.supervisor else { return };
        let Some(guest_fid) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        let _ = sup.cmd_tx.send(HostCmd::ExecuteAction {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: guest_fid,
            target_item_id,
            action_id,
        });
    }

    pub(crate) fn submit_form(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
        values: BTreeMap<String, String>,
    ) {
        let Some(sup) = &self.supervisor else { return };
        let Some(guest_fid) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        let _ = sup.cmd_tx.send(HostCmd::SubmitForm {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: guest_fid,
            values,
        });
    }

    pub(crate) fn pop_view(
        &mut self,
        plugin_id: &PluginId,
        session_id: SessionId,
        core_frame_id: FrameId,
    ) {
        let Some(guest_fid) = self.guest_frame(plugin_id, session_id, core_frame_id) else {
            return;
        };
        self.core_to_guest
            .remove(&(plugin_id.clone(), core_frame_id));
        self.guest_to_core.remove(&(plugin_id.clone(), guest_fid));
        let Some(sup) = &self.supervisor else { return };
        let _ = sup.cmd_tx.send(HostCmd::PopView {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: guest_fid,
        });
    }

    pub(crate) fn terminate(&mut self, plugin_id: &PluginId) {
        self.authorization = Arc::new(());
        self.clear_frames_for(plugin_id);
        if let Some(sup) = &self.supervisor {
            let _ = sup.cmd_tx.send(HostCmd::Terminate(plugin_id.clone()));
        }
    }

    pub(crate) fn terminate_all(&mut self) {
        self.authorization = Arc::new(());
        self.finish_alert(false);
        #[cfg(test)]
        {
            self.terminate_all_count += 1;
        }
        self.guest_to_core.clear();
        self.core_to_guest.clear();
        self.awaiting_view = None;
        self.pending_command.clear();
        self.pending_oauth.lock().unwrap().clear();
        if let Some(sup) = self.supervisor.take() {
            let (ack_tx, ack_rx) = sync_channel(1);
            if sup.cmd_tx.send(HostCmd::TerminateAll(ack_tx)).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_millis(250));
            }
        }
    }

    fn clear_frames_for(&mut self, plugin_id: &PluginId) {
        if self
            .awaiting_view
            .as_ref()
            .is_some_and(|(pid, _)| pid == plugin_id)
        {
            self.awaiting_view = None;
        }
        self.pending_command.remove(plugin_id);
        self.guest_to_core.retain(|(pid, _), _| pid != plugin_id);
        self.core_to_guest.retain(|(pid, _), _| pid != plugin_id);
    }

    fn host_config(config: &AeroCastConfig) -> ExtensionHostConfig {
        let mut host_cfg =
            ExtensionHostConfig::new(runtime_cache_dir(), extension_support_base_dir());
        host_cfg.node_path = config.extensions.node_path.as_deref().map(expand_tilde);
        host_cfg.appearance = if cast_protocol::appearance::lookup(&config.general.theme).light {
            "light".into()
        } else {
            "dark".into()
        };
        host_cfg.max_idle = Duration::from_secs(config.plugins_runtime.idle_reap_secs.max(10));
        host_cfg.memory_limit_mb = config.extensions.memory_limit_mb;
        host_cfg.command_timeout = Duration::from_secs(config.extensions.timeout_secs);
        host_cfg.inline_timeout = Duration::from_millis(config.plugins_runtime.inline_timeout_ms);
        if std::env::var_os("AEROCAST_ALLOW_UNSANDBOXED_EXTENSIONS").is_some() {
            tracing::warn!(
                "AEROCAST_ALLOW_UNSANDBOXED_EXTENSIONS is ignored; use `aerocast plugin review <id>` for per-package approval"
            );
        }
        host_cfg
    }

    fn ensure_supervisor(
        &mut self,
        backend: &Arc<dyn PlatformBackend>,
        config: &AeroCastConfig,
    ) -> tokio_mpsc::UnboundedSender<HostCmd> {
        if let Some(sup) = &self.supervisor
            && !sup.cmd_tx.is_closed()
        {
            return sup.cmd_tx.clone();
        }

        let mut host_cfg = Self::host_config(config);
        host_cfg.approvals = self.approvals.clone();

        let bridge = Arc::new(DaemonHostBridge::new(
            backend.clone(),
            self.store.clone(),
            self.sender.clone(),
            self.policy.clone(),
        ));
        let sender = self.sender.clone();
        let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<HostCmd>();

        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                tracing::error!("failed to start tokio runtime for ExtensionHost");
                return;
            };
            rt.block_on(async move {
                let max_idle = host_cfg.max_idle;
                let (mut host, mut event_rx) = ExtensionHost::new(host_cfg, bridge);
                let mut reap_tick = tokio::time::interval(Duration::from_secs(30));
                reap_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                loop {
                    tokio::select! {
                        maybe_cmd = cmd_rx.recv() => {
                            let Some(cmd) = maybe_cmd else {
                                host.terminate_all();
                                break;
                            };
                                match cmd {
                                    HostCmd::Selection(plugin_id, intent) => {
                                        let _ = host.send_ui_intent(&plugin_id, intent).await;
                                    }
                                HostCmd::Invoke {
                                    authorization,
                                    epoch,
                                    ext,
                                    session_id,
                                    command_id,
                                    arguments,
                                    fallback_text,
                                    launch_context,
                                    preferences,
                                    granted_capabilities,
                                } => {
                                    if authorization.upgrade().is_none() || sender.epoch() != epoch {
                                        continue;
                                    }
                                    let pid = ext.manifest.id.clone();
                                    if let Err(err) = host
                                        .invoke_command(
                                            &ext,
                                            session_id,
                                            &command_id,
                                            arguments,
                                            fallback_text,
                                            launch_context,
                                            preferences,
                                            granted_capabilities,
                                        )
                                        .await
                                    {
                                        let msg = err.to_string();
                                        let _ = sender.tx.try_send(Box::new(move |brain| {
                                            if !brain.state.is_locked()
                                                && authorization.upgrade().is_some()
                                                && brain.sender.epoch() == epoch
                                                && brain.workers.extensions.pending_command.get(&pid) == Some(&session_id)
                                            {
                                                brain.workers.extensions.clear_frames_for(&pid);
                                                brain.state.show_toast(
                                                    ToastStyle::Failure,
                                                    format!("Failed to launch {}", pid.as_str()),
                                                    Some(msg),
                                                );
                                                brain.publish_snapshot();
                                            }
                                        }));
                                    }
                                }
                                HostCmd::QueryChanged {
                                    plugin_id,
                                    session_id,
                                    frame_id,
                                    query_gen,
                                    query,
                                } => {
                                    let _ = host
                                        .query_changed(
                                            &plugin_id,
                                            session_id,
                                            frame_id,
                                            query_gen,
                                            query,
                                        )
                                        .await;
                                }
                                HostCmd::FilterChanged {
                                    plugin_id,
                                    session_id,
                                    frame_id,
                                    filter_id,
                                } => {
                                    let _ = host
                                        .filter_changed(&plugin_id, session_id, frame_id, filter_id)
                                        .await;
                                }
                                HostCmd::ExecuteAction {
                                    plugin_id,
                                    session_id,
                                    frame_id,
                                    target_item_id,
                                    action_id,
                                } => {
                                    let _ = host
                                        .execute_action(
                                            &plugin_id,
                                            session_id,
                                            frame_id,
                                            target_item_id,
                                            action_id,
                                        )
                                        .await;
                                }
                                HostCmd::SubmitForm {
                                    plugin_id,
                                    session_id,
                                    frame_id,
                                    values,
                                } => {
                                    let _ = host
                                        .submit_form(&plugin_id, session_id, frame_id, values)
                                        .await;
                                }
                                HostCmd::PopView {
                                    plugin_id,
                                    session_id,
                                    frame_id,
                                } => {
                                    let _ = host.pop_view(&plugin_id, session_id, frame_id).await;
                                }
                                HostCmd::Terminate(plugin_id) => {
                                    let _ = host.terminate(&plugin_id);
                                }
                                HostCmd::TerminateAll(ack) => {
                                    host.terminate_all();
                                    let _ = ack.try_send(());
                                }
                            }
                        }
                        maybe_evt = event_rx.recv() => {
                            let Some(evt) = maybe_evt else {
                                break;
                            };
                            let _ = sender.tx.try_send(Box::new(move |brain| {
                                brain.handle_extension_event(evt);
                            }));
                        }
                        _ = reap_tick.tick() => {
                            let _ = host.reap_idle(max_idle);
                        }
                    }
                }
            });
        });

        self.supervisor = Some(RunningSupervisor {
            cmd_tx: cmd_tx.clone(),
        });
        cmd_tx
    }
}

impl BrainHost {
    pub(crate) fn reset_for_deeplink(&mut self) {
        self.state.clear_stashed_form();
        if self.state.is_visible() {
            // Retire the session, too: queued guest renders must not cover the deeplink.
            self.state.pop_to_root(true);
            self.state.hide(false, self.now_monotonic());
        }
        self.sync_extension_frames();
    }

    pub(crate) fn sync_extension_frames(&mut self) {
        let extensions = &mut self.workers.extensions;
        if extensions.awaiting_view.as_ref().is_some_and(|(_, sid)| {
            self.state.active_root_query().is_none() || self.state.visible_session() != Some(*sid)
        }) {
            extensions.awaiting_view = None;
        }
        extensions
            .core_to_guest
            .retain(|(pid, fid), _| self.state.has_extension_frame(pid, *fid));
        extensions
            .guest_to_core
            .retain(|(pid, _), fid| self.state.has_extension_frame(pid, *fid));
        if extensions
            .alert
            .as_ref()
            .is_some_and(|(id, _)| self.state.pending_extension_alert() != Some(*id))
        {
            extensions.finish_alert(false);
        }
    }

    pub(crate) fn run_extension_args(
        &mut self,
        stable_key: &str,
        args: Vec<String>,
        origin: Option<cast_platform::FrontmostApp>,
    ) -> cast_protocol::IpcResponse {
        let mut arguments = BTreeMap::new();
        for arg in args {
            let Some((name, value)) = arg.split_once('=') else {
                return crate::error("invalid_args", "Expected key=value");
            };
            if name.trim().is_empty()
                || name != name.trim()
                || name.chars().any(char::is_control)
                || arguments
                    .insert(name.to_owned(), value.to_owned())
                    .is_some()
            {
                return crate::error("invalid_args", "Expected a unique argument name");
            }
        }
        self.launch_extension(stable_key, arguments, None, None, origin)
    }

    fn launch_extension(
        &mut self,
        stable_key: &str,
        mut arguments: BTreeMap<String, String>,
        context: Option<serde_json::Value>,
        fallback: Option<String>,
        origin: Option<cast_platform::FrontmostApp>,
    ) -> cast_protocol::IpcResponse {
        if self.script_modal() {
            return crate::error("busy", "Finish the active script first");
        }
        let key = StableCommandKey(stable_key.into());
        if !self
            .state
            .catalog_entries()
            .any(|e| e.stable_key == key && !e.plugin_id.is_builtin())
        {
            return crate::error(
                "unsupported_args",
                "Expected an installed extension command",
            );
        }
        if arguments.contains_key("__launch_context__") {
            return crate::error("invalid_args", "Reserved argument name");
        }
        if let Some(value) = context {
            arguments.insert("__launch_context__".into(), value.to_string());
        }
        let now = self.now_monotonic();
        let wall = self.now_wall();
        let intent = match self.state.focus_command(&key, origin, now, wall) {
            Ok(Some(intent)) => intent,
            Ok(None) => return crate::error("unavailable", "Command already open"),
            Err(message) => return crate::error("unavailable", message),
        };
        self.workers.revoke_activation();
        self.sync_search();
        let mut effects = self.state.handle_intent(intent, now, wall);
        let Some(cast_core::CoreEffect::ExecutePluginAction {
            payload,
            fallback_text,
            ..
        }) = effects.iter_mut().find(|effect| {
            matches!(effect,
                cast_core::CoreEffect::ExecutePluginAction { stable_key, .. } if stable_key == &key)
        })
        else {
            return crate::error("unavailable", "Cannot activate extension");
        };
        payload.extend(arguments);
        *fallback_text = fallback;
        self.apply_effects(effects);
        self.publish_snapshot();
        cast_protocol::IpcResponse::Ok {
            message: Some(format!("Activated {stable_key}")),
            data: None,
        }
    }

    pub(crate) fn handle_extension_event(&mut self, event: ExtensionEvent) {
        if self.state.is_locked() || self.sender.epoch() != self.state.lock_epoch() {
            return;
        }
        if let ExtensionEvent::RenderTree {
            plugin_id,
            session_id,
            ..
        }
        | ExtensionEvent::PushView {
            plugin_id,
            session_id,
            ..
        }
        | ExtensionEvent::PopView {
            plugin_id,
            session_id,
        }
        | ExtensionEvent::PopToRoot {
            plugin_id,
            session_id,
            ..
        }
        | ExtensionEvent::CloseMainWindow {
            plugin_id,
            session_id,
            ..
        } = &event
        {
            let manager = &self.workers.extensions;
            let owns_top = self
                .state
                .active_extension_frame()
                .is_some_and(|(owner, frame)| {
                    owner == plugin_id && manager.guest_frame(owner, *session_id, frame).is_some()
                });
            let launching = manager
                .awaiting_view
                .as_ref()
                .is_some_and(|(pid, sid)| pid == plugin_id && sid == session_id)
                && self.state.active_root_query().is_some();
            if !self.state.plugins().is_active(plugin_id)
                || self.script_modal()
                || self.state.visible_session() != Some(*session_id)
                || self.state.snapshot().confirmation.is_some()
                || !(owns_top
                    || launching
                        && !matches!(
                            event,
                            ExtensionEvent::PushView { .. } | ExtensionEvent::PopView { .. }
                        ))
            {
                return;
            }
        }
        match event {
            ExtensionEvent::RenderTree {
                plugin_id,
                session_id,
                frame_id: guest_fid,
                view,
            } => {
                let existing = self
                    .workers
                    .extensions
                    .guest_to_core
                    .get(&(plugin_id.clone(), guest_fid))
                    .copied();
                if let Some(core_fid) = existing {
                    if self.state.active_extension_frame() != Some((&plugin_id, core_fid)) {
                        return;
                    }
                    self.state.update_extension_view(&plugin_id, core_fid, view);
                } else if self.workers.extensions.awaiting_view.as_ref()
                    == Some(&(plugin_id.clone(), session_id))
                    && let Some(core_fid) = self.state.push_extension_view(plugin_id.clone(), view)
                {
                    self.workers.extensions.awaiting_view = None;
                    self.workers
                        .extensions
                        .guest_to_core
                        .insert((plugin_id.clone(), guest_fid), core_fid);
                    self.workers
                        .extensions
                        .core_to_guest
                        .insert((plugin_id, core_fid), (session_id, guest_fid));
                }
                self.publish_snapshot();
            }
            ExtensionEvent::PushView {
                plugin_id,
                session_id,
                frame_id: guest_fid,
                view,
            } => {
                if self
                    .workers
                    .extensions
                    .guest_to_core
                    .contains_key(&(plugin_id.clone(), guest_fid))
                {
                    return;
                }
                if let Some(core_fid) = self.state.push_extension_view(plugin_id.clone(), view) {
                    self.workers
                        .extensions
                        .guest_to_core
                        .insert((plugin_id.clone(), guest_fid), core_fid);
                    self.workers
                        .extensions
                        .core_to_guest
                        .insert((plugin_id, core_fid), (session_id, guest_fid));
                    self.publish_snapshot();
                }
            }
            ExtensionEvent::PopView { .. } => {
                if self.state.pop_view() {
                    self.publish_snapshot();
                }
            }
            ExtensionEvent::PopToRoot {
                plugin_id,
                clear_search_bar,
                ..
            } => {
                self.workers.extensions.clear_frames_for(&plugin_id);
                self.state.pop_to_root(clear_search_bar);
                self.publish_snapshot();
            }
            ExtensionEvent::CloseMainWindow {
                plugin_id,
                clear_root_search,
                ..
            } => {
                self.workers.extensions.clear_frames_for(&plugin_id);
                if clear_root_search {
                    self.state.pop_to_root(true);
                }
                self.state.hide_after_action(self.now_monotonic());
                self.publish_snapshot();
            }
            ExtensionEvent::ShowToast { plugin_id, toast } => {
                if !self.state.plugins().is_active(&plugin_id) {
                    return;
                }
                self.state
                    .show_toast(toast.style, toast.title, toast.message);
                self.publish_snapshot();
            }
            ExtensionEvent::ShowHud { plugin_id, hud } => {
                if !self.state.plugins().is_active(&plugin_id) {
                    return;
                }
                self.state.show_hud(hud.message);
                self.publish_snapshot();
            }
            ExtensionEvent::CommandComplete { plugin_id } => {
                if self
                    .workers
                    .extensions
                    .awaiting_view
                    .as_ref()
                    .is_some_and(|(pid, _)| pid == &plugin_id)
                {
                    self.workers.extensions.awaiting_view = None;
                }
                if let Some(sid) = self.workers.extensions.pending_command.remove(&plugin_id) {
                    if self.state.visible_session() == Some(sid) {
                        self.state.mark_action_completed();
                    } else if !self.state.is_locked() {
                        self.state.clear_saved_state_for_session(sid);
                    }
                }
                tracing::debug!(plugin = %plugin_id.as_str(), "extension command completed");
            }
            ExtensionEvent::Error { plugin_id, message } => {
                self.workers.extensions.pending_command.remove(&plugin_id);
                if !self.state.plugins().is_active(&plugin_id) {
                    return;
                }
                self.state.show_toast(
                    ToastStyle::Failure,
                    format!("Extension error ({})", plugin_id.as_str()),
                    Some(message),
                );
                self.publish_snapshot();
            }
            ExtensionEvent::Exited { plugin_id, code } => {
                tracing::debug!(plugin = %plugin_id.as_str(), ?code, "extension worker exited");
                self.workers.extensions.clear_frames_for(&plugin_id);
                let mut changed = false;
                while self
                    .state
                    .active_extension_frame()
                    .is_some_and(|(owner, _)| owner == &plugin_id)
                    && self.state.pop_view()
                {
                    changed = true;
                }
                if changed {
                    self.publish_snapshot();
                }
            }
        }
    }
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CatalogLoad, stage};
    use cast_core::CoreEffect;
    use cast_platform::{MockPlatformBackend, SimInstant, SimWallTime};
    use cast_protocol::{IpcRequest, IpcResponse, UiIntent, ViewNode};
    use cast_storage::Store;
    use cast_ui::UiMailbox;
    use std::fs;
    use tempfile::TempDir;

    fn write_sample_extension(root: &Path, id: &str, name: &str, with_cap: bool) {
        let dir = root.join(name.to_ascii_lowercase());
        fs::create_dir_all(dir.join("dist")).unwrap();
        let cap_section = if with_cap {
            "[capabilities]\nclipboard_write = true\n"
        } else {
            ""
        };
        fs::write(
            dir.join("plugin.toml"),
            format!(
                r#"
id = "{id}"
name = "{name}"
version = "1.0.0"
runtime = "node-compat"
entrypoint = "dist/main.js"

[[commands]]
id = "hello"
title = "{name} Hello"
mode = "view"

{cap_section}
"#
            ),
        )
        .unwrap();
        fs::write(dir.join("dist/main.js"), "export default () => null;").unwrap();
    }

    fn make_brain(
        cfg: AeroCastConfig,
        store: Database,
        mock: Arc<MockPlatformBackend>,
    ) -> (BrainHost, std::sync::mpsc::Receiver<crate::workers::Update>) {
        let backend: Arc<dyn PlatformBackend> = mock;
        let staged = stage(cfg, &backend, &store, CatalogLoad::Startup).unwrap();
        let mut state = staged.state;
        state.show(None, SimInstant(0), SimWallTime(0));
        let (sender, updates) = BrainSender::channel(0);
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let mut workers = crate::workers::Workers::new(&sender, store.clone());
        workers.extensions.set_discovered(staged.discovered);
        workers.extensions.update_policy(state.config());
        workers.expander = crate::expander::AutoExpander::from_config(
            state.config(),
            backend.profile(),
            staged.auto_expand,
        );
        let brain = BrainHost {
            backend,
            boot_instant: Instant::now(),
            state,
            plugins: staged.plugins,
            store,
            mailbox,
            workers,
            sender,
        };
        (brain, updates)
    }

    #[test]
    fn locked_bridge_denies_storage_and_application_listing() {
        let (sender, _) = BrainSender::channel(1);
        let bridge = DaemonHostBridge::new(
            Arc::new(MockPlatformBackend::default()),
            Arc::new(Mutex::new(None)),
            sender,
            Default::default(),
        );
        let pid = PluginId::new("ext.demo");
        for result in [
            bridge.storage_get(&pid, "x").map(drop),
            bridge.storage_set(&pid, "x", "y", false),
            bridge.storage_remove(&pid, "x"),
            bridge.storage_clear(&pid),
            bridge.storage_all(&pid).map(drop),
            bridge.applications().map(drop),
        ] {
            assert_eq!(result.unwrap_err(), "session is locked");
        }
    }

    #[test]
    fn cli_extension_args_reach_command_validation() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        let (mut brain, _updates) = make_brain(cfg, Arc::new(Mutex::new(None)), Arc::default());
        let response = brain.handle_ipc(
            IpcRequest::RunCommand {
                stable_key: "ext.gh:hello".into(),
                args: vec!["bad-key".into()],
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(response, IpcResponse::Error { code, .. } if code == "invalid_args"));
    }

    #[test]
    fn disk_secret_unlock_does_not_leave_the_shared_catalog_store_unlocked() {
        let dir = TempDir::new().unwrap();
        let (sender, _updates) = BrainSender::channel(0);
        let store = Arc::new(Mutex::new(Some(
            Store::open(&dir.path().join("store.db")).unwrap(),
        )));
        let bridge = DaemonHostBridge::new(
            Arc::new(MockPlatformBackend::default()),
            store.clone(),
            sender,
            Default::default(),
        );
        let pid = PluginId::new("ext.demo");
        bridge.storage_set(&pid, "secret", "value", true).unwrap();
        let guard = store.lock().unwrap();
        assert_eq!(
            guard.as_ref().unwrap().key_state(),
            cast_storage::KeyStateKind::Locked
        );
    }

    #[test]
    fn unlocked_bridge_can_persist_an_extension_secret_without_clipboard_history() {
        let (sender, _updates) = BrainSender::channel(0);
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let bridge = DaemonHostBridge::new(
            Arc::new(MockPlatformBackend::default()),
            store.clone(),
            sender,
            Default::default(),
        );
        let pid = PluginId::new("ext.demo");
        bridge.storage_set(&pid, "secret", "value", true).unwrap();
        assert_eq!(
            bridge.storage_get(&pid, "secret").unwrap().as_deref(),
            Some("value")
        );
    }

    #[test]
    fn named_application_resolves_only_discovered_apps_and_never_falls_back() {
        let (sender, _) = BrainSender::channel(0);
        let app = cast_platform::InstalledApp {
            app_id: "org.example.viewer".into(),
            name: "Document Viewer".into(),
            path: "/applications/Document Viewer.desktop".into(),
            keywords: vec![],
        };
        let backend = Arc::new(MockPlatformBackend::with_apps(vec![app.clone()]));
        let bridge = DaemonHostBridge::new(
            backend.clone(),
            Arc::new(Mutex::new(None)),
            sender,
            Default::default(),
        );
        let url = "https://example.org/a?x=1&y=2";
        for selector in ["Document Viewer", "org.example.viewer", "document viewer"] {
            bridge.open_target(url, Some(selector)).unwrap();
        }
        let file = std::env::temp_dir().join("a --flag");
        let path = file.to_str().unwrap();
        bridge.open_target(path, Some("Document Viewer")).unwrap();
        for selector in [
            "",
            "--args",
            "/bin/sh",
            "/applications/Document Viewer.desktop",
            "Document Viewer -e",
            "Viewer",
        ] {
            assert!(bridge.open_target(url, Some(selector)).is_err());
        }
        for target in [
            "--args",
            "file:///etc/passwd",
            "https://user@example.org/",
            "relative",
        ] {
            assert!(bridge.open_target(target, Some("Document Viewer")).is_err());
        }
        backend
            .apps
            .lock()
            .unwrap()
            .push(cast_platform::InstalledApp {
                app_id: "different".into(),
                path: "/other/Viewer.desktop".into(),
                ..app
            });
        assert!(bridge.open_target(url, Some("Document Viewer")).is_err());
        *backend.locked.lock().unwrap() = true;
        assert!(bridge.open_target(url, Some("org.example.viewer")).is_err());
        assert!(backend.opened.lock().unwrap().is_empty());
        assert_eq!(
            *backend.opened_with.lock().unwrap(),
            [url, url, url, path]
                .map(|target| { (target.to_string(), "org.example.viewer".to_string()) })
        );
    }

    #[test]
    fn unsupported_application_does_not_open_default_handler() {
        let (sender, _) = BrainSender::channel(0);
        let bridge = DaemonHostBridge::new(
            Arc::new(MockPlatformBackend::default()),
            Arc::new(Mutex::new(None)),
            sender,
            Default::default(),
        );
        assert!(
            bridge
                .open_target("https://example.org", Some("missing"))
                .is_err()
        );
    }

    #[test]
    fn runtime_limits_reach_host() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.memory_limit_mb = 192;
        cfg.extensions.timeout_secs = 7;
        cfg.plugins_runtime.inline_timeout_ms = 11;
        let host = ExtensionManager::host_config(&cfg);
        assert_eq!(host.memory_limit_mb, 192);
        assert_eq!(host.command_timeout, Duration::from_secs(7));
        assert_eq!(host.inline_timeout, Duration::from_millis(11));
    }

    #[test]
    fn reload_picks_up_imported_favorites() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        let db = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let (mut brain, _) = make_brain(cfg, db.clone(), Arc::default());
        db.lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .save_favorites(&["builtin.system:open-config".into()])
            .unwrap();
        brain.reload_catalog_inline().unwrap();
        let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
            panic!()
        };
        assert!(
            sections
                .iter()
                .any(|s| s.title.as_deref() == Some("Favorites"))
        );
    }

    #[test]
    fn catalog_info_does_not_start_extension_code() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "Demo", false);
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![tmp.path().display().to_string()];
        let (mut brain, _updates) = make_brain(cfg, Arc::new(Mutex::new(None)), Arc::default());
        let id = PluginId::new("ext.demo");
        let row = catalog_entries_for_manifest(&brain.state.plugins().get(&id).unwrap().manifest)
            .remove(0);
        assert_eq!(row.actions[0].id.0, "run");
        assert!(!row.actions.iter().any(|a| a.id.0 == "extension-config"));
        brain.apply_effects(vec![CoreEffect::ExecutePluginAction {
            plugin_id: id,
            stable_key: row.stable_key,
            action_id: ActionId("extension-info".into()),
            payload: BTreeMap::new(),
            fallback_text: None,
        }]);
        assert!(brain.workers.extensions.supervisor.is_none());
        assert!(matches!(
            brain.state.snapshot().active_view,
            Some(ViewNode::Detail { .. })
        ));
    }

    #[test]
    fn preferences_request_opens_config_for_active_extension() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "Demo", false);
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![tmp.path().display().to_string()];
        let (mut brain, updates) = make_brain(cfg, Arc::new(Mutex::new(None)), Arc::default());
        let bridge = DaemonHostBridge::new(
            brain.backend.clone(),
            brain.store.clone(),
            brain.sender.clone(),
            Default::default(),
        );
        let task = std::thread::spawn(move || bridge.open_preferences(&PluginId::new("ext.demo")));
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        assert!(task.join().unwrap().is_ok());
    }

    #[test]
    fn password_preference_activity_is_deferred_and_revocation_cancels_it() {
        use cast_ext_host::approval::{ExecutionMode, PackageReview};

        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "Demo", false);
        let path = tmp.path().join("demo/plugin.toml");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("\n[[commands.preferences]]\nname='color'\ntitle='Color'\nkind='password'\nrequired=true\n");
        fs::write(path, text).unwrap();
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![tmp.path().display().to_string()];
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let (sender, _updates) = BrainSender::channel(0);
        let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
        let mut manager = ExtensionManager::new(sender.clone(), store.clone());
        let approvals = ApprovalStore::in_data_dir(tmp.path().into());
        let package = PackageReview::read(&tmp.path().join("demo"), "ext.demo").unwrap();
        approvals
            .approve(&package, package.digest(), ExecutionMode::Unsandboxed)
            .unwrap();
        manager.approvals = Some(approvals);
        manager.set_discovered(discover_for_config(&cfg, OsProfile::LinuxX11));
        let (cmd_tx, mut commands) = tokio_mpsc::unbounded_channel();
        manager.supervisor = Some(RunningSupervisor { cmd_tx });
        let (tx, rx) = sync_channel(1);
        let id = PluginId::new("ext.demo");
        let invoke = |manager: &mut ExtensionManager| {
            manager
                .invoke_command(
                    &backend,
                    &cfg,
                    &id,
                    SessionId(1),
                    "hello".into(),
                    BTreeMap::new(),
                    None,
                    None,
                    &tx,
                    CapabilitySet::default(),
                )
                .unwrap();
        };
        invoke(&mut manager);
        assert!(commands.try_recv().is_err());
        let bridge = DaemonHostBridge::new(backend.clone(), store, sender, Default::default());
        bridge
            .with_storage(true, |db| {
                db.put_ext_secret(
                    "ext.demo",
                    &cast_storage::preference_key("color"),
                    b"private",
                    1,
                )
            })
            .unwrap();
        rx.try_recv().unwrap()();
        let HostCmd::Invoke { preferences, .. } = commands.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(preferences["color"], "private");
        invoke(&mut manager);
        manager.terminate(&id);
        rx.try_recv().unwrap()();
        assert!(matches!(commands.try_recv(), Ok(HostCmd::Terminate(_))));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn bridge_dispatches_launch_to_brain() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "Demo", false);
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![tmp.path().display().to_string()];
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let mock = Arc::new(MockPlatformBackend::default());
        let (mut brain, updates) = make_brain(cfg, store.clone(), mock.clone());
        let bridge = DaemonHostBridge::new(mock, store, brain.sender.clone(), Default::default());
        let (cmd_tx, mut commands) = tokio_mpsc::unbounded_channel();
        brain.workers.extensions.supervisor = Some(RunningSupervisor { cmd_tx });
        let launch = std::thread::spawn(move || {
            bridge.launch_command(LaunchCommandRequest {
                plugin_id: PluginId::new("ext.demo"),
                target_extension: None,
                command_name: "hello".into(),
                arguments: BTreeMap::from([("name".into(), "Ada".into())]),
                context: Some(serde_json::json!({"x":1})),
                fallback_text: Some("fallback".into()),
            })
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        launch.join().unwrap().unwrap();
        let HostCmd::Invoke {
            arguments,
            launch_context,
            fallback_text,
            ..
        } = commands.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(arguments["name"], "Ada");
        assert_eq!(launch_context, Some(serde_json::json!({"x":1})));
        assert_eq!(fallback_text.as_deref(), Some("fallback"));
        let response = brain.handle_ipc(
            IpcRequest::RunCommand {
                stable_key: "ext.demo:hello".into(),
                args: vec!["url=a=b".into()],
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(response, IpcResponse::Ok { .. }));
        let HostCmd::Invoke { arguments, .. } = commands.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(arguments["url"], "a=b");
        for args in [
            vec!["bad".into()],
            vec!["=x".into()],
            vec!["__launch_context__={}".into()],
            vec!["x=1".into(), "x=2".into()],
        ] {
            assert!(matches!(
                brain.handle_ipc(
                    IpcRequest::RunCommand {
                        stable_key: "ext.demo:hello".into(),
                        args
                    },
                    None,
                    OsProfile::LinuxX11,
                ),
                IpcResponse::Error { .. }
            ));
        }
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn guest_pop_retires_mapping_and_late_render_cannot_revive_it() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "Demo", false);
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![tmp.path().display().to_string()];
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let (mut brain, _) = make_brain(cfg, store, Arc::new(MockPlatformBackend::default()));
        let (cmd_tx, mut commands) = tokio_mpsc::unbounded_channel();
        brain.workers.extensions.supervisor = Some(RunningSupervisor { cmd_tx });
        assert!(matches!(
            brain.run_command("ext.demo:hello", None),
            IpcResponse::Ok { .. }
        ));
        let snapshot = brain.state.snapshot();
        let session_id = snapshot.session_id.unwrap();
        let plugin_id = PluginId::new("ext.demo");
        let render = ExtensionEvent::RenderTree {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: FrameId(81),
            view: snapshot.active_view.unwrap(),
        };
        brain.handle_extension_event(render.clone());
        assert_eq!(brain.workers.extensions.guest_to_core.len(), 1);
        assert!(matches!(commands.try_recv(), Ok(HostCmd::Invoke { .. })));
        let Some(ViewNode::List {
            frame_id, view_gen, ..
        }) = brain.state.snapshot().active_view
        else {
            panic!("expected guest list");
        };
        brain.handle_intent(UiIntent::SelectIndex {
            session_id,
            frame_id,
            view_gen,
            index: 1,
        });
        assert!(
            matches!(commands.try_recv(), Ok(HostCmd::Selection(pid, UiIntent::SelectIndex {
            session_id: sid, frame_id: FrameId(81), index: 1, ..
        })) if pid == plugin_id && session_id == sid)
        );
        brain.handle_extension_event(ExtensionEvent::PopView {
            plugin_id,
            session_id,
        });
        assert!(brain.workers.extensions.guest_to_core.is_empty());
        assert!(brain.workers.extensions.core_to_guest.is_empty());
        brain.handle_extension_event(render);
        assert!(brain.state.active_root_query().is_some());
        assert!(matches!(
            brain.run_command("ext.demo:hello", None),
            IpcResponse::Ok { .. }
        ));
        let snapshot = brain.state.snapshot();
        let session_id = snapshot.session_id.unwrap();
        let plugin_id = PluginId::new("ext.demo");
        let view = snapshot.active_view.unwrap();
        brain.handle_extension_event(ExtensionEvent::RenderTree {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: FrameId(82),
            view: view.clone(),
        });
        brain.handle_extension_event(ExtensionEvent::PushView {
            plugin_id: plugin_id.clone(),
            session_id,
            frame_id: FrameId(83),
            view,
        });
        assert_eq!(brain.workers.extensions.guest_to_core.len(), 2);
        brain.handle_extension_event(ExtensionEvent::Exited {
            plugin_id,
            code: Some(0),
        });
        assert!(
            brain.state.active_root_query().is_some(),
            "dead worker left orphaned frames"
        );
    }

    #[test]
    fn bridge_requires_explicit_confirmation() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let mock = Arc::new(MockPlatformBackend::default());
        let (mut brain, updates) = make_brain(cfg, store.clone(), mock.clone());
        let bridge = DaemonHostBridge::new(mock, store, brain.sender.clone(), Default::default());
        let task = std::thread::spawn(move || {
            bridge.confirm_alert(ConfirmAlertRequest {
                title: "Proceed?".into(),
                message: None,
                primary_action: None,
                dismiss_action: None,
                destructive: true,
            })
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        let snapshot = brain.state.snapshot();
        let session_id = snapshot.session_id.unwrap();
        let confirm_gen = snapshot.confirmation.unwrap().confirm_gen;
        brain.handle_intent(UiIntent::ConfirmationToggleFocus {
            session_id,
            confirm_gen,
        });
        brain.boot_instant -= Duration::from_secs(1);
        brain.handle_intent(UiIntent::ConfirmationConfirm {
            session_id,
            confirm_gen,
        });
        assert!(task.join().unwrap().unwrap());
        let bridge = DaemonHostBridge::new(
            brain.backend.clone(),
            brain.store.clone(),
            brain.sender.clone(),
            Default::default(),
        );
        let task = std::thread::spawn(move || {
            bridge.confirm_alert(ConfirmAlertRequest {
                title: "Cancel me".into(),
                message: None,
                primary_action: None,
                dismiss_action: None,
                destructive: false,
            })
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        let confirm_gen = brain.state.snapshot().confirmation.unwrap().confirm_gen;
        brain.handle_intent(UiIntent::ConfirmationCancel {
            session_id,
            confirm_gen,
        });
        assert!(!task.join().unwrap().unwrap());
    }

    #[test]
    fn revoke_survives_invalid_unrelated_config() {
        let root = TempDir::new().unwrap();
        write_sample_extension(root.path(), "ext.demo", "Demo", true);
        let snippets = root.path().join("snippets.toml");
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.extensions.directories = vec![root.path().display().to_string()];
        cfg.snippets.file = snippets.display().to_string();
        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let (mut brain, _) = make_brain(cfg, store, Arc::default());
        let pid = PluginId::new("ext.demo");
        let grant = IpcRequest::PluginGrant {
            plugin_id: pid.0.clone(),
        };
        assert!(matches!(
            brain.handle_ipc(grant, None, OsProfile::LinuxX11),
            IpcResponse::Ok { .. }
        ));
        assert!(brain.state.plugins().is_active(&pid));
        let old = brain.sender.reload_ticket();
        fs::write(snippets, "[invalid").unwrap();
        brain.handle_ipc(
            IpcRequest::PluginRevoke {
                plugin_id: pid.0.clone(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(!brain.state.plugins().is_active(&pid));
        assert!(
            !brain
                .state
                .catalog_entries()
                .any(|entry| entry.plugin_id == pid)
        );
        assert!(old != brain.sender.reload_ticket());
    }

    #[test]
    fn discovery_grant_revoke_and_lock_termination() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.demo", "DemoExt", true);

        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.scripts.directories = Vec::new();
        cfg.extensions.directories = vec![tmp.path().display().to_string()];

        let db_path = tmp.path().join("store.db");
        let store = Arc::new(Mutex::new(Some(Store::open(&db_path).unwrap())));
        let mock = Arc::new(MockPlatformBackend::default());

        let (mut brain, _updates) = make_brain(cfg, store.clone(), mock);
        let ext_id = PluginId::new("ext.demo");

        // Discovered, registered, but unauthorized until explicitly granted (I11).
        assert!(brain.workers.extensions.get(&ext_id).is_some());
        assert!(!brain.state.plugins().is_active(&ext_id));
        assert!(!brain.state.catalog_entries().any(|e| e.plugin_id == ext_id));

        // Grant via IPC: persists cap hash and activates root catalog entry.
        let resp = brain.handle_ipc(
            IpcRequest::PluginGrant {
                plugin_id: "ext.demo".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        assert!(brain.state.plugins().is_active(&ext_id));
        assert!(
            brain
                .state
                .catalog_entries()
                .any(|e| e.stable_key.as_str() == "ext.demo:hello")
        );

        // Revoke via IPC: removes grant and removes entry immediately.
        let resp = brain.handle_ipc(
            IpcRequest::PluginRevoke {
                plugin_id: "ext.demo".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        assert!(!brain.state.plugins().is_active(&ext_id));
        assert!(!brain.state.catalog_entries().any(|e| e.plugin_id == ext_id));

        // Trigger TerminateAllExternalPlugins via lock and verify termination hook fires.
        let before = brain.workers.extensions.terminate_all_count();
        brain.apply_effects(vec![CoreEffect::TerminateAllExternalPlugins]);
        assert_eq!(brain.workers.extensions.terminate_all_count(), before + 1);
    }

    #[test]
    fn deeplink_search_command_extension_oauth_and_confetti() {
        let tmp = TempDir::new().unwrap();
        write_sample_extension(tmp.path(), "ext.gh", "GitHub", false);

        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.scripts.directories = Vec::new();
        cfg.extensions.directories = vec![tmp.path().display().to_string()];

        let store = Arc::new(Mutex::new(Some(Store::memory().unwrap())));
        let mock = Arc::new(MockPlatformBackend::default());
        let (mut brain, _updates) = make_brain(cfg, store, mock);

        let unknown = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "aerocast://extensions/ext.gh/undeclared".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(unknown, IpcResponse::Error { .. }));
        assert!(brain.state.snapshot().confirmation.is_none());

        // 1. OpenSearch deeplink opens launcher with query applied
        let sid = brain.state.snapshot().session_id.unwrap();
        let pid = PluginId::new("ext.gh");
        let view = brain.state.snapshot().active_view.unwrap();
        brain
            .state
            .push_extension_view(PluginId::new("ext.other"), view)
            .unwrap();
        brain.handle_extension_event(ExtensionEvent::PopView {
            plugin_id: pid,
            session_id: sid,
        });
        assert!(brain.state.active_root_query().is_none(), "foreign pop");
        let resp = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "aerocast://search?q=2%2B2".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        assert_eq!(brain.state.active_root_query().unwrap().1, "2+2");

        // 2. RunCommand deeplink opens fail-closed confirmation dialog
        let resp = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "aerocast://run/builtin.quicklinks:web-search?q=rust".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        let confirm = brain
            .state
            .snapshot()
            .confirmation
            .expect("confirmation dialog must open");
        assert_eq!(confirm.focus, cast_protocol::ConfirmFocus::Cancel);
        let sid = brain.state.snapshot().session_id.unwrap();
        brain.handle_intent(UiIntent::ConfirmationCancel {
            session_id: sid,
            confirm_gen: confirm.confirm_gen,
        });

        // 3. Raycast ExtensionCommand deeplink opens confirmation for active ext.gh
        let resp = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "raycast://extensions/raycast/gh/hello?arguments=%7B%22repo%22%3A%22aerocast%22%7D&fallbackText=hi".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        assert!(brain.state.snapshot().confirmation.is_some());

        // 4. OAuthCallback deeplink routes code + state to pending listener
        let rx = brain
            .workers
            .extensions
            .register_oauth_state("state42".into());
        let resp = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "aerocast://oauth/callback?state=state42&code=secret_code".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        let received = rx.blocking_recv().expect("callback URL delivered");
        assert!(received.contains("code=secret_code"));
        assert!(received.contains("state=state42"));

        // Unknown OAuth state is rejected
        let bad = brain.handle_ipc(
            IpcRequest::OpenDeeplink {
                url: "aerocast://oauth/callback?state=unknown&code=abc".into(),
            },
            None,
            OsProfile::LinuxX11,
        );
        assert!(matches!(bad, IpcResponse::Error { .. }));

        // 5. TriggerConfetti effect publishes BrainToUi::Confetti
        let rev_before = brain.mailbox.read_latest().0;
        brain.apply_effects(vec![CoreEffect::TriggerConfetti]);
        assert!(brain.mailbox.read_latest().0 > rev_before);
        // Triggering confetti via system_command also sets HUD
        brain.system_command(cast_plugins_builtin::system::Command::Perform(
            cast_platform::system::SystemAction::Confetti,
        ));
        assert_eq!(
            brain
                .state
                .snapshot()
                .hud
                .as_ref()
                .map(|h| h.message.as_str()),
            Some("Confetti!")
        );

        // 6. Extension RenderTree + PopView events update LauncherState cleanly
        let sid = brain.state.snapshot().session_id.unwrap();
        let confirm = brain.state.snapshot().confirmation.unwrap();
        let (cmd_tx, mut commands) = tokio_mpsc::unbounded_channel();
        brain.workers.extensions.supervisor = Some(RunningSupervisor { cmd_tx });
        brain.handle_intent(UiIntent::ConfirmationToggleFocus {
            session_id: sid,
            confirm_gen: confirm.confirm_gen,
        });
        brain.boot_instant -= Duration::from_secs(1);
        brain.handle_intent(UiIntent::ConfirmationConfirm {
            session_id: sid,
            confirm_gen: confirm.confirm_gen,
        });
        assert!(matches!(commands.try_recv(), Ok(HostCmd::Invoke {
            session_id, arguments, fallback_text: Some(text), ..
        }) if session_id == sid && arguments["repo"] == "aerocast" && text == "hi"));
        brain.handle_extension_event(ExtensionEvent::RenderTree {
            plugin_id: PluginId::new("ext.gh"),
            session_id: sid,
            frame_id: FrameId(1),
            view: ViewNode::Detail {
                frame_id: FrameId(1),
                view_gen: cast_protocol::ViewGen(1),
                title: "GH".into(),
                markdown: "Hello extension".into(),
                metadata: vec![],
                is_loading: false,
                actions: vec![],
            },
        });
        assert!(matches!(
            brain.state.snapshot().active_view,
            Some(ViewNode::Detail { ref markdown, .. }) if markdown == "Hello extension"
        ));
        brain.handle_extension_event(ExtensionEvent::PopView {
            plugin_id: PluginId::new("ext.gh"),
            session_id: sid,
        });
        assert!(matches!(
            brain.state.snapshot().active_view,
            Some(ViewNode::List { .. })
        ));
    }
}
