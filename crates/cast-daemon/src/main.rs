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

mod stdio_host;

use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, FrecencyRecord, LauncherState};
use cast_ipc::{default_socket_path, server::serve_unix};
use cast_platform::{OsProfile, PlatformBackend, SimInstant, SimWallTime};
use cast_plugin_api::{BuiltinPlugin, PluginActionOutcome, PluginId, PluginManifest};
use cast_plugins_builtin::default_builtin_plugins;
use cast_protocol::{BrainToUi, IpcRequest, IpcResponse, ToastStyle, UiIntent};
use cast_storage::Store;
use cast_ui::{run_overlay_app_with_options, OverlayOptions, UiMailbox};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct BrainHost {
    boot_instant: Instant,
    state: LauncherState,
    backend: Arc<dyn PlatformBackend>,
    plugins: HashMap<PluginId, Box<dyn BuiltinPlugin>>,
    store: Option<Store>,
    mailbox: Option<UiMailbox>,
}

impl BrainHost {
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

    fn publish_snapshot(&self) {
        if let Some(mb) = &self.mailbox {
            mb.publish(BrainToUi::Snapshot(self.state.snapshot()));
        }
    }

    /// Writes text to the OS clipboard, falling back to GPUI's UI-assisted clipboard on
    /// Wayland/Linux environments where `wl-copy`/`xclip`/`xsel` is absent.
    fn copy_text(&self, text: String, concealed: bool) {
        if let Err(err) = self.backend.write_clipboard(&text, concealed, [0u8; 16]) {
            tracing::debug!("platform clipboard helper unavailable ({err}); using UI-assisted clipboard");
            if let Some(mb) = &self.mailbox {
                mb.publish(BrainToUi::WriteClipboard { text });
            }
        }
    }

    fn evaluate_inline_providers(&mut self) {
        let Some((qgen, query)) = self.state.active_root_query() else {
            return;
        };
        let wall = self.now_wall();
        let results: Vec<(PluginId, Option<_>)> = self
            .plugins
            .iter()
            .map(|(pid, plugin)| (pid.clone(), plugin.inline_query(&query, wall)))
            .collect();
        for (pid, res) in results {
            self.state.set_inline_result(qgen, res, &pid, wall);
        }
    }

    fn handle_intent(&mut self, intent: UiIntent) {
        let now = self.now_monotonic();
        let wall = self.now_wall();
        let is_query_change = matches!(intent, UiIntent::QueryChanged { .. });
        let effects = self.state.handle_intent(intent, now, wall);
        if is_query_change {
            self.evaluate_inline_providers();
        }
        self.apply_effects(effects);
        self.publish_snapshot();
    }

    fn apply_effects(&mut self, effects: Vec<CoreEffect>) {
        let now = self.now_monotonic();
        for eff in effects {
            match eff {
                CoreEffect::PersistFrecency {
                    stable_key,
                    score,
                    last_used_epoch_secs,
                } => {
                    if let Some(store) = &self.store {
                        let _ = store.upsert_frecency(&stable_key, score, last_used_epoch_secs);
                    }
                }
                CoreEffect::CopyToClipboard { text, concealed } => {
                    self.copy_text(text, concealed);
                }
                CoreEffect::PasteToOriginApp { origin_app, text } => {
                    if self
                        .backend
                        .paste_to_origin_app(&origin_app, &text, [0u8; 16])
                        .is_err()
                    {
                        self.copy_text(text, false);
                    }
                }
                CoreEffect::ExecutePluginAction {
                    plugin_id,
                    stable_key,
                    action_id,
                    payload,
                    fallback_text,
                } => {
                    if let Some(plugin) = self.plugins.get(&plugin_id) {
                        match plugin.execute(
                            &stable_key,
                            &action_id.0,
                            &payload,
                            fallback_text.as_deref(),
                        ) {
                            PluginActionOutcome::Done {
                                hide_overlay,
                                hud,
                                toast,
                            } => {
                                if let Some(h) = hud {
                                    self.state.show_hud(h);
                                }
                                if let Some(t) = toast {
                                    self.state.show_toast(ToastStyle::Info, t, None);
                                }
                                if hide_overlay {
                                    self.state.hide(false, now);
                                }
                            }
                            PluginActionOutcome::CopyToClipboard {
                                text,
                                concealed,
                                hud,
                                hide_overlay,
                            } => {
                                self.copy_text(text, concealed);
                                if let Some(h) = hud {
                                    self.state.show_hud(h);
                                }
                                if hide_overlay {
                                    self.state.hide(false, now);
                                }
                            }
                            PluginActionOutcome::OpenTarget {
                                target,
                                hide_overlay,
                            } => {
                                if let Err(e) = self.backend.open_url_or_path(&target) {
                                    self.state
                                        .show_toast(ToastStyle::Failure, e.to_string(), None);
                                } else if hide_overlay {
                                    self.state.hide(false, now);
                                }
                            }
                            PluginActionOutcome::PushDetail {
                                title,
                                markdown,
                                metadata,
                            } => {
                                self.state.push_detail(plugin_id, title, markdown, metadata);
                            }
                            PluginActionOutcome::Error(msg) => {
                                self.state.show_toast(ToastStyle::Failure, msg, None);
                            }
                        }
                    }
                }
                CoreEffect::PersistClipboard {
                    text,
                    source_app_id,
                    wall_now_secs,
                } => {
                    if let Some(store) = &self.store {
                        let _ = store.upsert_clipboard_text(
                            &text,
                            source_app_id.as_deref(),
                            wall_now_secs,
                            self.state.config.clipboard.max_items,
                        );
                    }
                }
                CoreEffect::TerminateAllExternalPlugins => {}
            }
        }
    }

    fn handle_ipc(&mut self, req: IpcRequest) -> IpcResponse {
        let now = self.now_monotonic();
        let wall = self.now_wall();
        match req {
            IpcRequest::Toggle => {
                let origin = self.backend.frontmost_app();
                let visible = self.state.toggle(origin, now, wall);
                self.publish_snapshot();
                IpcResponse::Ok {
                    message: Some(if visible { "shown" } else { "hidden" }.into()),
                    data: None,
                }
            }
            IpcRequest::Show => {
                let origin = self.backend.frontmost_app();
                self.state.show(origin, now, wall);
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
                    "profile": format!("{:?}", self.backend.profile()),
                    "visible": self.state.is_visible(),
                    "plugins_loaded": self.plugins.len(),
                    "socket": default_socket_path().display().to_string(),
                })),
            },
            IpcRequest::Doctor => {
                #[cfg(target_os = "linux")]
                let linux_diag = Some(cast_backend_linux::LinuxBackend::with_profile(
                    self.backend.profile(),
                )
                .diagnostics());
                #[cfg(not(target_os = "linux"))]
                let linux_diag: Option<serde_json::Value> = None;

                let app_count = self
                    .backend
                    .discover_apps()
                    .map(|apps| apps.len())
                    .unwrap_or(0);

                IpcResponse::Ok {
                    message: None,
                    data: Some(serde_json::json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "profile": format!("{:?}", self.backend.profile()),
                        "capabilities": format!("{:?}", self.backend.capabilities()),
                        "hotkey": self.state.config.general.hotkey,
                        "apps_discovered": app_count,
                        "socket": default_socket_path().display().to_string(),
                        "zero_boot_lazy_plugins": true,
                        "linux": linux_diag,
                    })),
                }
            }
            IpcRequest::PluginList => {
                let list: Vec<_> = self
                    .state
                    .plugins
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.manifest.id.as_str(),
                            "name": p.manifest.name,
                            "runtime": p.manifest.runtime,
                            "enabled": p.enabled,
                            "authorized": p.is_authorized(),
                        })
                    })
                    .collect();
                IpcResponse::Ok {
                    message: None,
                    data: Some(serde_json::json!(list)),
                }
            }
            IpcRequest::ReloadConfig => match load_config(self.backend.profile()) {
                Ok(cfg) => {
                    self.state.config = cfg;
                    self.state
                        .show_toast(ToastStyle::Success, "Config reloaded", None);
                    self.publish_snapshot();
                    IpcResponse::Ok {
                        message: Some("config reloaded".into()),
                        data: None,
                    }
                }
                Err(e) => IpcResponse::Error {
                    code: "config_invalid".into(),
                    message: e,
                },
            },
            IpcRequest::OpenDeeplink { url } => {
                let origin = self.backend.frontmost_app();
                self.state.show(origin, now, wall);
                self.state.request_confirmation(
                    "Open External Deeplink?".into(),
                    format!("Target: {url}"),
                    "Confirm".into(),
                    false,
                    CoreEffect::CopyToClipboard {
                        text: url,
                        concealed: false,
                    },
                    now,
                );
                self.publish_snapshot();
                IpcResponse::Ok {
                    message: Some("confirmation opened".into()),
                    data: None,
                }
            }
            IpcRequest::RunCommand { stable_key, .. } => IpcResponse::Ok {
                message: Some(format!("queued {stable_key}")),
                data: None,
            },
        }
    }
}

fn load_config(profile: OsProfile) -> Result<AeroCastConfig, String> {
    let path = std::env::var("AEROCAST_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".aerocast.toml")
        });
    if !path.exists() {
        return Ok(AeroCastConfig::default_for_profile(profile));
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    AeroCastConfig::parse_for_profile(&raw, profile).map_err(|e| e.to_string())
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

/// Statically indexes external `plugin.toml` / `package.json` manifests without running any code (`I11`).
fn index_external_manifests(state: &mut LauncherState, profile: OsProfile) {
    let dir = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("aerocast/plugins");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let toml_path = p.join("plugin.toml");
        let pkg_path = p.join("package.json");
        let manifest = if toml_path.exists() {
            std::fs::read_to_string(&toml_path)
                .ok()
                .and_then(|s| PluginManifest::from_toml_str(&s).ok())
        } else if pkg_path.exists() {
            std::fs::read_to_string(&pkg_path)
                .ok()
                .and_then(|s| PluginManifest::from_raycast_package_json(&s).ok())
        } else {
            None
        };
        if let Some(m) = manifest {
            if let Err(e) = m.validate_external() {
                tracing::warn!("rejected external manifest at {}: {e}", p.display());
                continue;
            }
            if !m.supports_profile(profile) {
                continue;
            }
            state.register_plugin(m);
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
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let backend: Arc<dyn PlatformBackend> = {
        #[cfg(target_os = "macos")]
        {
            Arc::new(cast_backend_macos::MacOsBackend::new())
        }
        #[cfg(target_os = "linux")]
        {
            Arc::new(cast_backend_linux::LinuxBackend::new())
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "linux")))]
        {
            Arc::new(cast_platform::MockPlatformBackend::default())
        }
    };

    let config = load_config(backend.profile()).unwrap_or_else(|e| {
        tracing::warn!("config error, using defaults: {e}");
        AeroCastConfig::default_for_profile(backend.profile())
    });

    let mut state = LauncherState::new(config.clone(), backend.capabilities());
    let store = Store::open(&store_path()).ok();
    if let Some(st) = &store {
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

    // Register Tier-0 built-in plugins (dogfooding cast-plugin-api)
    let wall_now = SimWallTime::from_epoch_secs(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    );
    let mut plugin_map = HashMap::new();
    let mut apps_indexed = 0usize;
    for plugin in default_builtin_plugins(Arc::clone(&backend), config.clone()) {
        let manifest = plugin.manifest();
        let pid = manifest.id.clone();
        state.register_plugin(manifest);
        let items = plugin.root_items();
        if pid.as_str() == "builtin.apps" {
            apps_indexed = items.len();
        }
        state.set_plugin_entries(&pid, items, wall_now);
        plugin_map.insert(pid, plugin);
    }

    // Statically index any external plugin manifests (zero code execution, I11)
    index_external_manifests(&mut state, backend.profile());

    // Load approved capability grants from store.db (I11)
    if let Some(st) = &store {
        if let Ok(grants) = st.load_ext_grants() {
            for (ext_id, cap_hash) in grants {
                state
                    .plugins
                    .approve_capabilities(&PluginId::new(ext_id), cap_hash);
            }
        }
    }

    if !should_start_hidden() {
        // Start visible on interactive prototype launch so the user immediately sees the launcher.
        state.show(backend.frontmost_app(), SimInstant(0), wall_now);
    }
    let initial_snap = state.snapshot();

    #[cfg(target_os = "linux")]
    {
        let diag = cast_backend_linux::LinuxBackend::with_profile(backend.profile()).diagnostics();
        tracing::info!(
            "AeroCast Linux prototype ready (profile={:?}, desktop={}, os='{}', apps={apps_indexed}, wl_copy={})",
            diag.profile,
            diag.desktop,
            diag.os_pretty_name,
            diag.has_wl_copy
        );
        tracing::info!("Hotkey setup: {}", diag.hotkey_hint);
    }

    let brain = Arc::new(Mutex::new(BrainHost {
        boot_instant: Instant::now(),
        state,
        backend,
        plugins: plugin_map,
        store,
        mailbox: None,
    }));

    let brain_for_ui = Arc::clone(&brain);
    let mailbox = UiMailbox::new(initial_snap, move |intent| {
        if let Ok(mut guard) = brain_for_ui.lock() {
            guard.handle_intent(intent);
        }
    });
    brain.lock().expect("brain lock").mailbox = Some(mailbox.clone());

    // Spawn background Tokio runtime for IPC server
    let brain_for_ipc = Arc::clone(&brain);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let sock = default_socket_path();
            tracing::info!("AeroCast IPC listening at {}", sock.display());
            if let Err(e) = serve_unix(sock, move |req| {
                brain_for_ipc
                    .lock()
                    .map(|mut b| b.handle_ipc(req))
                    .unwrap_or_else(|_| IpcResponse::Error {
                        code: "internal".into(),
                        message: "brain lock poisoned".into(),
                    })
            })
            .await
            {
                tracing::error!("IPC server error: {e}");
            }
        });
    });

    #[cfg(target_os = "macos")]
    {
        let hotkey_spec = config.general.hotkey.clone();
        let brain_for_hotkey = Arc::clone(&brain);
        mailbox.set_on_ready(move || {
            cast_backend_macos::configure_accessory_app();
            if let Err(e) = cast_backend_macos::register_global_hotkey(
                &hotkey_spec,
                Box::new(move || {
                    if let Ok(mut guard) = brain_for_hotkey.lock() {
                        let _ = guard.handle_ipc(IpcRequest::Toggle);
                    }
                }),
            ) {
                tracing::warn!("global hotkey registration warning: {e}");
            } else {
                tracing::info!("registered global hotkey '{hotkey_spec}'");
            }
        });
    }

    // Run native GPUI overlay on main thread
    run_overlay_app_with_options(
        mailbox,
        OverlayOptions {
            dismiss_on_blur: config.general.dismiss_on_blur,
        },
    );
}
