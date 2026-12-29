use super::*;
use crate::settings::{action, entry};
use cast_storage::{Store, SystemKeychain};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

const OWNER: &str = "builtin.settings";
const GROUP: &str = "Sync";
const SECRET: &str = "scheduled-backup";
const SCOPES: [&str; 4] = ["config", "snippets", "favorites", "workspaces"];
static BACKUP: Mutex<()> = Mutex::new(());

pub(crate) struct Controls {
    provider: Option<SettingsSync>,
    frequency: String,
    status: Arc<Mutex<&'static str>>,
    // Dropping this Settings generation disconnects its worker, including during export.
    _stop: mpsc::Sender<()>,
}

fn interval(frequency: &str) -> Option<Duration> {
    match frequency {
        "daily" => Some(Duration::from_secs(86400)),
        "weekly" => Some(Duration::from_secs(7 * 86400)),
        _ => None,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn destination(paths: &bundle::BundlePaths) -> PathBuf {
    paths.store_path.with_file_name("latest.aerocast-backup")
}

fn due(path: &Path, period: Duration) -> bool {
    path.symlink_metadata()
        .and_then(|m| m.modified())
        .map_or(true, |modified| {
            modified.elapsed().is_ok_and(|elapsed| elapsed >= period)
        })
}

fn scheduled_export(
    paths: &bundle::BundlePaths,
    period: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let _guard = BACKUP.try_lock().map_err(|_| "Busy")?;
    let path = destination(paths);
    if !due(&path, period) || cancelled() {
        return Ok(());
    }
    let mut store = Store::open(&paths.store_path).map_err(|_| "Storage unavailable")?;
    if !store.has_ext_secret(ID, SECRET).unwrap_or(false) {
        return Err("Set passphrase");
    }
    store.unlock_with_keychain(&SystemKeychain, now());
    let bytes = store
        .get_ext_secret(ID, SECRET)
        .ok()
        .flatten()
        .ok_or("Keychain unavailable")?;
    drop(store);
    let pass = std::str::from_utf8(&bytes).map_err(|_| "Reset passphrase")?;
    bundle::export_bundle(path.to_str().ok_or("Invalid path")?, pass, paths, cancelled)
        .map_err(|_| "Backup failed")?;
    Ok(())
}

impl Controls {
    pub(crate) fn new(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new("Waiting"));
        let frequency = config.sync.backup_frequency.clone();
        let provider = config
            .is_plugin_enabled(ID)
            .then(|| provider(config, backend.clone()));
        if let (Some(sync), Some(period)) = (&provider, interval(&frequency)) {
            let state = status.clone();
            let paths = sync.resolved_bundle_paths();
            if std::thread::Builder::new()
                .name("scheduled-backup".into())
                .spawn(move || {
                    let Ok(paths) = paths else {
                        *state.lock().unwrap() = "Invalid path";
                        return;
                    };
                    let mut delay = Duration::from_secs(5);
                    while rx.recv_timeout(delay) == Err(mpsc::RecvTimeoutError::Timeout) {
                        delay = Duration::from_secs(60);
                        if backend.is_session_locked() {
                            continue;
                        }
                        let cancelled = || {
                            backend.is_session_locked()
                                || !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty))
                        };
                        let result = scheduled_export(&paths, period, &cancelled);
                        *state.lock().unwrap() = match result {
                            Ok(()) => "Up to date",
                            Err(message) => {
                                delay = Duration::from_secs(900);
                                message
                            }
                        };
                    }
                })
                .is_err()
            {
                *status.lock().unwrap() = "Worker unavailable";
            }
        }
        Self {
            provider,
            frequency,
            status,
            _stop: tx,
        }
    }

    pub(crate) fn rows(&self, query: &str) -> Vec<CatalogEntry> {
        let Some(sync) = &self.provider else {
            return vec![];
        };
        let mut rows = Vec::new();
        let mut add = |id: &str, title: &str, hint: &str, current: &str, verb: &str| {
            let label = format!("{GROUP} {title} {verb} {current}").to_lowercase();
            if !query.split_whitespace().all(|word| label.contains(word)) {
                return;
            }
            let command = format!("sync-{id}");
            let mut row = entry(title, hint, vec![action(&command, verb)]);
            row.stable_key = StableCommandKey::new(OWNER, &command);
            row.payload.insert("group".into(), GROUP.into());
            row.payload.insert("current".into(), current.into());
            rows.push(row);
        };
        for (id, title, hint) in BUNDLE_COMMANDS {
            add(id, title, hint, "Encrypted backup", title);
        }
        let scheduled = interval(&self.frequency).is_some();
        let status = if scheduled {
            format!("{} · {}", self.frequency, *self.status.lock().unwrap())
        } else {
            "Off".into()
        };
        let path = sync
            .resolved_bundle_paths()
            .map(|p| destination(&p).display().to_string())
            .unwrap_or_default();
        for frequency in ["daily", "weekly"] {
            let title = format!("Back up {frequency}");
            add(
                frequency,
                &title,
                &format!("Replace {path} while unlocked"),
                &status,
                "Schedule encrypted backup",
            );
        }
        if scheduled {
            add(
                "off",
                "Stop scheduled backups",
                "Forget the saved passphrase and keep the backup",
                "",
                "Stop backups",
            );
        }
        add(
            "repository",
            "Git repository",
            "Local bare repository with a private origin",
            if sync.repo.is_some() {
                "Configured"
            } else {
                "Not set"
            },
            "Set repository",
        );
        for scope in SCOPES {
            let enabled = sync.includes(scope);
            let name = if scope == "config" {
                "portable preferences"
            } else {
                scope
            };
            add(
                scope,
                &format!("Git sync: {name}"),
                "Choose what to share with origin",
                if enabled { "On" } else { "Off" },
                if enabled { "Exclude" } else { "Include" },
            );
        }
        if sync.repo.is_some() {
            for (id, title, hint) in GIT_COMMANDS {
                add(id, title, hint, "Git", title);
            }
        }
        rows
    }

    pub(crate) fn execute(
        &self,
        key: &StableCommandKey,
        command: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let Some(sync) = &self.provider else {
            return PluginActionOutcome::Error("Sync disabled".into());
        };
        if key != &StableCommandKey::new(OWNER, command)
            || cancelled()
            || sync.backend.is_session_locked()
        {
            return PluginActionOutcome::Error("Settings action unavailable".into());
        }
        let id = command.strip_prefix("sync-").unwrap_or_default();
        match id {
            "repository" => PluginActionOutcome::PushForm {
                title: "Git sync repository".into(),
                submit_label: "Save repository".into(),
                fields: vec![FormField {
                    id: "repository".into(),
                    label: "Local bare repository (clear to disconnect)".into(),
                    placeholder: "/home/me/aerocast-sync.git".into(),
                    kind: FormFieldKind::Text,
                    value: sync
                        .repo
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    required: false,
                }],
            },
            "daily" | "weekly" => PluginActionOutcome::PushForm {
                title: format!("Encrypted backup · {id}"),
                submit_label: "Save passphrase securely and schedule".into(),
                fields: vec![FormField {
                    id: "passphrase".into(),
                    label: "Passphrase (saved with the system keychain)".into(),
                    placeholder: "At least 8 characters".into(),
                    kind: FormFieldKind::Password,
                    value: String::new(),
                    required: true,
                }],
            },
            "off" => schedule(sync, id, None, cancelled),
            scope if SCOPES.contains(&scope) => {
                let mut include = toml_edit::Array::new();
                for name in SCOPES {
                    if sync.includes(name) != (name == scope) {
                        include.push(name);
                    }
                }
                write(sync, &["sync", "include"], toml_edit::value(include))
            }
            _ => sync.execute_cancellable(
                &StableCommandKey::new(ID, id),
                id,
                &BTreeMap::new(),
                None,
                cancelled,
            ),
        }
    }

    pub(crate) fn submit(
        &self,
        key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let Some(sync) = &self.provider else {
            return PluginActionOutcome::Error("Sync disabled".into());
        };
        if cancelled() || sync.backend.is_session_locked() {
            return PluginActionOutcome::Error("Settings action unavailable".into());
        }
        match key.as_str() {
            "builtin.settings:sync-repository" => {
                let Some(path) = values.get("repository").map(|s| s.trim()) else {
                    return PluginActionOutcome::Error("Missing repository".into());
                };
                if !path.is_empty()
                    && (path.chars().any(char::is_control)
                        || git::Repo::open(Path::new(path), cancelled).is_err())
                {
                    return PluginActionOutcome::FormValidationErrors(BTreeMap::from([(
                        "repository".into(),
                        "Enter an absolute path to a local bare Git repository".into(),
                    )]));
                }
                write(
                    sync,
                    &["plugins", ID, "preferences", "repository"],
                    toml_edit::value(path),
                )
            }
            "builtin.settings:sync-daily" | "builtin.settings:sync-weekly" => {
                let pass = values
                    .get("passphrase")
                    .map(String::as_str)
                    .unwrap_or_default();
                if let Err(errors) = validate_bundle_form(&default_bundle_path(), pass, true) {
                    return PluginActionOutcome::FormValidationErrors(errors);
                }
                let frequency = if key.as_str().ends_with("daily") {
                    "daily"
                } else {
                    "weekly"
                };
                schedule(sync, frequency, Some(pass), cancelled)
            }
            "builtin.settings:sync-export-bundle" | "builtin.settings:sync-import-bundle" => {
                let id = if key.as_str().ends_with("export-bundle") {
                    "export-bundle"
                } else {
                    "import-bundle"
                };
                sync.submit_form(&StableCommandKey::new(ID, id), values, cancelled)
            }
            _ => PluginActionOutcome::Error("Unknown settings form".into()),
        }
    }
}

fn schedule(
    sync: &SettingsSync,
    frequency: &str,
    pass: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    let Ok(_guard) = BACKUP.try_lock() else {
        return PluginActionOutcome::Error("A backup is running. Try again shortly.".into());
    };
    let Ok(paths) = sync.resolved_bundle_paths() else {
        return PluginActionOutcome::Error("Backup path unavailable".into());
    };
    let Ok(mut store) = Store::open(&paths.store_path) else {
        return PluginActionOutcome::Error("Storage unavailable".into());
    };
    let previous = if pass.is_some() || store.has_ext_secret(ID, SECRET).unwrap_or(true) {
        store.unlock_with_keychain(&SystemKeychain, now());
        let Ok(previous) = store.get_ext_secret(ID, SECRET) else {
            return PluginActionOutcome::Error(
                "Unlock the system keychain to change the backup schedule.".into(),
            );
        };
        previous
    } else {
        None
    };
    if cancelled() || sync.backend.is_session_locked() {
        return PluginActionOutcome::Error("Cancelled".into());
    }
    let save = |bytes: Option<&[u8]>| match bytes {
        Some(bytes) => store.put_ext_secret(ID, SECRET, bytes, now()),
        None => store.ext_storage_remove(ID, SECRET),
    };
    if save(pass.map(str::as_bytes)).is_err() {
        return PluginActionOutcome::Error("Cannot update the encrypted backup passphrase".into());
    }
    let outcome = write(
        sync,
        &["sync", "backup-frequency"],
        toml_edit::value(frequency),
    );
    if !matches!(outcome, PluginActionOutcome::ReloadConfig)
        && save(previous.as_ref().map(|bytes| bytes.as_slice())).is_err()
    {
        return PluginActionOutcome::Error(
            "Schedule not saved. Reset your backup passphrase.".into(),
        );
    }
    outcome
}

fn write(sync: &SettingsSync, path: &[&str], mut value: Item) -> PluginActionOutcome {
    config_edit::edit_config_for(sync.profile, |doc| {
        let root = doc.as_item_mut();
        let family = sync.profile.family();
        let local = root
            .get("os")
            .and_then(|os| os.get(family))
            .and_then(|layer| path.iter().try_fold(layer, |node, key| node.get(*key)))
            .is_some();
        let mut layer = if local { &mut root["os"][family] } else { root };
        let (key, parents) = path.split_last().unwrap();
        for name in parents {
            let inline = layer.is_inline_table();
            layer = layer
                .as_table_like_mut()
                .ok_or("Invalid settings table")?
                .entry(name)
                .or_insert_with(|| {
                    if inline {
                        toml_edit::value(toml_edit::InlineTable::new())
                    } else {
                        toml_edit::table()
                    }
                });
        }
        let table = layer.as_table_like_mut().ok_or("Invalid settings table")?;
        if let Some(old) = table.get(key).and_then(Item::as_value) {
            *value.as_value_mut().unwrap().decor_mut() = old.decor().clone();
        }
        table.insert(key, value);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn settings_routes_masked_forms_and_respects_locks_and_disabled_provider() {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        let backend = Arc::new(MockPlatformBackend::default());
        let plugin = crate::settings::plugin(&config, backend.clone(), &[]);
        let rows = plugin.search("backup", 100, &|| false).unwrap();
        for command in [
            "sync-daily",
            "sync-weekly",
            "sync-export-bundle",
            "sync-import-bundle",
        ] {
            let row = rows.iter().find(|r| r.actions[0].id.0 == command).unwrap();
            assert_eq!(row.stable_key.plugin_id(), Some(OWNER));
            assert_eq!(row.payload["group"], GROUP);
            let PluginActionOutcome::PushForm { fields, .. } =
                plugin.execute(&row.stable_key, command, &row.payload, None)
            else {
                panic!("missing form")
            };
            assert!(fields.iter().any(
                |field| matches!(field.kind, FormFieldKind::Password) && field.value.is_empty()
            ));
            assert!(
                matches!(plugin.submit_form(&row.stable_key, &BTreeMap::new(), &|| false),
                PluginActionOutcome::FormValidationErrors(errors) if errors.contains_key("passphrase"))
            );
            *backend.locked.lock().unwrap() = true;
            assert!(matches!(
                plugin.execute(&row.stable_key, command, &row.payload, None),
                PluginActionOutcome::Error(_)
            ));
            *backend.locked.lock().unwrap() = false;
        }
        config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .enabled = false;
        assert!(Controls::new(&config, backend).rows("").is_empty());
    }

    #[test]
    fn schedule_is_opt_in_and_never_exports_without_a_device_secret() {
        let parse = |text| AeroCastConfig::parse_for_profile(text, OsProfile::LinuxX11);
        assert_eq!(interval(&parse("").unwrap().sync.backup_frequency), None);
        assert!(parse("[sync]\nbackup-frequency = 'always'").is_err());
        let config =
            parse("[sync]\nbackup-frequency='daily'\n[os.linux.sync]\nbackup-frequency='weekly'")
                .unwrap();
        let period = interval(&config.sync.backup_frequency).unwrap();
        assert_eq!(period.as_secs(), 7 * 86400);
        let dir = tempfile::tempdir().unwrap();
        let paths = bundle::BundlePaths {
            config_path: dir.path().join("config.toml"),
            snippets_path: dir.path().join("snippets.toml"),
            workspaces_dir: dir.path().join("workspaces"),
            store_path: dir.path().join("store.db"),
        };
        let file = destination(&paths);
        assert!(due(&file, period));
        scheduled_export(&paths, period, &|| true).unwrap();
        assert!(!paths.store_path.exists());
        assert_eq!(
            scheduled_export(&paths, period, &|| false),
            Err("Set passphrase")
        );
        assert!(!file.exists());
        std::fs::write(&file, b"previous").unwrap();
        scheduled_export(&paths, period, &|| false).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"previous");
    }
}
