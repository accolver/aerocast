//! Refresh just the installed-app catalog. A full configuration reload would
//! stop extensions, reset scripts and purge connected sessions.
use super::*;
use cast_plugin_api::CatalogEntry;
use std::time::Duration;

fn sort(rows: &mut [CatalogEntry]) {
    rows.sort_unstable_by(|a, b| a.stable_key.as_str().cmp(b.stable_key.as_str()));
}

impl BrainHost {
    pub(super) fn watch_apps(&self) {
        let id = PluginId::new("builtin.apps");
        let Some(apps) = self.plugins.get(&id) else {
            return;
        };
        let provider = Arc::downgrade(apps);
        let sender = self.sender.clone();
        let search = self.state.config().search.clone();
        let mut baseline: Vec<_> = self
            .state
            .catalog_entries()
            .filter(|e| e.plugin_id == id)
            .cloned()
            .collect();
        sort(&mut baseline);
        std::thread::spawn(move || {
            let mut pending = None;
            loop {
                std::thread::sleep(Duration::from_secs(if pending.is_some() { 3 } else { 60 }));
                let Some(apps) = provider.upgrade() else {
                    break;
                };
                let ticket = sender.reload_ticket();
                if sender.epoch() % 2 == 1 {
                    pending = None;
                    continue;
                }
                let mut rows = apps.root_items();
                // Discovery failures currently return an empty catalog.
                if rows.is_empty() {
                    pending = None;
                    continue;
                }
                LauncherState::filter_app_entries(&search, &mut rows);
                sort(&mut rows);
                if rows == baseline {
                    pending = None;
                    continue;
                }
                if pending.as_ref() != Some(&rows) {
                    pending = Some(rows);
                    continue;
                }
                let Some(entries) = pending.take() else {
                    continue;
                };
                let result = sender.request(move |brain| {
                    if brain.sender.reload_ticket() != ticket
                        || !brain
                            .plugins
                            .get(&PluginId::new("builtin.apps"))
                            .is_some_and(|current| Arc::ptr_eq(current, &apps))
                    {
                        return error("stale_reload", "Catalog changed");
                    }
                    brain.install_apps(entries)
                });
                if matches!(result, IpcResponse::Ok { .. }) {
                    baseline = rows;
                }
            }
        });
    }

    fn install_apps(&mut self, rows: Vec<CatalogEntry>) -> IpcResponse {
        let editors = [
            PluginId::new("builtin.settings"),
            PluginId::new("builtin.shortcuts"),
        ];
        if self.state.is_visible()
            || self.state.is_locked()
            || editors.iter().any(|id| {
                self.plugins
                    .get_mut(id)
                    .is_some_and(|plugin| Arc::get_mut(plugin).is_none())
            })
        {
            return error("busy", "Launcher is in use");
        }
        if let Err(e) =
            self.state
                .set_plugin_entries(&PluginId::new("builtin.apps"), rows, self.now_wall())
        {
            return error("catalog", &e);
        }
        for id in editors {
            if let Some(plugin) = self.plugins.get_mut(&id).and_then(Arc::get_mut) {
                if id.as_str() == "builtin.settings" {
                    plugin.set_shortcut_targets(
                        &mut self
                            .state
                            .root_catalog_entries()
                            .filter(|e| !e.actions.is_empty()),
                    );
                } else {
                    plugin.set_shortcut_targets(
                        &mut self
                            .state
                            .catalog_entries()
                            .filter(|e| !e.actions.is_empty()),
                    );
                }
            }
        }
        #[cfg(target_os = "macos")]
        crate::hotkeys::mac::refresh(&self.state);
        #[cfg(target_os = "linux")]
        crate::hotkeys::linux::refresh(&self.state);
        #[cfg(windows)]
        crate::hotkeys::windows::refresh(&self.state, &self.sender);
        IpcResponse::Ok {
            message: None,
            data: None,
        }
    }
}

#[cfg(test)]
#[test]
fn refresh_preserves_active_views_and_replaces_only_apps_when_hidden() {
    let backend: Arc<dyn PlatformBackend> =
        Arc::new(cast_platform::MockPlatformBackend::with_apps(vec![
            cast_platform::InstalledApp {
                app_id: "test.app".into(),
                name: "Test".into(),
                path: "/apps/Test".into(),
                keywords: vec![],
            },
        ]));
    let (state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(backend.profile()),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    let (sender, _updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        workers: Workers::new(&sender, store.clone()),
        state,
        plugins,
        boot_instant: Instant::now(),
        backend,
        store,
        sender,
    };
    let key = "builtin.apps:test.app";
    assert!(brain.state.hotkey_available(key));
    brain.state.show(None, SimInstant(1), SimWallTime(1));
    assert!(matches!(
        brain.install_apps(vec![]),
        IpcResponse::Error { .. }
    ));
    assert!(brain.state.hotkey_available(key));
    brain.state.hide_after_action(SimInstant(2));
    assert!(matches!(brain.install_apps(vec![]), IpcResponse::Ok { .. }));
    assert!(!brain.state.hotkey_available(key));
    assert!(brain.state.hotkey_available("builtin.settings:search"));
}
