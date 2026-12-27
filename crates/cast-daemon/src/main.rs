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
mod workers;
#[cfg(test)]
mod file_search_tests;
use workers::{BrainSender, Workers};

use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, FrecencyRecord, LauncherState};
use cast_ipc::{default_socket_path, server::serve_unix};
use cast_platform::{OsProfile, PlatformBackend, SimInstant, SimWallTime};
use cast_plugin_api::{BuiltinPlugin, PluginActionOutcome, PluginId, PluginManifest};
use cast_plugins_builtin::{SnippetsPlugin, builtins_with_snippets, default_builtin_plugins};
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
        self.sync_search();
        self.workers.sync_ticket(self.state.active_list_ticket());
        let mut snapshot = self.state.snapshot();
        self.script_snapshot(&mut snapshot);
        self.mailbox.publish(BrainToUi::Snapshot(snapshot));
    }

    fn evaluate_inline_providers(&mut self) {
        let Some((ticket, query)) = self.state.active_root_query() else {
            return;
        };
        let wall = self.now_wall();
        let results: Vec<_> = self
            .plugins
            .iter()
            .filter(|(id, _)| {
                self.state.plugins().is_active(id)
                    && self.state.plugins().get(id).is_some_and(|p| {
                        p.manifest
                            .commands
                            .iter()
                            .any(|cmd| cmd.mode == cast_plugin_api::CommandMode::InlineProvider)
                    })
            })
            .map(|(id, plugin)| (id.clone(), plugin.inline_query(query, wall)))
            .collect();
        self.state.set_inline_results(ticket, results);
    }

    fn handle_intent(&mut self, intent: UiIntent) {
        self.workers.revoke_activation();
        if self.script_modal() && !matches!(intent, UiIntent::BlurHide) {
            return;
        }
        let now = self.now_monotonic();
        let wall = self.now_wall();
        let previous = self.state.active_root_query().map(|(t, _)| t);
        let effects = self.state.handle_intent(intent, now, wall);
        if self.state.active_root_query().map(|(t, _)| t) != previous {
            self.evaluate_inline_providers();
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
                        })
                    })
                    .collect();
                IpcResponse::Ok {
                    message: None,
                    data: Some(serde_json::json!(list)),
                }
            }
            IpcRequest::ReloadConfig | IpcRequest::Doctor => unreachable!("handled outside brain"),
            IpcRequest::OpenDeeplink { url } => {
                if !self.state.show(origin, now, wall) {
                    return error("hidden", "Show suppressed");
                }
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
fn index_external_manifests(manifests: &mut Vec<PluginManifest>, profile: OsProfile) {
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
            manifests.push(m);
        }
    }
}

#[derive(Clone, Copy)]
enum CatalogLoad {
    Startup,
    Reload,
}

fn stage(
    config: AeroCastConfig,
    backend: &Arc<dyn PlatformBackend>,
    store: &Database,
    mode: CatalogLoad,
) -> Result<(LauncherState, Providers), String> {
    let mut manifests = Vec::new();
    index_external_manifests(&mut manifests, backend.profile());
    let grants = store
        .lock()
        .unwrap()
        .as_ref()
        .map(Store::load_ext_grants)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    index_catalog(config, backend, manifests, &grants, mode)
}

fn index_catalog(
    config: AeroCastConfig,
    backend: &Arc<dyn PlatformBackend>,
    mut manifests: Vec<PluginManifest>,
    grants: &HashMap<String, [u8; 32]>,
    mode: CatalogLoad,
) -> Result<(LauncherState, Providers), String> {
    let mut state = LauncherState::new(config.clone(), backend.capabilities());
    let mut plugins = Providers::new();
    let builtins = match mode {
        CatalogLoad::Startup => default_builtin_plugins(backend.clone(), config),
        CatalogLoad::Reload => {
            let snippets = SnippetsPlugin::load(&config)?;
            builtins_with_snippets(backend.clone(), config, snippets)
        }
    };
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
    Ok((state, plugins))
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
        index_catalog(config, &backend, vec![], &HashMap::new(), CatalogLoad::Reload).unwrap()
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

// IPC runs on a blocking worker. Only the final policy swap touches live state.
fn dispatch(
    sender: &BrainSender,
    backend: &Arc<dyn PlatformBackend>,
    store: &Database,
    req: IpcRequest,
) -> IpcResponse {
    let profile = backend.profile();
    match req {
        IpcRequest::ReloadConfig => {
            let result = load_config(profile)
                .and_then(|cfg| stage(cfg, backend, store, CatalogLoad::Reload));
            let (staged, plugins) = match result {
                Ok(pair) => pair,
                Err(e) => return error("config_invalid", &e),
            };
            sender.request(move |brain| {
                if brain.state.is_locked() {
                    return error("locked", "Session locked");
                }
                if staged.config().general.hotkey != brain.state.config().general.hotkey {
                    return error("restart_required", "Hotkey changes require a restart");
                }
                brain.workers.invalidate();
                brain.reset_scripts();
                brain
                    .state
                    .install_catalog(staged, brain.now_monotonic(), brain.now_wall());
                brain.plugins = plugins;
                brain
                    .state
                    .show_toast(ToastStyle::Success, "Config reloaded", None);
                brain.publish_snapshot();
                IpcResponse::Ok {
                    message: Some("config reloaded".into()),
                    data: None,
                }
            })
        }
        IpcRequest::Doctor => {
            #[cfg(target_os = "linux")]
            let linux = Some(cast_backend_linux::LinuxBackend::with_profile(profile).diagnostics());
            #[cfg(not(target_os = "linux"))]
            let linux: Option<serde_json::Value> = None;
            let app_count = backend.discover_apps().map(|apps| apps.len()).unwrap_or(0);
            let capabilities = backend.capabilities();
            sender.request(move |brain| IpcResponse::Ok {
                message: None,
                data: Some(serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"), "profile": format!("{profile:?}"),
                    "capabilities": format!("{capabilities:?}"), "hotkey": brain.state.config().general.hotkey,
                    "apps_discovered": app_count, "socket": default_socket_path().display().to_string(),
                    "zero_boot_lazy_plugins": true, "linux": linux,
                })),
            })
        }
        _ => {
            let origin = if matches!(
                req,
                IpcRequest::Show | IpcRequest::Toggle | IpcRequest::OpenDeeplink { .. }
            ) {
                backend.frontmost_app()
            } else {
                None
            };
            sender.request(move |brain| brain.handle_ipc(req, origin, profile))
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

    let store = Arc::new(Mutex::new(Store::open(&store_path()).ok()));
    let (mut state, plugins) = match stage(config.clone(), &backend, &store, CatalogLoad::Startup) {
        Ok(pair) => pair,
        Err(err) => {
            tracing::error!("Cannot initialize plugin catalog: {err}");
            return;
        }
    };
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
    std::thread::spawn(move || {
        loop {
            let next = brain.script_tick();
            if let Some(wait) = next {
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
    let hotkey = (sender.clone(), backend.clone(), store.clone());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let sock = default_socket_path();
            tracing::info!("AeroCast IPC listening at {}", sock.display());
            if let Err(e) =
                serve_unix(sock, move |req| dispatch(&sender, &backend, &store, req)).await
            {
                tracing::error!("IPC server error: {e}");
            }
        });
    });

    #[cfg(target_os = "macos")]
    {
        let hotkey_spec = config.general.hotkey.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        std::thread::spawn(move || {
            for () in rx {
                dispatch(&hotkey.0, &hotkey.1, &hotkey.2, IpcRequest::Toggle);
            }
        });
        mailbox.set_on_ready(move || {
            cast_backend_macos::configure_accessory_app();
            if let Err(e) = cast_backend_macos::register_global_hotkey(
                &hotkey_spec,
                Box::new(move || {
                    let _ = tx.try_send(());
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
            // Always forward blur events; the live core policy decides whether to hide.
            dismiss_on_blur: true,
        },
    );
}
