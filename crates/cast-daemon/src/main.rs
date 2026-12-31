#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

//! AeroCast Resident Daemon (`aerocast-daemon`):
//! - Loads `~/.aerocast.toml` with 5-profile layering
//! - Opens SQLite `store.db` (`frecency` + `ext_grants`)
//! - Registers Tier-0 Built-In Plugins (`cast-plugins-builtin`) & indexes static external plugin manifests
//! - Serves hardened local IPC (`cast-ipc`) for `< 5 ms` CLI control
//! - On macOS: configures `NSApplicationActivationPolicy::Accessory`, registers Carbon global hotkey,
//!   and hosts the native GPUI overlay on the main thread connected to the Brain via `UiMailbox`.
//! - On Linux (Wayland / Bazzite KDE & GNOME / X11): uses `LinuxBackend` (XDG + Flatpak + Distrobox
//!   `.desktop` discovery, zero-shell launcher, `xdg-open`, `wl-copy`/GPUI UI-assisted clipboard)
//!   and hosts the GPUI overlay (`LayerShell` with automatic `xdg_toplevel` fallback).
//! - On Windows: reuses the resident launcher in the current desktop session.

#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "macos")]
#[path = "mac_desktop.rs"]
mod desktop;
#[cfg(windows)]
#[path = "windows_desktop.rs"]
mod desktop;
mod app_watch;
mod expander;
mod extension_watch;
mod extensions;
#[cfg(test)]
mod file_search_tests;
mod hotkeys;
#[cfg(any(windows, test))]
mod instance;
mod workers;
use workers::{BrainSender, Workers};

use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, FrecencyRecord, LauncherState};
use cast_ipc::default_socket_path;
#[cfg(unix)]
use cast_ipc::server::serve_unix as serve_ipc;
#[cfg(windows)]
use cast_ipc::server::serve_windows as serve_ipc;
use cast_platform::{OsProfile, PlatformBackend, SimInstant, SimWallTime};
use cast_plugin_api::{BuiltinPlugin, PluginActionOutcome, PluginId, PluginManifest};
use cast_plugins_builtin::{SnippetsPlugin, builtins_with_snippets};
use cast_protocol::{BrainToUi, IpcRequest, IpcResponse, ToastStyle, UiIntent};
use cast_storage::Store;
use cast_ui::{OverlayOptions, UiMailbox, run_overlay_app_with_options};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Providers = HashMap<PluginId, Arc<dyn BuiltinPlugin>>;
type Database = Arc<Mutex<Option<Store>>>;

struct BrainHost {
    backend: Arc<dyn PlatformBackend>,
    boot_instant: Instant,
    state: LauncherState,
    plugins: Providers,
    store: Database,
    mailbox: UiMailbox,
    workers: Workers,
    sender: BrainSender,
}

fn error(code: &str, message: &str) -> IpcResponse {
    IpcResponse::Error {
        code: code.into(),
        message: message.into(),
    }
}

impl BrainHost {
    fn sync_theme_preview(&self) {
        let config = self.state.config();
        let themes_active = self
            .state
            .plugins()
            .is_active(&PluginId::new("builtin.themes"));
        let base_prefs = config
            .plugin_overrides
            .get("builtin.themes")
            .filter(|_| themes_active)
            .map(|p| &p.preferences);
        if themes_active
            && let Some((field, value)) = self.state.active_theme_preview()
        {
            let (theme, prefs) =
                cast_plugins_builtin::preview_theme(&config.general.theme, base_prefs, field, value);
            self.mailbox.set_theme(&theme, Some(&prefs));
        } else {
            self.mailbox.set_theme(&config.general.theme, base_prefs);
        }
    }

    fn apply_theme(&self) {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        desktop::apply(self);
        let config = self.state.config();
        self.mailbox
            .set_navigation(config.general.navigation_mode, config.general.page_navigation);
        self.sync_theme_preview();
        self.mailbox.set_keyboard_preferences(&config.general);
    }

    fn now_monotonic(&self) -> SimInstant {
        SimInstant::from_millis(self.boot_instant.elapsed().as_millis() as u64)
    }

    fn now_wall(&self) -> SimWallTime {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        SimWallTime::from_epoch_secs(secs)
    }

    fn publish_snapshot(&mut self) {
        self.sync_extension_frames();
        self.sync_search();
        self.sync_theme_preview();
        let changed = self.workers.sync_ticket(self.state.active_action_ticket());
        if changed {
            self.state.clear_inline_results();
        }
        self.sync_clipboard_image();
        let mut snapshot = self.state.snapshot();
        self.script_snapshot(&mut snapshot);
        self.mailbox.publish(BrainToUi::Snapshot(snapshot));
        // Local results are actionable immediately. An inline completion
        // republishes the same ticket, so it cannot schedule itself again.
        if changed {
            self.evaluate_inline_providers();
        }
    }

    fn evaluate_inline_providers(&mut self) {
        fn calculator(id: &PluginId) -> bool {
            matches!(
                id.as_str(),
                "builtin.calc" | "builtin.math" | "builtin.calc-history"
            )
        }

        let Some((ticket, query)) = self.state.active_root_query() else {
            return;
        };
        if query.trim().is_empty() || self.state.is_scoped_root_query() {
            return;
        }
        let wall = self.now_wall();
        let show_calculator = self.state.config().search.show_calculator;
        let providers: Vec<_> = self
            .state
            .plugins()
            .iter()
            .filter_map(|p| {
                let id = &p.manifest.id;
                let cmd = p
                    .manifest
                    .commands
                    .iter()
                    .find(|cmd| cmd.mode == cast_plugin_api::CommandMode::InlineProvider)?;
                let plugin = self.plugins.get(id)?;
                // Both providers consult the OS lock state before reading
                // session data. Only dispatch plausible intents to them.
                let relevant = match id.as_str() {
                    "builtin.dictionary" => query
                        .trim()
                        .split_once(char::is_whitespace)
                        .is_some_and(|(verb, word)| {
                            word.trim().len() >= 2
                                && cmd.keywords.iter().any(|k| k.eq_ignore_ascii_case(verb))
                        }),
                    "builtin.calc-history" => query
                        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
                        .any(|token| token.eq_ignore_ascii_case("ans")),
                    _ => true,
                };
                (relevant
                    && (!calculator(id) || show_calculator)
                    && self.state.plugins().is_active(id))
                    .then(|| (id.clone(), plugin.clone()))
            })
            .collect();
        if providers.is_empty() {
            return;
        }
        let query = zeroize::Zeroizing::new(query.to_owned());
        let format_numbers = self
            .state
            .plugins()
            .is_active(&PluginId::new("builtin.numbers"));
        self.inline_with_budget(
            move |stop| {
                let mut results = Vec::new();
                for (id, plugin) in providers {
                    if stop() {
                        return None;
                    }
                    if let Some(answer) = plugin.inline_query(&query, wall) {
                        results.push((id, answer));
                    }
                }
                (!results.is_empty()).then_some(results)
            },
            move |brain, mut results| {
                let config = brain.state.config();
                for (id, answer) in &mut results {
                    if calculator(id) {
                        cast_plugins_builtin::style_calculation(config, answer);
                        if format_numbers {
                            cast_plugins_builtin::format_answer(config, answer);
                        }
                    }
                }
                let answers = results.into_iter().map(|(id, r)| (id, Some(r)));
                if brain.state.set_inline_results(ticket, answers) {
                    brain.publish_snapshot();
                }
            },
        );
    }

    fn handle_intent(&mut self, intent: UiIntent) {
        // Repeated Return must not cancel an in-flight POST and start another.
        if self.workers.repeats_submit(&intent) {
            return;
        }
        self.workers.revoke_activation();
        if self.script_modal() && !matches!(intent, UiIntent::BlurHide) {
            return;
        }
        let now = self.now_monotonic();
        let wall = self.now_wall();
        let previous = self.state.active_root_query().map(|(t, _)| t);
        // Only a single typed character in root search can trigger expansion. Programmatic
        // queries (including deep links) must never read or replace the clipboard.
        let typed = match &intent {
            UiIntent::EditQuery { panel: false, insert: Some(text), .. } => Some(text.as_str()),
            UiIntent::ReplaceQuery { panel_revision: None, typed: true, expected, query, .. } =>
                query.strip_prefix(expected),
            _ => None,
        };
        let expand = typed.is_some_and(|text| text.chars().count() == 1
            && (text == " " || self.state.config().snippets.expand_trigger == "immediate"));
        let effects = self.state.handle_intent(intent, now, wall);
        if expand
            && let Some((ticket, query)) = self.state.active_root_query()
            && Some(ticket) != previous
            && self
                .state
                .plugins()
                .is_active(&PluginId::new("builtin.snippets"))
            && let Some(body) = self.workers.expander.launcher_match(
                query,
                self.state.snippet_origin(),
                &self.state.config().snippets,
            )
        {
            // An expansion consumes this edit instead of invoking providers.
            self.workers.sync_ticket(Some(ticket));
            self.expand_keyword(body);
        }
        self.apply_effects(effects);
        self.publish_snapshot();
    }

    fn handle_ipc(
        &mut self,
        req: IpcRequest,
        origin: Option<cast_platform::FrontmostApp>,
        profile: OsProfile,
    ) -> IpcResponse {
        if self.state.is_locked() && !matches!(req, IpcRequest::Status | IpcRequest::PluginList) {
            return error("locked", "Session locked");
        }
        let now = self.now_monotonic();
        let wall = self.now_wall();
        if matches!(
            req,
            IpcRequest::Hide | IpcRequest::Toggle | IpcRequest::OpenDeeplink { .. }
        ) {
            self.workers.revoke_activation();
        }
        match req {
            IpcRequest::Toggle => {
                let visible = self.state.toggle(origin, now, wall);
                self.publish_snapshot();
                IpcResponse::Ok {
                    message: Some(if visible { "shown" } else { "hidden" }.into()),
                    data: None,
                }
            }
            IpcRequest::Show => {
                if !self.state.show(origin, now, wall) {
                    return error("hidden", "Show suppressed");
                }
                self.publish_snapshot();
                IpcResponse::Ok {
                    message: Some("shown".into()),
                    data: None,
                }
            }
            IpcRequest::Hide => {
                self.state.hide(false, now);
                self.publish_snapshot();
                IpcResponse::Ok {
                    message: Some("hidden".into()),
                    data: None,
                }
            }
            IpcRequest::Status => IpcResponse::Ok {
                message: None,
                data: Some(serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "profile": format!("{:?}", profile),
                    "visible": self.state.is_visible(),
                    "session_locked": self.state.is_locked(),
                    "plugins_loaded": self.plugins.len(),
                    "desktop": desktop_status(),
                    "socket": default_socket_path().display().to_string(),
                })),
            },
            IpcRequest::PluginList => {
                let list: Vec<_> = self
                    .state
                    .plugins()
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.manifest.id.as_str(),
                            "name": p.manifest.name,
                            "runtime": p.manifest.runtime,
                            "enabled": p.enabled,
                            "active": self.state.plugins().is_active(&p.manifest.id),
                            "authorized": p.is_authorized(),
                            "password_preferences": if self.state.is_locked() || p.manifest.id.is_builtin() {
                                Vec::new()
                            } else {
                                p.manifest.password_preference_names()
                            },
                        })
                    })
                    .collect();
                IpcResponse::Ok {
                    message: None,
                    data: Some(serde_json::json!(list)),
                }
            }
            IpcRequest::ReloadConfig | IpcRequest::Doctor => unreachable!("handled outside brain"),
            IpcRequest::PluginGrant { plugin_id } => {
                let pid = PluginId::new(&plugin_id);
                if pid.is_builtin() {
                    return error("invalid_plugin", "Built-in plugins do not require grants");
                }
                let discovered = self.workers.extensions.get(&pid).cloned().or_else(|| {
                    extensions::discover_for_config(self.state.config(), profile)
                        .into_iter()
                        .find(|ext| ext.manifest.id == pid)
                });
                let Some(ext) = discovered else {
                    return error("not_found", &format!("Extension '{plugin_id}' not found"));
                };
                let cap_hash = ext.manifest.capabilities.canonical_hash();
                let saved = self
                    .store
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|db| db.upsert_ext_grant(&plugin_id, &cap_hash, wall.epoch_secs()));
                match saved {
                    Some(Ok(())) => {}
                    Some(Err(e)) => return error("storage_error", &e.to_string()),
                    None => return error("storage_unavailable", "Store unavailable"),
                }
                if let Err(msg) = self.reload_catalog_inline() {
                    return error("reload_failed", &msg);
                }
                IpcResponse::Ok {
                    message: Some(format!("granted {plugin_id}")),
                    data: None,
                }
            }
            IpcRequest::PluginRevoke { plugin_id } => {
                let pid = PluginId::new(&plugin_id);
                if pid.is_builtin() {
                    return error("invalid_plugin", "Built-in plugins cannot be revoked");
                }
                let revoked = self
                    .store
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|db| db.revoke_ext_grant(&plugin_id));
                match revoked {
                    Some(Ok(())) => {}
                    Some(Err(e)) => return error("storage_error", &e.to_string()),
                    None => return error("storage_unavailable", "Store unavailable"),
                }
                self.workers.extensions.terminate(&pid);
                if let Err(msg) = self.reload_catalog_inline() {
                    self.workers.invalidate();
                    self.state.retire_extension(&pid, now, wall);
                    self.publish_snapshot();
                    return error(
                        "reload_failed",
                        &format!("Grant revoked; reload failed: {msg}"),
                    );
                }
                IpcResponse::Ok {
                    message: Some(format!("revoked {plugin_id}")),
                    data: None,
                }
            }
            IpcRequest::OpenDeeplink { url } => {
                let parsed = match cast_cli_args::parse_deeplink(&url) {
                    Ok(p) => p,
                    Err(err) => return error("invalid_deeplink", &err.to_string()),
                };
                match parsed {
                    cast_cli_args::ParsedDeeplink::OAuthCallback { state, code } => {
                        match self
                            .workers
                            .extensions
                            .complete_oauth_callback(&state, &code)
                        {
                            Ok(()) => {
                                self.state.show_hud("OAuth authorization received");
                                self.publish_snapshot();
                                IpcResponse::Ok {
                                    message: Some("oauth callback delivered".into()),
                                    data: None,
                                }
                            }
                            Err(msg) => error("oauth_failed", &msg),
                        }
                    }
                    cast_cli_args::ParsedDeeplink::OpenSearch { query } => {
                        self.reset_for_deeplink();
                        if !self.state.show(origin, now, wall) {
                            return error("hidden", "Show suppressed");
                        }
                        if let Some(q) = query
                            && let Some(session_id) = self.state.snapshot().session_id
                            && let Some(cast_protocol::ViewNode::List { frame_id, .. }) =
                                self.state.snapshot().active_view
                        {
                            self.handle_intent(UiIntent::QueryChanged {
                                session_id,
                                frame_id,
                                query: q,
                            });
                            return IpcResponse::Ok {
                                message: Some("search opened".into()),
                                data: None,
                            };
                        }
                        self.publish_snapshot();
                        IpcResponse::Ok {
                            message: Some("search opened".into()),
                            data: None,
                        }
                    }
                    cast_cli_args::ParsedDeeplink::RunCommand { stable_key, query } => {
                        let key = cast_protocol::StableCommandKey(stable_key.clone());
                        let Some(entry) = self
                            .state
                            .catalog_entries()
                            .find(|e| e.stable_key == key)
                            .cloned()
                        else {
                            return error(
                                "not_found",
                                &format!("Command '{stable_key}' not found"),
                            );
                        };
                        if !self.state.plugins().is_active(&entry.plugin_id) {
                            return error(
                                "unavailable",
                                &format!("Plugin '{}' is not active", entry.plugin_id.as_str()),
                            );
                        }
                        let Some(primary_action) = entry.actions.first() else {
                            return error("unavailable", "Command has no primary action");
                        };
                        let mut details = format!("Deeplink target: {stable_key}");
                        if let Some(value) = &query {
                            details.push_str(&format!("\nQuery: {value:?}"));
                        }
                        self.reset_for_deeplink();
                        if !self.state.show(origin, now, wall) {
                            return error("hidden", "Show suppressed");
                        }
                        let pending_effect = CoreEffect::ExecutePluginAction {
                            plugin_id: entry.plugin_id,
                            stable_key: key,
                            action_id: primary_action.id.clone(),
                            payload: entry.payload,
                            fallback_text: query,
                        };
                        self.state.request_confirmation(
                            format!("Run {}?", entry.title),
                            details,
                            "Run".into(),
                            primary_action.destructive,
                            pending_effect,
                            now,
                        );
                        self.publish_snapshot();
                        IpcResponse::Ok {
                            message: Some("confirmation opened".into()),
                            data: None,
                        }
                    }
                    cast_cli_args::ParsedDeeplink::ExtensionCommand {
                        plugin_id,
                        command_id,
                        arguments,
                        fallback_text,
                        launch_context,
                    } => {
                        let pid = PluginId::new(plugin_id.clone());
                        if !self.state.plugins().is_active(&pid) {
                            return error(
                                "unavailable",
                                &format!(
                                    "Extension '{plugin_id}' is not installed or not authorized"
                                ),
                            );
                        }
                        let key = cast_protocol::StableCommandKey::new(&plugin_id, &command_id);
                        let Some(destructive) = self
                            .state
                            .catalog_entries()
                            .find(|e| {
                                !pid.is_builtin() && e.plugin_id == pid && e.stable_key == key
                            })
                            .and_then(|e| e.actions.first())
                            .map(|a| a.destructive)
                        else {
                            return error("not_found", "Unknown extension command");
                        };
                        let mut details = format!("Extension: {plugin_id}\nCommand: {command_id}");
                        for (name, value) in &arguments {
                            details.push_str(&format!("\n{name:?}: {value:?}"));
                        }
                        if let Some(value) = &fallback_text {
                            details.push_str(&format!("\nFallback: {value:?}"));
                        }
                        let mut payload = arguments;
                        if let Some(ctx) = launch_context {
                            details.push_str(&format!("\nContext: {ctx:?}"));
                            payload.insert("__launch_context__".into(), ctx);
                        }
                        self.reset_for_deeplink();
                        if !self.state.show(origin, now, wall) {
                            return error("hidden", "Show suppressed");
                        }
                        let pending_effect = CoreEffect::ExecutePluginAction {
                            plugin_id: pid,
                            stable_key: key,
                            action_id: cast_protocol::ActionId("run".into()),
                            payload,
                            fallback_text,
                        };
                        self.state.request_confirmation(
                            "Run Extension Command?".into(),
                            details,
                            "Run".into(),
                            destructive,
                            pending_effect,
                            now,
                        );
                        self.publish_snapshot();
                        IpcResponse::Ok {
                            message: Some("confirmation opened".into()),
                            data: None,
                        }
                    }
                }
            }
            IpcRequest::RunCommand { stable_key, args } => {
                if !args.is_empty() {
                    return self.run_extension_args(&stable_key, args, origin);
                }
                self.run_command(&stable_key, origin)
            }
        }
    }
}

fn config_path() -> PathBuf {
    std::env::var_os("AEROCAST_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".aerocast.toml")
        })
}

fn load_config(profile: OsProfile) -> Result<AeroCastConfig, String> {
    let path = config_path();
    load_config_path(profile, &path)
}

fn load_config_path(profile: OsProfile, path: &std::path::Path) -> Result<AeroCastConfig, String> {
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(AeroCastConfig::default_for_profile(profile));
    }
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    AeroCastConfig::parse_for_profile(&raw, profile).map_err(|e| e.to_string())
}

#[test]
fn config_probe_errors_are_not_missing_config() {
    let impossible = PathBuf::from("x".repeat(8192));
    assert!(load_config_path(OsProfile::LinuxX11, &impossible).is_err());
}

fn store_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/io.aerocast/store.db")
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("aerocast/store.db")
    }
}

#[derive(Clone, Copy)]
enum CatalogLoad {
    Startup,
    Reload,
}

pub(crate) struct StagedCatalog {
    extension_files: Option<extension_watch::Snapshot>,
    favorites: Option<Vec<String>>,
    pub(crate) state: LauncherState,
    pub(crate) plugins: Providers,
    pub(crate) discovered: Vec<cast_ext_host::DiscoveredExtension>,
    pub(crate) auto_expand: Vec<(String, String)>,
}

fn stage(
    config: AeroCastConfig,
    backend: &Arc<dyn PlatformBackend>,
    store: &Database,
    mode: CatalogLoad,
) -> Result<StagedCatalog, String> {
    let discovered = extensions::discover_for_config(&config, backend.profile());
    let extension_files = config
        .extensions
        .auto_reload
        .then(|| extension_watch::snapshot(&discovered));
    let manifests: Vec<PluginManifest> =
        discovered.iter().map(|ext| ext.manifest.clone()).collect();
    let grants = store
        .lock()
        .unwrap()
        .as_ref()
        .map(Store::load_ext_grants)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let snippets = match mode {
        CatalogLoad::Startup => SnippetsPlugin::load(&config).unwrap_or_else(|error| {
            tracing::warn!("{error}");
            SnippetsPlugin::default()
        }),
        CatalogLoad::Reload => SnippetsPlugin::load(&config)?,
    };
    let auto_expand = snippets.auto_expand_entries();
    let (state, plugins) =
        index_catalog_with_snippets(config, backend, manifests, &grants, snippets)?;
    Ok(StagedCatalog {
        extension_files,
        favorites: store
            .lock()
            .unwrap()
            .as_ref()
            .map(Store::load_favorites)
            .transpose()
            .map_err(|e| e.to_string())?,
        state,
        plugins,
        discovered,
        auto_expand,
    })
}

#[cfg(test)]
fn index_catalog(
    config: AeroCastConfig,
    backend: &Arc<dyn PlatformBackend>,
    manifests: Vec<PluginManifest>,
    grants: &HashMap<String, [u8; 32]>,
    mode: CatalogLoad,
) -> Result<(LauncherState, Providers), String> {
    let snippets = match mode {
        CatalogLoad::Startup => SnippetsPlugin::load(&config).unwrap_or_else(|error| {
            tracing::warn!("{error}");
            SnippetsPlugin::default()
        }),
        CatalogLoad::Reload => SnippetsPlugin::load(&config)?,
    };
    index_catalog_with_snippets(config, backend, manifests, grants, snippets)
}

fn index_catalog_with_snippets(
    config: AeroCastConfig,
    backend: &Arc<dyn PlatformBackend>,
    mut manifests: Vec<PluginManifest>,
    grants: &HashMap<String, [u8; 32]>,
    snippets: SnippetsPlugin,
) -> Result<(LauncherState, Providers), String> {
    for manifest in &manifests {
        if let Some(overrides) = config.plugin_overrides.get(manifest.id.as_str())
            && let Some(name) = manifest
                .password_preference_names()
                .into_iter()
                .find(|name| overrides.preferences.contains_key(*name))
        {
            return Err(format!(
                "Remove plaintext password preference {name} for {} from config; use aerocast plugin set-password",
                manifest.id.as_str()
            ));
        }
    }
    let mut state = LauncherState::new(config.clone(), backend.capabilities());
    let mut plugins = Providers::new();
    let mut builtins = builtins_with_snippets(backend.clone(), config, snippets);
    builtins.push(Box::new(cast_plugins_builtin::connections::Connections(
        cast_connections::available().into_iter().map(|d| (d.id, d.title)).collect(),
    )));
    for plugin in builtins {
        let manifest = plugin.manifest();
        plugins.insert(manifest.id.clone(), plugin.into());
        manifests.push(manifest);
    }
    state.configure_plugins(manifests, grants)?;
    plugins.retain(|id, _| state.plugins().is_active(id));
    for (id, plugin) in &plugins {
        state.set_plugin_entries(id, plugin.root_items(), SimWallTime(0))?;
    }
    let active_external_manifests: Vec<PluginManifest> = state
        .plugins()
        .iter()
        .filter(|p| !p.manifest.id.is_builtin() && state.plugins().is_active(&p.manifest.id))
        .map(|p| p.manifest.clone())
        .collect();
    for manifest in active_external_manifests {
        let entries = extensions::catalog_entries_for_manifest(&manifest);
        state.set_plugin_entries(&manifest.id, entries, SimWallTime(0))?;
    }
    if let Some(settings) = plugins.get_mut(&PluginId::new("builtin.settings")) {
        let settings = Arc::get_mut(settings).expect("unpublished provider");
        for plugin in state.plugins().iter().filter(|p| !p.manifest.id.is_builtin()) {
            settings.register_extension_setting(
                &plugin.manifest,
                plugin.enabled,
                state.plugins().is_active(&plugin.manifest.id),
            );
        }
        settings.set_shortcut_targets(&mut state.root_catalog_entries().filter(|e| !e.actions.is_empty()));
    }
    if let Some(editor) = plugins.get_mut(&PluginId::new("builtin.shortcuts")) {
        Arc::get_mut(editor)
            .expect("unpublished provider")
            .set_shortcut_targets(
                &mut state
                    .catalog_entries()
                    .filter(|e| !e.actions.is_empty()),
            );
    }
    Ok((state, plugins))
}

#[test]
fn excluded_apps_are_absent_from_catalog_and_command_lookup() {
    let backend: Arc<dyn PlatformBackend> =
        Arc::new(cast_platform::MockPlatformBackend::with_apps(
            ["org.hidden", "org.visible"]
                .map(|id| cast_platform::InstalledApp {
                    app_id: id.into(),
                    name: id.into(),
                    path: format!("/apps/{id}").into(),
                    keywords: vec![],
                })
                .into(),
        ));
    let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
    cfg.search.excluded_apps = vec!["org.hidden".into()];
    let (state, _) =
        index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
    let keys: Vec<_> = state
        .catalog_entries()
        .filter(|e| e.plugin_id.as_str() == "builtin.apps")
        .map(|e| e.stable_key.as_str())
        .collect();
    assert_eq!(keys, ["builtin.apps:org.visible"]);
}

#[test]
fn staged_catalog_updates_quicklinks_and_removes_disabled_providers() {
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let make = |url: &str, enabled: bool| {
        let config = AeroCastConfig::parse_for_profile(
            &format!(
                r#"
            [scripts]
            directories = []
            [plugins."builtin.calc"]
            enabled = {enabled}
            [[quicklinks]]
            id = "site"
            name = "Site"
            url = "{url}"
        "#
            ),
            OsProfile::Macos,
        )
        .unwrap();
        index_catalog(
            config,
            &backend,
            vec![],
            &HashMap::new(),
            CatalogLoad::Reload,
        )
        .unwrap()
    };
    let (mut state, first) = make("https://old.example", true);
    let calc = PluginId::new("builtin.calc");
    let links = PluginId::new("builtin.quicklinks");
    assert!(first.contains_key(&calc));
    let (staged, next) = make("https://new.example", false);
    state.install_catalog(staged, SimInstant(1), SimWallTime(1));
    assert!(!state.plugins().is_active(&calc));
    assert!(!next.contains_key(&calc));
    assert_eq!(
        next[&links].root_items()[0].payload["url"],
        "https://new.example"
    );
    assert_eq!(
        state.config().quicklinks[0].url.as_deref(),
        Some("https://new.example")
    );
}

fn desktop_status() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        let mut status = desktop::status();
        status["hotkeys"] = hotkeys::linux::status().into();
        status["hotkeys_active"] = hotkeys::linux::active().into();
        status
    }
    #[cfg(target_os = "macos")]
    {
        hotkeys::mac::status()
    }
    #[cfg(windows)]
    {
        desktop::status()
    }
}

// IPC runs on a blocking worker. Only the final policy swap touches live state.
fn dispatch(
    sender: &BrainSender,
    backend: &Arc<dyn PlatformBackend>,
    store: &Database,
    req: IpcRequest,
) -> IpcResponse {
    let profile = backend.profile();
    match req {
        IpcRequest::ReloadConfig => sender.reload(backend, store, sender.reload_ticket()),
        IpcRequest::Doctor => {
            #[cfg(target_os = "linux")]
            let linux = Some(cast_backend_linux::LinuxBackend::with_profile(profile).diagnostics());
            #[cfg(not(target_os = "linux"))]
            let linux: Option<serde_json::Value> = None;
            let app_count = backend.discover_apps().map(|apps| apps.len()).unwrap_or(0);
            let desktop = desktop_status();
            let capabilities = backend.capabilities();
            sender.request(move |brain| IpcResponse::Ok {
                message: None,
                data: Some(serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"), "profile": format!("{profile:?}"),
                    "capabilities": format!("{capabilities:?}"), "hotkey": brain.state.config().general.hotkey,
                    "command_hotkeys": brain.state.config().hotkeys,
                    "apps_discovered": app_count, "socket": default_socket_path().display().to_string(),
                    "zero_boot_lazy_plugins": true, "linux": linux, "desktop": desktop,
                    "clipboard":brain.history_status(),
                })),
            })
        }
        _ => {
            let origin = if matches!(
                req,
                IpcRequest::Show
                    | IpcRequest::Toggle
                    | IpcRequest::OpenDeeplink { .. }
                    | IpcRequest::RunCommand { .. }
            ) {
                backend.frontmost_app()
            } else {
                None
            };
            sender.request(move |brain| {
                if let IpcRequest::RunCommand { stable_key, .. } = &req
                    && brain.private_history_command(stable_key)
                {
                    return error("unavailable", "Clipboard actions require interactive activation");
                }
                brain.handle_ipc(req, origin, profile)
            })
        }
    }
}

fn should_start_hidden() -> bool {
    std::env::args().any(|a| a == "--hidden")
        || std::env::var("AEROCAST_START_HIDDEN")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // Opening a Start Menu shortcut a second time should focus the resident
    // popup, not start another clipboard watcher and compete for the hotkey.
    #[cfg(windows)]
    let _instance = match instance::start() {
        Ok(Some(lock)) => lock,
        Ok(None) => return,
        Err(error) => {
            tracing::error!("Cannot start AeroCast: {error}");
            return;
        }
    };

    let backend: Arc<dyn PlatformBackend> = {
        #[cfg(target_os = "macos")]
        {
            Arc::new(cast_backend_macos::MacOsBackend::new())
        }
        #[cfg(target_os = "linux")]
        {
            Arc::new(cast_backend_linux::LinuxBackend::new())
        }
        #[cfg(windows)]
        {
            Arc::new(cast_backend_windows::WindowsBackend::new())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        compile_error!("AeroCast requires a macOS, Linux, or Windows desktop backend");
    };

    let config = load_config(backend.profile()).unwrap_or_else(|e| {
        tracing::warn!("config error, using defaults: {e}");
        let mut fallback = AeroCastConfig::default_for_profile(backend.profile());
        fallback.clipboard.enabled = false;
        fallback
    });

    let path = store_path();
    let new_store = matches!(path.try_exists(), Ok(false));
    let store = Store::open(&path).ok();
    let first_run = new_store && store.is_some();
    let store = Arc::new(Mutex::new(store));
    let staged = match stage(config.clone(), &backend, &store, CatalogLoad::Startup) {
        Ok(staged) => staged,
        Err(err) => {
            tracing::error!("Cannot initialize plugin catalog: {err}");
            return;
        }
    };
    let StagedCatalog {
        extension_files,
        favorites,
        mut state,
        plugins,
        discovered,
        auto_expand,
    } = staged;
    if let Some(keys) = favorites {
        state.set_favorites(keys);
    }
    if let Some(st) = store.lock().unwrap().as_ref() {
        if let Ok(raw) = st.load_frecency() {
            let map = raw
                .into_iter()
                .map(|(k, (score, last_used_epoch_secs))| {
                    (
                        k,
                        FrecencyRecord {
                            score,
                            last_used_epoch_secs,
                        },
                    )
                })
                .collect();
            state.load_frecency(map);
        }
    }

    let wall_now = SimWallTime::from_epoch_secs(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    );
    if backend.is_session_locked() {
        tracing::warn!("Desktop session locked or unavailable; waiting for unlock");
        state.on_session_locked();
    } else if !should_start_hidden() {
        // Start visible on interactive prototype launch so the user immediately sees the launcher.
        state.show(backend.frontmost_app(), SimInstant(0), wall_now);
    }
    let initial_snap = state.snapshot();

    #[cfg(target_os = "linux")]
    {
        let diag = cast_backend_linux::LinuxBackend::with_profile(backend.profile()).diagnostics();
        tracing::info!(
            "AeroCast Linux prototype ready (profile={:?}, desktop={}, os='{}', wl_copy={})",
            diag.profile,
            diag.desktop,
            diag.os_pretty_name,
            diag.has_wl_copy
        );
        tracing::info!("Hotkey setup: {}", diag.hotkey_hint);
    }

    let (sender, updates) = BrainSender::channel(state.lock_epoch());
    let ui = sender.clone();
    let edits = sender.clone();
    let mailbox = UiMailbox::new(initial_snap, move |intent| ui.ui(intent))
        .with_script_editor(move |session, token, edit| edits.script_edit(session, token, edit));
    if first_run {
        mailbox.show_first_run_hint(&config.general.hotkey);
    }
    if state.is_locked() {
        mailbox.publish(BrainToUi::SessionLockedPurge {
            lock_epoch: state.lock_epoch(),
        });
    }
    let mut brain = BrainHost {
        backend: backend.clone(),
        boot_instant: Instant::now(),
        state,
        plugins,
        store: store.clone(),
        workers: Workers::new(&sender, store.clone()),
        sender: sender.clone(),
        mailbox: mailbox.clone(),
    };
    brain.workers.extensions.set_discovered(discovered);
    brain.watch_extensions(extension_files);
    brain.watch_apps();
    brain.workers.extensions.update_policy(brain.state.config());
    brain.workers.expander =
        expander::AutoExpander::from_config(brain.state.config(), backend.profile(), auto_expand);
    brain.apply_theme();
    brain.start_history();
    brain.configure_desktop_services();
    #[cfg(target_os = "linux")]
    hotkeys::linux::start(&brain.state, sender.clone(), backend.clone());
    #[cfg(windows)]
    let _hotkeys = hotkeys::windows::start(&brain);
    std::thread::spawn(move || {
        loop {
            let script_wait = brain.script_tick();
            let now = brain.now_monotonic();
            if brain.state.expire_toast(now) {
                brain.publish_snapshot();
            }
            let toast_wait = brain.state.toast_deadline().map(|deadline| {
                std::time::Duration::from_millis(deadline.saturating_duration_since(now))
            });
            let calendar_wait = brain.calendar_tick();
            if let Some(wait) = script_wait.into_iter().chain(toast_wait).chain(calendar_wait).min() {
                match updates.recv_timeout(wait) {
                    Ok(update) => update(&mut brain),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            } else if let Ok(update) = updates.recv() {
                update(&mut brain);
            } else {
                break;
            }
        }
    });
    sender.watch(backend.clone(), mailbox.clone());
    #[cfg(target_os = "macos")]
    hotkeys::mac::start(&mailbox, sender.clone(), backend.clone());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let sock = default_socket_path();
            tracing::info!("AeroCast IPC listening at {}", sock.display());
            if let Err(e) =
                serve_ipc(sock, move |req| dispatch(&sender, &backend, &store, req)).await
            {
                tracing::error!("IPC server error: {e}");
            }
        });
    });

    // Run native GPUI overlay on main thread
    run_overlay_app_with_options(
        mailbox,
        OverlayOptions {
            // Always forward blur events; the live core policy decides whether to hide.
            dismiss_on_blur: true,
        },
    );
}
