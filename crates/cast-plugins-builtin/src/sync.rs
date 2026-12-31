//! Explicit, per-device Git settings sync and encrypted settings backup bundles.
//! Secrets, clipboard history, and credentials are strictly excluded from Git sync.
use super::*;
use cast_platform::OsProfile;
use cast_protocol::{FormField, FormFieldKind};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use toml::Value;
use toml_edit::{DocumentMut, Item, Table};

mod bundle;
mod controls;
pub(super) use controls::Controls;
mod git;
#[cfg(test)]
mod tests;

const ID: &str = "builtin.sync";
const SETUP: &str = "Set plugins.\"builtin.sync\".preferences.repository to a dedicated local bare Git repository with origin (docs/sync.md)";
const GIT_COMMANDS: [(&str, &str, &str); 3] = [
    (
        "sync",
        "Sync Settings with Git",
        "Merge display and search settings with origin",
    ),
    (
        "export",
        "Export Settings to Git",
        "Publish display and search settings to origin",
    ),
    (
        "import",
        "Import Settings from Git",
        "Apply non-conflicting settings from origin",
    ),
];
const BUNDLE_COMMANDS: [(&str, &str, &str); 2] = [
    (
        "export-bundle",
        "Export Settings Bundle",
        "Save an encrypted .aerocast-backup archive",
    ),
    (
        "import-bundle",
        "Import Settings Bundle",
        "Restore settings from an encrypted .aerocast-backup archive",
    ),
];

const SNIPPETS_BRANCH: &str = "refs/heads/aerocast-snippets";
const SNIPPETS_REMOTE: &str = "refs/aerocast/remote-snippets";
const WORKSPACES_BRANCH: &str = "refs/heads/aerocast-workspaces";
const WORKSPACES_REMOTE: &str = "refs/aerocast/remote-workspaces";
const FAVORITES_BRANCH: &str = "refs/heads/aerocast-favorites";
const FAVORITES_REMOTE: &str = "refs/aerocast/remote-favorites";
const MAX_EXTRA_GIT_BYTES: u64 = 512 * 1024;

struct SettingsSync {
    repo: Option<PathBuf>,
    profile: OsProfile,
    backend: Arc<dyn PlatformBackend>,
    include: Vec<String>,
    snippets_file: String,
    local: Result<Settings, String>,
    #[cfg(test)]
    config_path: Option<PathBuf>,
    #[cfg(test)]
    bundle_paths: Option<bundle::BundlePaths>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(provider(config, backend))
}

fn provider(config: &AeroCastConfig, backend: Arc<dyn PlatformBackend>) -> SettingsSync {
    let profile = backend.profile();
    SettingsSync {
        repo: config
            .plugin_overrides
            .get(ID)
            .and_then(|p| p.preferences.get("repository"))
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
        profile,
        backend,
        include: config.sync.include.clone(),
        snippets_file: config.snippets.file.clone(),
        local: portable(config),
        #[cfg(test)]
        config_path: None,
        #[cfg(test)]
        bundle_paths: None,
    }
}

fn default_bundle_path() -> String {
    "~/aerocast-backup.aerocast-backup".into()
}

fn validate_bundle_form(
    path: &str,
    passphrase: &str,
    is_export: bool,
) -> Result<(), BTreeMap<String, String>> {
    let mut errors = BTreeMap::new();
    let trimmed_path = path.trim();
    if trimmed_path.is_empty()
        || trimmed_path.len() > 4096
        || trimmed_path.chars().any(|c| c.is_control() || c == '\0')
    {
        errors.insert("path".into(), "Enter a valid backup file path".into());
    } else if !(trimmed_path.starts_with('/')
        || trimmed_path.starts_with("~/")
        || Path::new(trimmed_path).is_absolute())
    {
        errors.insert(
            "path".into(),
            "Backup file path must be absolute or start with ~/".into(),
        );
    }

    if passphrase.is_empty() {
        errors.insert(
            "passphrase".into(),
            if is_export {
                "Enter a passphrase (at least 8 characters)".into()
            } else {
                "Enter the backup passphrase".into()
            },
        );
    } else if passphrase.len() > 4096 {
        errors.insert("passphrase".into(), "Passphrase exceeds 4096 bytes".into());
    } else if is_export && passphrase.chars().count() < 8 {
        errors.insert(
            "passphrase".into(),
            "Passphrase must be at least 8 characters".into(),
        );
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn bundle_form(is_export: bool) -> PluginActionOutcome {
    let (title, submit_label, pass_placeholder) = if is_export {
        (
            "Export Settings Bundle",
            "Export Backup",
            "Passphrase (at least 8 characters)",
        )
    } else {
        (
            "Import Settings Bundle",
            "Import Backup",
            "Enter backup passphrase",
        )
    };
    PluginActionOutcome::PushForm {
        title: title.into(),
        submit_label: submit_label.into(),
        fields: vec![
            FormField {
                id: "path".into(),
                label: "Backup File Path".into(),
                placeholder: default_bundle_path(),
                kind: FormFieldKind::Text,
                value: default_bundle_path(),
                required: true,
            },
            FormField {
                id: "passphrase".into(),
                label: "Passphrase".into(),
                placeholder: pass_placeholder.into(),
                kind: FormFieldKind::Password,
                value: String::new(),
                required: true,
            },
        ],
    }
}

impl BuiltinPlugin for SettingsSync {
    fn manifest(&self) -> PluginManifest {
        let mut commands: Vec<CommandContribution> = GIT_COMMANDS
            .iter()
            .map(|&(id, title, subtitle)| CommandContribution {
                id: id.into(),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                mode: CommandMode::NoView,
                keywords: vec!["sync".into(), "git".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            })
            .collect();
        commands.extend(
            BUNDLE_COMMANDS
                .iter()
                .map(|&(id, title, subtitle)| CommandContribution {
                    id: id.into(),
                    title: title.into(),
                    subtitle: Some(subtitle.into()),
                    mode: CommandMode::View,
                    keywords: vec![
                        "sync".into(),
                        "backup".into(),
                        "bundle".into(),
                        "encrypted".into(),
                    ],
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                }),
        );
        builtin_manifest(
            ID,
            "Settings Sync & Backup",
            "Manually sync portable preferences or export/import encrypted backup bundles",
            commands,
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut items: Vec<CatalogEntry> = GIT_COMMANDS
            .iter()
            .map(|&(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new(ID, id),
                plugin_id: PluginId::new(ID),
                title: title.into(),
                subtitle: Some(if self.repo.is_some() { subtitle } else { SETUP }.into()),
                keywords: vec!["sync".into(), "git".into()],
                category: "Command".into(),
                priority: 5,
                icon: IconSpec::Symbol("arrow.triangle.2.circlepath".into()),
                actions: vec![ActionNode {
                    id: ActionId(id.into()),
                    title: title.into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect();
        items.extend(
            BUNDLE_COMMANDS
                .iter()
                .map(|&(id, title, subtitle)| CatalogEntry {
                    stable_key: StableCommandKey::new(ID, id),
                    plugin_id: PluginId::new(ID),
                    title: title.into(),
                    subtitle: Some(subtitle.into()),
                    keywords: vec![
                        "sync".into(),
                        "backup".into(),
                        "bundle".into(),
                        "encrypted".into(),
                    ],
                    category: "Command".into(),
                    priority: 6,
                    icon: IconSpec::Symbol("lock.shield".into()),
                    actions: vec![ActionNode {
                        id: ActionId(id.into()),
                        title: title.into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                    payload: BTreeMap::new(),
                }),
        );
        for item in &mut items {
            if item.stable_key.as_str().ends_with("-bundle") {
                item.actions.push(settings::action(
                    "bundle-info",
                    "View Backup Contents Guide",
                ));
            } else {
                item.actions
                    .push(settings::action("preview-sync", "Preview Local Sync Data"));
                item.actions.push(settings::action(
                    "configure",
                    "Configure Git Sync in Config File",
                ));
            }
        }
        items
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session locked".into());
        }
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if action == "bundle-info"
            && BUNDLE_COMMANDS
                .iter()
                .any(|c| key == &StableCommandKey::new(ID, c.0))
        {
            return PluginActionOutcome::PushDetail {
                title: "Encrypted Settings Backup".into(),
                markdown: "A backup can include your configuration, snippets, favorites and workspaces. Keep the passphrase separate from the archive. Restoring a backup can replace local data.".into(),
                metadata: vec![("Default file".into(), default_bundle_path())],
            };
        }
        if GIT_COMMANDS
            .iter()
            .any(|c| key == &StableCommandKey::new(ID, c.0))
        {
            if action == "configure" {
                return settings::open_config();
            }
            if action == "preview-sync" {
                let mut markdown =
                    String::from("Local data selected for Git sync. Remote changes are not shown.");
                if self.includes("config") {
                    match &self.local {
                        Ok(local) => {
                            markdown.push_str(&format!("\n\n```toml\n{}\n```", encode(local)))
                        }
                        Err(err) => return PluginActionOutcome::Error(err.clone()),
                    }
                }
                let scopes = ["config", "snippets", "workspaces", "favorites"]
                    .into_iter()
                    .filter(|scope| self.includes(scope))
                    .collect::<Vec<_>>();
                return PluginActionOutcome::PushDetail {
                    title: "Local Git Sync Preview".into(),
                    markdown,
                    metadata: vec![
                        (
                            "Included".into(),
                            if scopes.is_empty() {
                                "None".into()
                            } else {
                                scopes.join(", ")
                            },
                        ),
                        (
                            "Repository".into(),
                            self.repo
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "Not configured".into()),
                        ),
                    ],
                };
            }
        }
        if key == &StableCommandKey::new(ID, "export-bundle") && action == "export-bundle" {
            return bundle_form(true);
        }
        if key == &StableCommandKey::new(ID, "import-bundle") && action == "import-bundle" {
            return bundle_form(false);
        }
        if !GIT_COMMANDS.iter().any(|c| c.0 == action) || key != &StableCommandKey::new(ID, action)
        {
            return PluginActionOutcome::Error("Unknown settings sync action".into());
        }
        self.run(action, cancelled)
            .unwrap_or_else(PluginActionOutcome::Error)
    }

    fn submit_form(
        &self,
        stable_key: &StableCommandKey,
        values: &BTreeMap<String, String>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session locked".into());
        }
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        let is_export = match stable_key.as_str() {
            "builtin.sync:export-bundle" => true,
            "builtin.sync:import-bundle" => false,
            _ => return PluginActionOutcome::Error("Unknown settings sync form".into()),
        };
        let path = values.get("path").map(String::as_str).unwrap_or("");
        let passphrase = values.get("passphrase").map(String::as_str).unwrap_or("");
        if let Err(errors) = validate_bundle_form(path, passphrase, is_export) {
            return PluginActionOutcome::FormValidationErrors(errors);
        }
        let paths = match self.resolved_bundle_paths() {
            Ok(p) => p,
            Err(err) => return PluginActionOutcome::Error(err),
        };
        if is_export {
            match bundle::export_bundle(path, passphrase, &paths, cancelled) {
                Ok(_) => PluginActionOutcome::Done {
                    hide_overlay: false,
                    hud: Some("Encrypted backup exported".into()),
                    toast: None,
                },
                Err(err) => PluginActionOutcome::Error(err),
            }
        } else {
            match bundle::import_bundle(path, passphrase, self.profile, &paths, cancelled) {
                Ok(_) => PluginActionOutcome::ReloadConfig,
                Err(err) => PluginActionOutcome::Error(err),
            }
        }
    }
}

// Only constrained scalars. Never serialize arbitrary strings, comments, URLs,
// plugin preferences, aliases, paths, snippets, clipboard or database contents.
type Settings = BTreeMap<(&'static str, &'static str), Value>;

fn portable(config: &AeroCastConfig) -> Result<Settings, String> {
    let g = &config.general;
    let s = &config.search;
    if !matches!(
        g.theme.as_str(),
        "dark" | "light" | "system" | "auto" | "forest" | "plum"
    ) || !(5..=200).contains(&s.max_results)
        || cast_calc::currency::lookup(&s.default_currency).is_none()
    {
        return Err("Unsupported theme, search limit or currency for settings sync".into());
    }
    Ok(BTreeMap::from([
        (("general", "theme"), Value::String(g.theme.clone())),
        (
            ("general", "dismiss-on-blur"),
            Value::Boolean(g.dismiss_on_blur),
        ),
        (
            ("general", "clear-query-after-hide-secs"),
            Value::Integer(
                g.clear_query_after_hide_secs
                    .try_into()
                    .map_err(|_| "Invalid clear delay")?,
            ),
        ),
        (
            ("search", "default-currency"),
            Value::String(s.default_currency.clone()),
        ),
        (
            ("search", "max-results"),
            Value::Integer(s.max_results as i64),
        ),
        (
            ("search", "show-calculator"),
            Value::Boolean(s.show_calculator),
        ),
    ]))
}

fn encode(settings: &Settings) -> String {
    let mut doc = DocumentMut::new();
    doc["config-version"] = toml_edit::value(1);
    for (&(section, key), value) in settings {
        doc.entry(section).or_insert(Item::Table(Table::new()))[key] = scalar(value);
    }
    doc.to_string()
}

fn scalar(value: &Value) -> Item {
    match value {
        Value::Integer(v) => toml_edit::value(*v),
        Value::Boolean(v) => toml_edit::value(*v),
        Value::String(v) => toml_edit::value(v.clone()),
        _ => unreachable!("portable settings are scalars"),
    }
}

fn decode(raw: &str, profile: OsProfile) -> Result<Settings, String> {
    let invalid = "Unexpected Git settings format; review the aerocast-settings branch";
    let config = AeroCastConfig::parse_for_profile(raw, profile).map_err(|_| invalid)?;
    let values = portable(&config)?;
    // Refuse to replace even comments or unrecognized future fields.
    if encode(&values) != raw {
        return Err(invalid.into());
    }
    Ok(values)
}

fn merge(
    doc: &mut DocumentMut,
    profile: OsProfile,
    local: &Settings,
    base: Option<&Settings>,
    remote: &Settings,
) -> Result<(), String> {
    let current = AeroCastConfig::parse_for_profile(&doc.to_string(), profile)
        .map_err(|_| "Check your local configuration")?;
    if portable(&current)? != *local {
        return Err("Local settings changed; reload and retry".into());
    }
    let mut merged = doc.clone();
    for (&(section, key), incoming) in remote {
        let field = (section, key);
        if local[&field] == *incoming || base.is_some_and(|b| b[&field] == *incoming) {
            continue;
        }
        if doc
            .get("os")
            .and_then(|os| os.get(profile.family()))
            .and_then(|family| family.get(section))
            .and_then(|s| s.get(key))
            .is_some()
        {
            return Err(format!(
                "Resolve the OS override for {section}.{key} before importing"
            ));
        }
        let existing = doc.get(section).and_then(|s| s.get(key));
        if base.map_or(existing.is_some(), |b| b[&field] != local[&field]) {
            return Err(format!(
                "Conflict: {section}.{key} (local {}, Git {incoming}). Match this value on one side and retry.",
                local[&field]
            ));
        }
        let table = merged
            .entry(section)
            .or_insert(Item::Table(Table::new()))
            .as_table_mut()
            .ok_or("Resolve inline settings tables before importing")?;
        let mut item = scalar(incoming);
        if let Some(old) = existing {
            let old = old
                .as_value()
                .ok_or("Unexpected local settings structure")?;
            let matches_current = match &local[&field] {
                Value::Integer(v) => old.as_integer() == Some(*v),
                Value::Boolean(v) => old.as_bool() == Some(*v),
                Value::String(v) => old.as_str() == Some(v.as_str()),
                _ => false,
            };
            if !matches_current {
                return Err(format!("Check local {section}.{key} before importing"));
            }
            *item.as_value_mut().unwrap().decor_mut() = old.decor().clone();
        }
        table[key] = item;
    }
    *doc = merged;
    Ok(())
}

/// Run the same backup operation as the launcher, accepting CLI-relative paths.
pub fn run_backup(
    path: &str,
    config: &Path,
    passphrase: &str,
    export: bool,
) -> Result<String, String> {
    let mut paths = bundle::BundlePaths::resolve("~/.config/aerocast/snippets.toml")?;
    paths.config_path = std::path::absolute(config).map_err(|e| e.to_string())?;
    let path = if path.starts_with("~/") || path.trim().is_empty() {
        path.to_owned()
    } else {
        std::path::absolute(path)
            .map_err(|e| e.to_string())?
            .into_os_string()
            .into_string()
            .map_err(|_| "Invalid backup path")?
    };
    if export {
        bundle::export_bundle(&path, passphrase, &paths, &|| false)
    } else {
        bundle::import_bundle(
            &path,
            passphrase,
            OsProfile::current_default(),
            &paths,
            &|| false,
        )
    }
}

fn config_path() -> Result<PathBuf, String> {
    std::env::var_os("AEROCAST_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|dir| dir.join(".aerocast.toml")))
        .ok_or_else(|| "Cannot locate AeroCast configuration".into())
}

fn verify_local_at(path: &Path, profile: OsProfile, local: &Settings) -> Result<(), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("Cannot read configuration: {error}")),
    };
    let current = AeroCastConfig::parse_for_profile(&raw, profile)
        .map_err(|_| "Check your local configuration".to_string())?;
    if portable(&current)? != *local {
        return Err("Local settings changed; reload and retry".into());
    }
    Ok(())
}

fn looks_like_secret_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    [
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
    .any(|needle| lower.contains(needle))
}

fn contains_private_key_material(text: &str) -> bool {
    text.contains("PRIVATE KEY-----")
}

fn validate_git_snippets(src: &str) -> Result<(), String> {
    bundle::validate_snippets_toml(src)?;
    if src.len() as u64 > MAX_EXTRA_GIT_BYTES {
        return Err("Snippets exceed 512 KiB Git sync limit".into());
    }
    if contains_private_key_material(src) {
        return Err("Refusing to sync private key material in snippets".into());
    }
    let parsed: toml::Value = toml::from_str(src).map_err(|_| "Invalid snippets TOML")?;
    if let Some(items) = parsed.get("snippets").and_then(|v| v.as_array()) {
        for item in items {
            let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if looks_like_secret_label(id) || looks_like_secret_label(name) {
                return Err(format!(
                    "Refusing to sync secret-named snippet '{id}' to Git"
                ));
            }
        }
    }
    Ok(())
}

fn validate_git_workspaces(workspaces: &BTreeMap<String, String>) -> Result<String, String> {
    if workspaces.len() > bundle::MAX_WORKSPACES {
        return Err("Too many workspaces".into());
    }
    for (name, content) in workspaces {
        bundle::validate_workspace_json(name, content)?;
        if looks_like_secret_label(name) || contains_private_key_material(content) {
            return Err(format!(
                "Refusing to sync secret-looking workspace '{name}' to Git"
            ));
        }
        let val: serde_json::Value =
            serde_json::from_str(content).map_err(|_| "Invalid workspace JSON")?;
        if let Some(urls) = val.get("urls").and_then(|v| v.as_array()) {
            for raw_url in urls.iter().filter_map(|v| v.as_str()) {
                let parsed = url::Url::parse(raw_url)
                    .map_err(|_| "Invalid URL in workspace for Git sync")?;
                if !matches!(parsed.scheme(), "http" | "https")
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                {
                    return Err("Refusing to sync workspace URL with credentials to Git".into());
                }
                for (k, _) in parsed.query_pairs() {
                    if looks_like_secret_label(&k) {
                        return Err(
                            "Refusing to sync workspace URL with secret query parameter to Git"
                                .into(),
                        );
                    }
                }
            }
        }
    }
    let serialized =
        serde_json::to_string(workspaces).map_err(|_| "Cannot serialize workspaces")?;
    if serialized.len() as u64 > MAX_EXTRA_GIT_BYTES {
        return Err("Workspaces exceed 512 KiB Git sync limit".into());
    }
    Ok(serialized)
}

fn run_extra_git(
    repo_path: &Path,
    args: &[&str],
    input: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    let failure = format!("Git {} failed for synced artifacts", args[0]);
    let mut cmd = Command::new("git");
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        cmd.env_remove(key);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd
        .current_dir(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_AUTHOR_NAME", "AeroCast")
        .env("GIT_AUTHOR_EMAIL", "settings@aerocast.invalid")
        .env("GIT_COMMITTER_NAME", "AeroCast")
        .env("GIT_COMMITTER_EMAIL", "settings@aerocast.invalid")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "push.gpgSign=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "transfer.fsckObjects=true",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if cancelled() {
        return Err("Cancelled".into());
    }
    let mut process = child
        .spawn()
        .map_err(|_| "Cannot start Git; check installation and repository".to_string())?;
    #[cfg(unix)]
    let group = rustix::process::Pid::from_raw(process.id() as i32);
    let stdout = process.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut output = String::new();
        stdout
            .take(MAX_EXTRA_GIT_BYTES + 1)
            .read_to_string(&mut output)
            .map(|_| output)
    });
    let start = Instant::now();
    let result = (|| {
        process
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .map_err(|_| failure.clone())?;
        loop {
            if cancelled() {
                return Err("Cancelled".into());
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err("Git timed out".into());
            }
            if let Some(status) = process.try_wait().map_err(|_| failure.clone())? {
                if !status.success() {
                    return Err(failure.clone());
                }
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if let Err(error) = result {
        #[cfg(unix)]
        if let Some(group) = group {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = process.kill();
        let _ = process.wait();
        let _ = reader.join();
        return Err(error);
    }
    let output = reader
        .join()
        .map_err(|_| failure.clone())?
        .map_err(|_| failure)?;
    if output.len() as u64 > MAX_EXTRA_GIT_BYTES {
        return Err("Oversized Git sync artifact".into());
    }
    Ok(output)
}

fn extra_oid(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if !matches!(id.len(), 40 | 64) || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid Git object ID".into());
    }
    Ok(id.into())
}

fn fetch_extra_branch(
    repo_path: &Path,
    branch: &str,
    remote_ref: &str,
    filename: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<(String, String)>, String> {
    let listing = run_extra_git(
        repo_path,
        &["ls-remote", "--refs", "origin", branch],
        "",
        cancelled,
    )?;
    let mut matched = None;
    for line in listing.lines().filter(|l| !l.trim().is_empty()) {
        let (raw_oid, raw_ref) = line.split_once('\t').ok_or("Invalid Git listing")?;
        if raw_ref.trim() == branch {
            let commit = extra_oid(raw_oid)?;
            if matched.replace(commit).is_some() {
                return Err("Ambiguous remote branch".into());
            }
        }
    }
    if matched.is_none() {
        return Ok(None);
    }
    let refspec = format!("+{branch}:{remote_ref}");
    run_extra_git(
        repo_path,
        &[
            "fetch",
            "--no-tags",
            "--no-prune",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "origin",
            &refspec,
        ],
        "",
        cancelled,
    )?;
    let commit = extra_oid(&run_extra_git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{remote_ref}^{{commit}}"),
        ],
        "",
        cancelled,
    )?)?;
    let tree = run_extra_git(repo_path, &["ls-tree", &commit], "", cancelled)?;
    let suffix = format!("\t{filename}\n");
    let blob = tree
        .strip_prefix("100644 blob ")
        .and_then(|s| s.strip_suffix(&suffix))
        .ok_or_else(|| format!("Expected only {filename} on synced Git branch"))?;
    let blob_id = extra_oid(blob)?;
    let content = run_extra_git(repo_path, &["cat-file", "blob", &blob_id], "", cancelled)?;
    Ok(Some((commit, content)))
}

fn publish_extra_branch(
    repo_path: &Path,
    branch: &str,
    filename: &str,
    content: &str,
    parent: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let blob = extra_oid(&run_extra_git(
        repo_path,
        &["hash-object", "-w", "--stdin"],
        content,
        cancelled,
    )?)?;
    let tree = extra_oid(&run_extra_git(
        repo_path,
        &["mktree"],
        &format!("100644 blob {blob}\t{filename}\n"),
        cancelled,
    )?)?;
    let mut args = vec!["commit-tree", &tree, "-m", "Sync AeroCast portable data"];
    if let Some(p) = parent {
        args.extend(["-p", p]);
    }
    let commit = extra_oid(&run_extra_git(repo_path, &args, "", cancelled)?)?;
    run_extra_git(
        repo_path,
        &[
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "origin",
            &format!("{commit}:{branch}"),
        ],
        "",
        cancelled,
    )?;
    Ok(())
}

fn git_favorites(keys: &[String]) -> Result<String, String> {
    bundle::validate_favorites(keys)?;
    if keys.iter().any(|key| {
        !key.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
    }) {
        return Err("Only portable favorite command IDs can be synced to Git".into());
    }
    let json = serde_json::to_string(keys).map_err(|_| "Cannot serialize favorites")?;
    if json.len() as u64 > MAX_EXTRA_GIT_BYTES {
        return Err("Favorites exceed 512 KiB Git sync limit".into());
    }
    Ok(json)
}

#[derive(Default)]
struct ExtraPlan {
    writes: Vec<(PathBuf, String)>,
    favorites: Option<Vec<String>>,
    pushes: Vec<ExtraPush>,
}

struct ExtraPush {
    branch: &'static str,
    filename: &'static str,
    text: String,
    parent: Option<String>,
}

impl SettingsSync {
    fn includes(&self, scope: &str) -> bool {
        self.include.iter().any(|s| s.eq_ignore_ascii_case(scope))
    }

    fn resolved_bundle_paths(&self) -> Result<bundle::BundlePaths, String> {
        #[cfg(test)]
        if let Some(paths) = &self.bundle_paths {
            return Ok(paths.clone());
        }
        bundle::BundlePaths::resolve(&self.snippets_file)
    }

    fn verify_local_unchanged(&self, local: &Settings) -> Result<(), String> {
        #[cfg(test)]
        let path = match &self.config_path {
            Some(path) => path.clone(),
            None => config_path()?,
        };
        #[cfg(not(test))]
        let path = config_path()?;
        verify_local_at(&path, self.profile, local)
    }

    fn plan_extra_scopes(
        &self,
        repo_path: &Path,
        action: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ExtraPlan, String> {
        let mut plan = ExtraPlan::default();
        let paths = self.resolved_bundle_paths()?;

        // Without a common baseline, differing nonempty snapshots are ambiguous.
        // Check every selected scope before publishing or replacing anything.
        for (scope, branch, reference, filename) in [
            (
                "snippets",
                SNIPPETS_BRANCH,
                SNIPPETS_REMOTE,
                "snippets.toml",
            ),
            (
                "favorites",
                FAVORITES_BRANCH,
                FAVORITES_REMOTE,
                "favorites.json",
            ),
        ] {
            if !self.includes(scope) {
                continue;
            }
            let local = if scope == "snippets" {
                let text = bundle::read_regular_text_bounded(
                    &paths.snippets_path,
                    bundle::MAX_SNIPPETS_BYTES,
                )?;
                if let Some(text) = &text {
                    validate_git_snippets(text)?;
                }
                text
            } else {
                let keys = bundle::load_favorites(&paths)?;
                if keys.is_empty() && action != "export" {
                    None
                } else {
                    Some(git_favorites(&keys)?)
                }
            };
            let remote = fetch_extra_branch(repo_path, branch, reference, filename, cancelled)?;
            let mut keys = Vec::new();
            let incoming = match &remote {
                Some((_, text)) if scope == "snippets" => {
                    validate_git_snippets(text)?;
                    Some(text.clone())
                }
                Some((_, json)) => {
                    keys = serde_json::from_str(json)
                        .map_err(|_| "Invalid favorites on Git branch")?;
                    Some(git_favorites(&keys)?)
                }
                None => None,
            };
            if local == incoming || (scope == "favorites" && local.is_none() && keys.is_empty()) {
                continue;
            }
            if action == "sync" && local.is_some() && incoming.is_some() {
                return Err(format!(
                    "Git conflict in {scope}; choose Import or Export to resolve"
                ));
            }
            if action != "export"
                && let Some(text) = incoming
            {
                if scope == "snippets" {
                    plan.writes.push((paths.snippets_path.clone(), text));
                } else {
                    plan.favorites = Some(keys);
                }
            } else if action != "import"
                && let Some(text) = local
            {
                plan.pushes.push(ExtraPush {
                    branch,
                    filename,
                    text,
                    parent: remote.map(|r| r.0),
                });
            }
        }
        if self.includes("workspaces") {
            let local = bundle::collect_workspaces(&paths.workspaces_dir)?;
            validate_git_workspaces(&local)?;
            let remote = fetch_extra_branch(
                repo_path,
                WORKSPACES_BRANCH,
                WORKSPACES_REMOTE,
                "workspaces.json",
                cancelled,
            )?;
            let incoming: BTreeMap<String, String> = match &remote {
                Some((_, json)) => serde_json::from_str(json)
                    .map_err(|_| "Invalid workspaces JSON on Git branch")?,
                None => BTreeMap::new(),
            };
            validate_git_workspaces(&incoming)?;
            let mut merged = local.clone();
            if action != "export" {
                for (name, content) in &incoming {
                    match local.get(name) {
                        Some(old) if old == content => continue,
                        Some(_) if action == "sync" => {
                            return Err(format!(
                                "Git conflict in workspace '{name}'; choose Import or Export to resolve"
                            ));
                        }
                        _ => (),
                    }
                    plan.writes.push((
                        paths.workspaces_dir.join(format!("{name}.json")),
                        content.clone(),
                    ));
                    merged.insert(name.clone(), content.clone());
                }
            }
            if action != "import" && !merged.is_empty() && merged != incoming {
                plan.pushes.push(ExtraPush {
                    branch: WORKSPACES_BRANCH,
                    filename: "workspaces.json",
                    text: validate_git_workspaces(&merged)?,
                    parent: remote.map(|r| r.0),
                });
            }
        }
        Ok(plan)
    }

    fn run(
        &self,
        action: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PluginActionOutcome, String> {
        if self.backend.is_session_locked() {
            return Err("Session locked".into());
        }
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK
            .try_lock()
            .map_err(|_| "Settings sync already running")?;
        let repo_path = self.repo.as_deref().ok_or(SETUP)?;
        let repo = git::Repo::open(repo_path, cancelled)?;

        let sync_config = self.includes("config");
        let sync_extras =
            self.includes("snippets") || self.includes("workspaces") || self.includes("favorites");
        if !sync_config && !sync_extras {
            return Err(
                "Nothing configured in sync.include (expected config, snippets, favorites, or workspaces)"
                    .into(),
            );
        }

        let plan = if sync_extras {
            self.plan_extra_scopes(repo_path, action, cancelled)?
        } else {
            ExtraPlan::default()
        };
        let mut config_outcome: Option<PluginActionOutcome> = None;
        if sync_config {
            let local = self.local.clone()?;
            let base = repo.baseline()?;
            let head = repo.fetch()?;
            if base.is_some() && head.is_none() {
                return Err(
                    "Remote settings branch was removed; review origin before syncing".into(),
                );
            }
            if action == "import" && head.is_none() {
                return Err("No settings on origin; export from the source device first".into());
            }
            if let Some(commit) = &head {
                let remote = decode(&repo.snapshot(commit)?, self.profile)?;
                if let Some(previous) = &base {
                    repo.require_ancestor(previous, commit)?;
                }
                if remote != local && head != base {
                    if action == "export" {
                        return Err("Git has new settings. Import or sync before exporting".into());
                    }
                    let previous = base
                        .as_ref()
                        .map(|id| decode(&repo.snapshot(id)?, self.profile))
                        .transpose()?;
                    let mut merged = local.clone();
                    let outcome = super::edit_config(|doc| {
                        if cancelled() {
                            return Err("Cancelled".into());
                        }
                        merge(doc, self.profile, &local, previous.as_ref(), &remote)?;
                        let result =
                            AeroCastConfig::parse_for_profile(&doc.to_string(), self.profile)
                                .map_err(|_| "Invalid merged configuration")?;
                        merged = portable(&result)?;
                        Ok(())
                    });
                    if matches!(outcome, PluginActionOutcome::ReloadConfig) {
                        // Save first: a conflict or failed atomic write must never publish.
                        if let Err(error) = repo.remember(commit, base.as_deref()) {
                            tracing::warn!(
                                "Settings imported; failed to record Git baseline: {error}"
                            );
                            return Ok(PluginActionOutcome::Error(format!(
                                "Local settings were updated from Git, but recording the sync baseline failed. Reload and retry sync: {error}"
                            )));
                        }
                        if action == "sync" && merged != remote {
                            let published = repo
                                .publish(&encode(&merged), Some(commit))
                                .and_then(|id| repo.remember(&id, Some(commit)));
                            if let Err(error) = published {
                                tracing::warn!(
                                    "Settings imported; failed to push merged settings: {error}"
                                );
                                return Ok(PluginActionOutcome::Error(format!(
                                    "Local settings were updated from Git, but pushing merged settings failed. Reload and retry sync: {error}"
                                )));
                            }
                        }
                    }
                    config_outcome = Some(outcome);
                } else if remote == local || action == "import" {
                    if action != "import" {
                        self.verify_local_unchanged(&local)?;
                    }
                    if head != base {
                        repo.remember(commit, base.as_deref())?;
                    }
                    config_outcome = Some(done("No incoming settings changes"));
                }
            }
            if config_outcome.is_none() {
                self.verify_local_unchanged(&local)?;
                let id = repo.publish(&encode(&local), head.as_deref())?;
                repo.remember(&id, base.as_deref())?;
                config_outcome = Some(done("Exported settings to Git"));
            }
        }

        if let Some(PluginActionOutcome::Error(err)) = config_outcome {
            return Ok(PluginActionOutcome::Error(err));
        }

        let extras_reloaded = !plan.writes.is_empty() || plan.favorites.is_some();
        if extras_reloaded {
            let paths = self.resolved_bundle_paths()?;
            // A fetch can outlive a local edit. Two-way writes are additions
            // only, so a newly occupied target is a conflict too.
            if action == "sync"
                && (plan.writes.iter().any(|(path, _)| path.exists())
                    || plan.favorites.is_some() && !bundle::load_favorites(&paths)?.is_empty())
            {
                return Err("Local data changed during Git sync; reload and retry".into());
            }
            let files = plan
                .writes
                .iter()
                .map(|(path, text)| (path.clone(), text.as_bytes()))
                .collect();
            bundle::restore_files(files, cancelled, || {
                if let Some(keys) = &plan.favorites {
                    bundle::save_favorites(&paths, keys)?;
                }
                Ok(())
            })?;
        }
        for push in plan.pushes {
            publish_extra_branch(
                repo_path,
                push.branch,
                push.filename,
                &push.text,
                push.parent.as_deref(),
                cancelled,
            )?;
        }

        if extras_reloaded || matches!(config_outcome, Some(PluginActionOutcome::ReloadConfig)) {
            return Ok(PluginActionOutcome::ReloadConfig);
        }
        Ok(config_outcome.unwrap_or_else(|| done("Synced portable data with Git")))
    }
}

fn done(message: &str) -> PluginActionOutcome {
    PluginActionOutcome::Done {
        hide_overlay: false,
        hud: None,
        toast: Some(message.into()),
    }
}
