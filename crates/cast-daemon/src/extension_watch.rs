//! Reload installed extensions after their manifest or resolved command files change.

use crate::*;
use cast_ext_host::{DiscoveredExtension, ExtensionFormat};
use std::collections::BTreeMap;
use std::time::Duration;

const POLL: Duration = Duration::from_millis(if cfg!(test) { 40 } else { 1000 });

#[derive(PartialEq, Eq)]
pub(super) struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

pub(super) type Snapshot = BTreeMap<PathBuf, Stamp>;

pub(super) fn snapshot(discovered: &[DiscoveredExtension]) -> Snapshot {
    let mut files = Snapshot::new();
    let mut record = |path: PathBuf| {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        if files.contains_key(&path) {
            return;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && meta.is_file()
        {
            files.insert(
                path,
                Stamp {
                    modified: meta.modified().ok(),
                    len: meta.len(),
                    #[cfg(unix)]
                    identity: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
                },
            );
        }
    };
    for ext in discovered {
        record(ext.root_dir.join(match ext.entry_format {
            ExtensionFormat::AeroCastToml => "plugin.toml",
            ExtensionFormat::RaycastPackage => "package.json",
        }));
        for command in &ext.manifest.commands {
            if let Ok(path) = ext.resolve_command_entrypoint(&command.id) {
                record(path);
            }
        }
    }
    files
}

impl BrainHost {
    pub(super) fn watch_extensions(&mut self, baseline: Option<Snapshot>) {
        // Replacing the live catalog retires its poller, even if a scan is in flight.
        self.workers.extension_watch = None;
        let Some(baseline) = baseline else { return };
        let live = Arc::downgrade(self.workers.extension_watch.insert(Arc::new(())));
        let config = self.state.config().clone();
        let backend = self.backend.clone();
        let store = self.store.clone();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let mut pending = None;
            loop {
                std::thread::sleep(POLL);
                let ticket = sender.reload_ticket();
                if live.upgrade().is_none() {
                    break;
                }
                if sender.epoch() % 2 == 1 {
                    pending = None;
                    continue;
                }
                let files = snapshot(&extensions::discover_for_config(&config, backend.profile()));
                if files == baseline || sender.reload_ticket() != ticket {
                    pending = None;
                    continue;
                }
                // Require two stable scans to coalesce saves and atomic replacements.
                if pending.as_ref() != Some(&files) {
                    pending = Some(files);
                    continue;
                }
                pending = None;
                let staged = match stage(config.clone(), &backend, &store, CatalogLoad::Reload) {
                    Ok(staged) => staged,
                    Err(err) => {
                        tracing::warn!("Cannot reload extensions: {err}");
                        continue;
                    }
                };
                if staged.extension_files.as_ref() != Some(&files)
                    || sender.reload_ticket() != ticket
                    || live.upgrade().is_none()
                {
                    continue;
                }
                let generation = live.clone();
                let result = sender.request(move |brain| {
                    // A manual reload can invalidate tickets before installing its new watcher.
                    if generation.upgrade().is_none() {
                        return error("stale_reload", "Extension watch replaced");
                    }
                    brain.commit_reload_staged(ticket, staged)
                });
                if matches!(result, IpcResponse::Ok { .. }) {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn auto_reload_tracks_installed_manifest_and_entrypoint_until_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sample");
        fs::create_dir(&root).unwrap();
        let entry = root.join("command.js");
        fs::write(&entry, "export default () => 1").unwrap();
        let manifest = |title: &str| {
            fs::write(
                root.join("plugin.toml"),
                format!(
                    r#"
id = "ext.watch-test"
name = "Watch"
version = "1.0.0"
runtime = "node-compat"
entrypoint = "command.js"
[[commands]]
id = "hello"
title = "{title}"
mode = "view"
"#
                ),
            )
            .unwrap();
        };
        manifest("Before");
        let backend: Arc<dyn PlatformBackend> =
            Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
        cfg.extensions.directories = vec![dir.path().display().to_string()];
        cfg.extensions.auto_reload = true;
        cfg.scripts.directories.clear();
        let store = Arc::new(Mutex::new(None));
        let (sender, updates) = BrainSender::channel(0);
        let state = LauncherState::new(cfg.clone(), backend.capabilities());
        let mut brain = BrainHost {
            mailbox: UiMailbox::new(state.snapshot(), |_| {}),
            workers: Workers::new(&sender, store.clone()),
            state,
            plugins: Providers::new(),
            boot_instant: Instant::now(),
            backend: backend.clone(),
            store: store.clone(),
            sender: sender.clone(),
        };
        let install = |brain: &mut BrainHost, config| {
            let staged = stage(config, &backend, &store, CatalogLoad::Reload).unwrap();
            assert!(matches!(
                brain.commit_reload_staged(sender.reload_ticket(), staged),
                IpcResponse::Ok { .. }
            ));
        };
        let wait_for_reload = |brain: &mut BrainHost| {
            let before = brain.workers.extensions.terminate_all_count();
            let deadline = Instant::now() + Duration::from_secs(4);
            while brain.workers.extensions.terminate_all_count() == before {
                updates
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("extension change did not reload the catalog")(brain);
            }
        };
        install(&mut brain, cfg.clone());
        let title = |brain: &BrainHost| {
            brain
                .workers
                .extensions
                .get(&PluginId::new("ext.watch-test"))
                .unwrap()
                .manifest
                .commands[0]
                .title
                .clone()
        };
        assert_eq!(title(&brain), "Before");
        manifest("After");
        wait_for_reload(&mut brain);
        assert_eq!(title(&brain), "After");
        sender.session_event(true, &brain.mailbox);
        while !brain.state.is_locked() {
            updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        }
        fs::write(&entry, "export default () => 2").unwrap();
        let before = brain.workers.extensions.terminate_all_count();
        let deadline = Instant::now() + Duration::from_millis(300);
        while let Ok(update) =
            updates.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            update(&mut brain);
        }
        assert_eq!(brain.workers.extensions.terminate_all_count(), before);
        sender.session_event(false, &brain.mailbox);
        wait_for_reload(&mut brain);

        // A manual install must win over an already queued automatic reload.
        manifest("Queued");
        let queued = updates.recv_timeout(Duration::from_secs(4)).unwrap();
        manifest("Replacement");
        cfg.extensions.auto_reload = false;
        install(&mut brain, cfg);
        queued(&mut brain);
        manifest("Disabled");
        let deadline = Instant::now() + Duration::from_millis(300);
        while let Ok(update) =
            updates.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            update(&mut brain);
        }
        assert_eq!(title(&brain), "Replacement");
    }
}
