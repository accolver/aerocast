use super::*;
use cast_config::ScriptsConfig;
use cast_script::{ScriptMetadata, SecretString};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

#[cfg(windows)]
mod job;
#[cfg(any(windows, test))]
pub(super) mod windows;

pub const ID: &str = "builtin.scripts";
type Payload = BTreeMap<String, String>;

pub(super) fn expand_path(raw: &str) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    expand_tilde(raw)
}

fn script_root(raw: &str) -> Option<PathBuf> {
    let root = expand_path(raw);
    #[cfg(windows)]
    if !windows::local_path(&root) {
        return None;
    }
    root.canonicalize().ok()
}

fn inspect(path: &Path) -> Option<(ScriptMetadata, String)> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        use std::os::unix::fs::PermissionsExt;
        // Don't block the indexer if a file is replaced with a FIFO before open.
        let file = std::fs::File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .ok()?,
        );
        let stat = file.metadata().ok()?;
        if !stat.is_file() || stat.permissions().mode() & 0o111 == 0 {
            return None;
        }
        file
    };
    #[cfg(windows)]
    let file = windows::open_file(path).ok()?;
    #[cfg(not(any(unix, windows)))]
    let file = std::fs::File::open(path).ok()?;
    const MAX: u64 = 4 * 1024 * 1024;
    let mut source = String::new();
    file.take(MAX + 1).read_to_string(&mut source).ok()?;
    if source.len() as u64 > MAX {
        return None;
    }
    let meta = parse_script_header(&source).ok()?;
    #[cfg(windows)]
    store::check_managed_script(path, &source)?;
    #[cfg(windows)]
    let meta = windows::manual_script(path, meta)?;
    Some((meta, blake3::hash(source.as_bytes()).to_hex().to_string()))
}

pub fn metadata(payload: &Payload) -> Option<ScriptMetadata> {
    serde_json::from_str(payload.get("schema")?).ok()
}

#[cfg(all(test, unix))]
#[test]
fn script_actions_revalidate_before_handoff() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test");
    std::fs::write(&file, "#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title Test\n# @raycast.mode compact\nexit 0\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Macos);
    config.scripts.directories = vec![dir.path().display().to_string()];
    let plugin = ScriptsPlugin { config };
    let row = plugin.root_items().pop().unwrap();
    let execute = |id| plugin.execute(&row.stable_key, id, &row.payload, None);
    assert!(
        row.actions
            .iter()
            .any(|a| a.id.0 == "run-output" && a.destructive == row.actions[0].destructive)
    );
    assert!(
        matches!(execute("reveal"), PluginActionOutcome::OpenTarget { target, .. } if Path::new(&target) == dir.path().canonicalize().unwrap())
    );
    std::fs::write(file, "changed").unwrap();
    for id in ["copy-path", "reveal", "editor"] {
        assert!(matches!(execute(id), PluginActionOutcome::Error(_)));
    }
}

/// Tier-1 Adapter Plugin: `builtin.scripts` (Raycast `@raycast.schemaVersion 1` Script Commands)
pub struct ScriptsPlugin {
    pub(super) config: AeroCastConfig,
}

fn script_actions(meta: &ScriptMetadata) -> Vec<ActionNode> {
    let action = |id: &str, title: &str| ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: (id == "run").then(|| "Enter".into()),
        destructive: matches!(id, "run" | "run-output") && meta.needs_confirmation,
        section: None,
    };
    let mut actions = vec![action("run", "Run Script")];
    if meta.mode != ScriptMode::FullOutput
        && !meta.arguments.iter().any(|a| a.arg_type == "password")
    {
        actions.push(action("run-output", "Run and Show Full Output"));
    }
    actions.extend([
        action("editor", "Edit Script"),
        action("reveal", "Reveal Script in File Manager"),
        action("copy-path", "Copy Script Path"),
    ]);
    actions
}

impl BuiltinPlugin for ScriptsPlugin {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            "builtin.scripts",
            "Raycast Script Commands",
            "Indexes and runs @raycast.schemaVersion 1 scripts with zero shell interpolation",
            vec![CommandContribution {
                id: "index".into(),
                title: "Script Commands".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["script".into(), "bash".into(), "python".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        );
        manifest.capabilities.clipboard_write = true;
        #[cfg(windows)]
        if let Some(editor) = windows::editor() {
            manifest.capabilities.exec_binaries.push(editor);
        }
        #[cfg(not(windows))]
        manifest
            .capabilities
            .exec_binaries
            .push(repositories::Launchers::new(&self.config).programs()[0].clone());
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut items = BTreeMap::new();
        if !cfg!(any(unix, windows)) {
            return vec![];
        }
        for root in &self.config.scripts.directories {
            let Some(dir) = script_root(root) else {
                continue;
            };
            let Ok(files) = dir.read_dir() else { continue };
            for file in files.flatten() {
                let path = file.path();
                let Some((meta, digest)) = inspect(&path) else {
                    continue;
                };
                let Some(path) = path.to_str() else { continue };
                let key = StableCommandKey::new(ID, path);
                let payload = BTreeMap::from([
                    (
                        "schema".into(),
                        serde_json::to_string(&meta).expect("serializable schema"),
                    ),
                    ("path".into(), path.into()),
                    ("digest".into(), digest),
                    (
                        "needs_confirmation".into(),
                        meta.needs_confirmation.to_string(),
                    ),
                ]);
                let actions = script_actions(&meta);
                let icon = meta
                    .icon_dark
                    .or(meta.icon)
                    .filter(|s| s.chars().count() <= 6)
                    .map(IconSpec::Emoji)
                    .unwrap_or_else(|| IconSpec::Symbol("terminal".into()));
                items.insert(
                    key.clone(),
                    CatalogEntry {
                        stable_key: key,
                        plugin_id: PluginId::new(ID),
                        title: meta.title,
                        subtitle: meta.description.or(meta.package_name.clone()),
                        keywords: vec![
                            "script".into(),
                            file.file_name().to_string_lossy().into_owned(),
                            meta.package_name.unwrap_or_default(),
                            meta.author.unwrap_or_default(),
                        ],
                        icon,
                        category: "Script Command".into(),
                        priority: 10,
                        actions,
                        payload,
                    },
                );
            }
        }
        items.into_values().collect()
    }

    fn execute(
        &self,
        _stable_key: &StableCommandKey,
        _action_id: &str,
        payload: &BTreeMap<String, String>,
        fallback_text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(_stable_key, _action_id, payload, fallback_text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &Payload,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if matches!(action, "editor" | "reveal" | "copy-path") {
            let Some((path, parent, _)) = checked_script(&self.config.scripts, key, payload) else {
                return PluginActionOutcome::Error(
                    "Script changed or unavailable; reload config".into(),
                );
            };
            let Some(path) = path
                .to_str()
                .filter(|p| cast_platform::valid_file_search_path(p))
            else {
                return PluginActionOutcome::Error("Invalid script path".into());
            };
            if cancelled() {
                return PluginActionOutcome::Error("Cancelled".into());
            }
            return match action {
                #[cfg(windows)]
                "editor" => {
                    let Some(editor) = windows::editor() else {
                        return PluginActionOutcome::Error("Windows editor unavailable".into());
                    };
                    let mut command = Command::new(editor);
                    command.arg(path);
                    repositories::launch(command)
                }
                #[cfg(not(windows))]
                "editor" => repositories::Launchers::new(&self.config).open("editor", path),
                "reveal" => PluginActionOutcome::OpenTarget {
                    target: parent.display().to_string(),
                    hide_overlay: true,
                },
                _ => PluginActionOutcome::CopyToClipboard {
                    text: path.into(),
                    concealed: false,
                    hud: Some("Script path copied".into()),
                    hide_overlay: true,
                },
            };
        }
        if action != "run" || metadata(payload).is_none_or(|m| m.needs_confirmation) {
            return PluginActionOutcome::Error("Use the launcher to confirm".into());
        }
        run(
            &self.config.scripts,
            key,
            payload,
            &[],
            cancelled,
            &|_, _| {},
        )
    }
}

fn checked_script<'a>(
    config: &ScriptsConfig,
    key: &StableCommandKey,
    payload: &'a Payload,
) -> Option<(&'a Path, &'a Path, ScriptMetadata)> {
    let path = payload.get("path")?;
    if !cfg!(any(unix, windows)) || key != &StableCommandKey::new(ID, path) {
        return None;
    }
    let path = Path::new(path);
    let parent = path.parent()?;
    if !config
        .directories
        .iter()
        .any(|root| script_root(root).as_deref() == Some(parent))
    {
        return None;
    }
    let (meta, digest) = inspect(path)?;
    if payload.get("digest") != Some(&digest) || metadata(payload).as_ref() != Some(&meta) {
        return None;
    }
    Some((path, parent, meta))
}

/// Called after launcher policy checks. Only the indexed path and schema may run.
pub fn run(
    config: &ScriptsConfig,
    key: &StableCommandKey,
    payload: &Payload,
    values: &[SecretString],
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(bool, &[u8]),
) -> PluginActionOutcome {
    use PluginActionOutcome::*;
    let Some((path, parent, meta)) = checked_script(config, key, payload) else {
        return Error("Script changed or unavailable; reload config".into());
    };
    let args = match meta.argv(values) {
        Ok(a) => a,
        Err((_, e)) => return Error(e.into()),
    };
    let cwd = meta
        .current_directory_path
        .as_deref()
        .map(|p| {
            parent.join(if p == "~" {
                expand_path("~/")
            } else {
                expand_path(p)
            })
        })
        .unwrap_or_else(|| parent.into());
    #[cfg(windows)]
    let mut cmd = match windows::command(path, &cwd) {
        Ok(cmd) => cmd,
        Err(msg) => return Error(msg.into()),
    };
    #[cfg(not(windows))]
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(cwd)
        .args(args.iter().map(SecretString::expose))
        .env("AEROCAST_SCRIPT", "1")
        .env("AEROCAST_SCRIPT_PATH", path)
        .env("AEROCAST_SCRIPT_TITLE", &meta.title)
        .env("AEROCAST_VERSION", env!("CARGO_PKG_VERSION"));
    for var in ["PATH", "HOME", "USER", "LANG", "LC_ALL", "TERM", "TZ"] {
        if let Some(v) = std::env::var_os(var) {
            cmd.env(var, v);
        }
    }
    #[cfg(windows)]
    for var in ["SystemRoot", "USERPROFILE", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    let private = meta.arguments.iter().any(|a| a.arg_type == "password");
    if private {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let timeout = std::time::Duration::from_secs(config.default_timeout_secs.clamp(1, 300));
    let (status, out, err) = match supervise(cmd, timeout, cancelled, private, progress) {
        Ok(result) => result,
        Err(e) => return Error(format!("Script failed: {e}")),
    };
    let stdout = String::from_utf8_lossy(&out);
    let stderr = String::from_utf8_lossy(&err);
    let code = status.code().unwrap_or(-1);
    if meta.mode == ScriptMode::FullOutput
        || payload.get("show_output").is_some_and(|v| v == "true")
    {
        return PushDetail {
            title: format!("{} · Exit {code}", meta.title),
            markdown: if private {
                "Output hidden for password arguments".into()
            } else {
                format!("{stdout}\n{stderr}")
            },
            metadata: vec![("Exit code".into(), code.to_string())],
        };
    }
    if !status.success() {
        return Error(format!(
            "Script exited {code}: {}",
            stderr.trim().chars().take(180).collect::<String>()
        ));
    }
    let silent = meta.mode == ScriptMode::Silent;
    Done {
        hide_overlay: false,
        hud: silent.then(|| "Script completed".into()),
        toast: (!silent).then(|| {
            stdout
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Done")
                .chars()
                .take(180)
                .collect()
        }),
    }
}

// Keep draining beyond the display limit so a full pipe cannot stall the child.
async fn drain(
    pipe: Option<impl tokio::io::AsyncRead + Unpin>,
    private: bool,
    stderr: bool,
    progress: &dyn Fn(bool, &[u8]),
) -> std::io::Result<Vec<u8>> {
    if private {
        return Ok(Vec::new());
    }
    let mut pipe = pipe.ok_or_else(|| std::io::Error::other("missing pipe"))?;
    use tokio::io::AsyncReadExt;
    const LIMIT: usize = 256 * 1024;
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            return Ok(bytes);
        }
        let chunk = &buf[..n.min(LIMIT - bytes.len())];
        if !chunk.is_empty() {
            progress(stderr, chunk);
        }
        bytes.extend_from_slice(chunk);
    }
}

#[cfg(all(test, unix))]
pub(super) fn run_script(
    cmd: Command,
    deadline: std::time::Duration,
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
    supervise(cmd, deadline, cancelled, false, &|_, _| {})
}

fn supervise(
    cmd: Command,
    deadline: std::time::Duration,
    cancelled: &dyn Fn() -> bool,
    private: bool,
    progress: &dyn Fn(bool, &[u8]),
) -> std::io::Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>)> {
    use std::io::Error;
    use tokio::time::{Duration, sleep};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        if cancelled() {
            return Err(Error::other("cancelled"));
        }
        #[cfg(not(windows))]
        let mut cmd = tokio::process::Command::from(cmd);
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(not(windows))]
        let mut child = cmd.kill_on_drop(true).spawn()?;
        #[cfg(windows)]
        let mut child = job::WindowsScriptJob::spawn(cmd.into())?;
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32));
        let stdout=child.stdout.take();
        let stderr=child.stderr.take();
        let result = tokio::select! {
            res = async { tokio::try_join!(child.wait(), drain(stdout,private,false,progress), drain(stderr,private,true,progress)) } => res,
            _ = sleep(deadline) => Err(Error::other("timed out")),
            _ = async { while !cancelled() { sleep(Duration::from_millis(20)).await; } } =>
                Err(Error::other("cancelled")),
        };
        // EOF doesn't prove the group is empty: descendants can redirect
        // both streams. End the group even when the leader succeeded.
        #[cfg(unix)]
        if let Some(group) = group {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        if result.is_err() {
            let _ = tokio::time::timeout(Duration::from_secs(1), child.kill()).await;
        }
        result
    })
}
