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
use cast_ext_host::{
    AppInfo, ConfirmAlertRequest, DiscoveredExtension, ExtensionEvent, ExtensionHost,
    ExtensionHostConfig, HostBridge, LaunchCommandRequest, discover_extensions,
};
use cast_platform::{ClipboardTextPolicy, OsProfile, PlatformBackend};
use cast_plugin_api::{CapabilitySet, CatalogEntry, PluginId, PluginManifest};
use cast_protocol::{
    ActionId, ActionNode, FrameId, IconSpec, ItemId, QueryGen, SessionId, StableCommandKey,
    ToastStyle,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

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
            actions: vec![ActionNode {
                id: ActionId("run".into()),
                title: format!("Run {}", cmd.title),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        });
    }

    entries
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
    if out.is_empty() {
        "EX".into()
    } else {
        out
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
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
        .unwrap_or_else(std::env::temp_dir)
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

/// Daemon-side `HostBridge` connecting sandboxed out-of-process extensions to OS primitives,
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
        let guard = self.store.lock().unwrap();
        let Some(db) = guard.as_ref() else {
            return Err("storage unavailable".into());
        };
        db.ext_storage_get(plugin_id.as_str(), key)
            .map_err(|e| e.to_string())
    }

    fn storage_set(
        &self,
        plugin_id: &PluginId,
        key: &str,
        value: &str,
        is_secret: bool,
    ) -> Result<(), String> {
        if is_secret {
            let _ = self.check_unlocked()?;
        }
        let guard = self.store.lock().unwrap();
        let Some(db) = guard.as_ref() else {
            return Err("storage unavailable".into());
        };
        db.ext_storage_set(plugin_id.as_str(), key, value, is_secret, wall_epoch_secs())
            .map_err(|e| e.to_string())
    }

    fn storage_remove(&self, plugin_id: &PluginId, key: &str) -> Result<(), String> {
        let guard = self.store.lock().unwrap();
        let Some(db) = guard.as_ref() else {
            return Err("storage unavailable".into());
        };
        db.ext_storage_remove(plugin_id.as_str(), key)
            .map_err(|e| e.to_string())
    }

    fn storage_clear(&self, plugin_id: &PluginId) -> Result<(), String> {
        let guard = self.store.lock().unwrap();
        let Some(db) = guard.as_ref() else {
            return Err("storage unavailable".into());
        };
        db.ext_storage_clear(plugin_id.as_str(), false)
            .map_err(|e| e.to_string())
    }

    fn storage_all(&self, plugin_id: &PluginId) -> Result<BTreeMap<String, String>, String> {
        let guard = self.store.lock().unwrap();
        let Some(db) = guard.as_ref() else {
            return Err("storage unavailable".into());
        };
        let mut items = db
            .ext_storage_all(plugin_id.as_str(), false)
            .map_err(|e| e.to_string())?;
        items.retain(|k, _| !k.starts_with("__oauth__:"));
        Ok(items)
    }

    fn open_target(&self, target: &str, application: Option<&str>) -> Result<(), String> {
        let _ = self.check_unlocked()?;
        let effective = if application == Some("__reveal__") {
            let path = Path::new(target);
            if path.is_dir() {
                target.to_string()
            } else {
                path.parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| target.to_string())
            }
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
        let apps = self.backend.discover_apps().map_err(|e| e.to_string())?;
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
        let _ = self.check_unlocked()?;
        let target_plugin = match req.target_extension {
            Some(ref ext) if ext.contains('.') => ext.clone(),
            Some(ref ext) => format!("ext.{ext}"),
            None => req.plugin_id.as_str().to_string(),
        };
        let stable_key = format!("{target_plugin}:{}", req.command_name);
        let origin = self.backend.frontmost_app();
        self.sender
            .tx
            .try_send(Box::new(move |brain| {
                let _ = brain.run_command(&stable_key, origin);
            }))
            .map_err(|_| "brain command queue full".to_string())
    }

    fn confirm_alert(&self, req: ConfirmAlertRequest) -> Result<bool, String> {
        // Fail-closed safe default: never auto-approve confirmation alerts without explicit UI consent.
        tracing::info!(
            title = %req.title,
            destructive = req.destructive,
            "extension confirm_alert defaulted fail-closed to false"
        );
        Ok(false)
    }
}

enum HostCmd {
    Invoke {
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
        preferences: BTreeMap<String, String>,
        granted_capabilities: CapabilitySet,
    ) -> Result<(), String> {
        let Some(ext) = self.discovered.get(plugin_id).cloned() else {
            return Err(format!("Extension '{}' is not discovered", plugin_id.as_str()));
        };
        self.update_policy(config);
        let cmd_tx = self.ensure_supervisor(backend, config);
        cmd_tx
            .send(HostCmd::Invoke {
                ext,
                session_id,
                command_id,
                arguments,
                fallback_text,
                launch_context,
                preferences,
                granted_capabilities,
            })
            .map_err(|_| "Extension host supervisor unavailable".to_string())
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
        let (sid, guest_fid) = self
            .core_to_guest
            .get(&(plugin_id.clone(), core_frame_id))
            .copied()
            .unwrap_or((session_id, core_frame_id));
        let _ = sup.cmd_tx.send(HostCmd::QueryChanged {
            plugin_id: plugin_id.clone(),
            session_id: sid,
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
        let (sid, guest_fid) = self
            .core_to_guest
            .get(&(plugin_id.clone(), core_frame_id))
            .copied()
            .unwrap_or((session_id, core_frame_id));
        let _ = sup.cmd_tx.send(HostCmd::FilterChanged {
            plugin_id: plugin_id.clone(),
            session_id: sid,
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
        let (sid, guest_fid) = self
            .core_to_guest
            .get(&(plugin_id.clone(), core_frame_id))
            .copied()
            .unwrap_or((session_id, core_frame_id));
        let _ = sup.cmd_tx.send(HostCmd::ExecuteAction {
            plugin_id: plugin_id.clone(),
            session_id: sid,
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
        let (sid, guest_fid) = self
            .core_to_guest
            .get(&(plugin_id.clone(), core_frame_id))
            .copied()
            .unwrap_or((session_id, core_frame_id));
        let _ = sup.cmd_tx.send(HostCmd::SubmitForm {
            plugin_id: plugin_id.clone(),
            session_id: sid,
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
        let mapped = self
            .core_to_guest
            .remove(&(plugin_id.clone(), core_frame_id));
        if let Some((_, guest_fid)) = mapped {
            self.guest_to_core
                .remove(&(plugin_id.clone(), guest_fid));
        }
        let Some(sup) = &self.supervisor else { return };
        let (sid, guest_fid) = mapped.unwrap_or((session_id, core_frame_id));
        let _ = sup.cmd_tx.send(HostCmd::PopView {
            plugin_id: plugin_id.clone(),
            session_id: sid,
            frame_id: guest_fid,
        });
    }

    pub(crate) fn terminate(&mut self, plugin_id: &PluginId) {
        self.clear_frames_for(plugin_id);
        if let Some(sup) = &self.supervisor {
            let _ = sup.cmd_tx.send(HostCmd::Terminate(plugin_id.clone()));
        }
    }

    pub(crate) fn terminate_all(&mut self) {
        #[cfg(test)]
        {
            self.terminate_all_count += 1;
        }
        self.guest_to_core.clear();
        self.core_to_guest.clear();
        self.pending_oauth.lock().unwrap().clear();
        if let Some(sup) = &self.supervisor {
            let (ack_tx, ack_rx) = sync_channel(1);
            if sup.cmd_tx.send(HostCmd::TerminateAll(ack_tx)).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_millis(250));
            }
        }
    }

    fn clear_frames_for(&mut self, plugin_id: &PluginId) {
        self.guest_to_core.retain(|(pid, _), _| pid != plugin_id);
        self.core_to_guest.retain(|(pid, _), _| pid != plugin_id);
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

        let mut host_cfg =
            ExtensionHostConfig::new(runtime_cache_dir(), extension_support_base_dir());
        host_cfg.node_path = config.extensions.node_path.as_deref().map(expand_tilde);
        host_cfg.appearance = if config.general.theme.eq_ignore_ascii_case("light") {
            "light".into()
        } else {
            "dark".into()
        };
        host_cfg.max_idle = Duration::from_secs(config.plugins_runtime.idle_reap_secs.max(10));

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
                                HostCmd::Invoke {
                                    ext,
                                    session_id,
                                    command_id,
                                    arguments,
                                    fallback_text,
                                    launch_context,
                                    preferences,
                                    granted_capabilities,
                                } => {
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
                                            if !brain.state.is_locked() {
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
    pub(crate) fn handle_extension_event(&mut self, event: ExtensionEvent) {
        if self.state.is_locked() {
            return;
        }
        let current_session = self.state.snapshot().session_id;
        match event {
            ExtensionEvent::RenderTree {
                plugin_id,
                session_id,
                frame_id: guest_fid,
                view,
            } => {
                if !self.state.plugins().is_active(&plugin_id) || current_session != Some(session_id)
                {
                    return;
                }
                let existing = self
                    .workers
                    .extensions
                    .guest_to_core
                    .get(&(plugin_id.clone(), guest_fid))
                    .copied();
                let updated = existing
                    .is_some_and(|core_fid| self.state.update_extension_view(&plugin_id, core_fid, view.clone()));
                if !updated
                    && let Some(core_fid) = self.state.push_extension_view(plugin_id.clone(), view)
                {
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
                if !self.state.plugins().is_active(&plugin_id) || current_session != Some(session_id)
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
            ExtensionEvent::PopView {
                plugin_id,
                session_id,
            } => {
                if !self.state.plugins().is_active(&plugin_id) || current_session != Some(session_id)
                {
                    return;
                }
                if self.state.pop_view() {
                    self.publish_snapshot();
                }
            }
            ExtensionEvent::PopToRoot {
                plugin_id,
                session_id,
                clear_search_bar,
            } => {
                if !self.state.plugins().is_active(&plugin_id) || current_session != Some(session_id)
                {
                    return;
                }
                self.workers.extensions.clear_frames_for(&plugin_id);
                self.state.pop_to_root(clear_search_bar);
                self.publish_snapshot();
            }
            ExtensionEvent::CloseMainWindow {
                plugin_id,
                session_id,
                clear_root_search,
            } => {
                if !self.state.plugins().is_active(&plugin_id) || current_session != Some(session_id)
                {
                    return;
                }
                self.workers.extensions.clear_frames_for(&plugin_id);
                if clear_root_search {
                    self.state.pop_to_root(true);
                }
                self.state.hide(false, self.now_monotonic());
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
                tracing::debug!(plugin = %plugin_id.as_str(), "extension command completed");
            }
            ExtensionEvent::Error { plugin_id, message } => {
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
        assert!(
            !brain
                .state
                .catalog_entries()
                .any(|e| e.plugin_id == ext_id)
        );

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
        assert!(
            !brain
                .state
                .catalog_entries()
                .any(|e| e.plugin_id == ext_id)
        );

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

        // 1. OpenSearch deeplink opens launcher with query applied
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
        let rx = brain.workers.extensions.register_oauth_state("state42".into());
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
            brain.state.snapshot().hud.as_ref().map(|h| h.message.as_str()),
            Some("Confetti!")
        );

        // 6. Extension RenderTree + PopView events update LauncherState cleanly
        let sid = brain.state.snapshot().session_id.unwrap();
        let confirm = brain.state.snapshot().confirmation.unwrap();
        brain.handle_intent(UiIntent::ConfirmationCancel {
            session_id: sid,
            confirm_gen: confirm.confirm_gen,
        });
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
