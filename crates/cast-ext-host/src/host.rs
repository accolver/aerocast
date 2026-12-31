//! Out-of-process Extension Host supervisor, capability guard, sanitized worker launcher,
//! bounded JSON-RPC transport, and process-group lifecycle manager.

use crate::approval::{Approval, ApprovalStore, ExecutionMode};
use crate::discovery::{DiscoveredExtension, DiscoveryError};
use crate::isolation;
use crate::oauth::{
    DEFAULT_OAUTH_TIMEOUT, LoopbackOAuthServer, generate_pkce, load_tokens, remove_tokens,
    store_tokens,
};
use cast_plugin_api::{
    CapabilitySet, CommandMode, PluginId, PluginManifest, PluginRuntimeHost, PluginRuntimeKind,
};
use cast_protocol::{
    ActionId, FrameId, HudModel, ItemId, PluginRpcToGuest, PluginRpcToHost, QueryGen, SessionId,
    ToastModel, UiIntent, ViewNode,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use url::Url;

const SHIM_MJS: &str = include_str!("../runtime/shim.mjs");
const JSX_MJS: &str = include_str!("../runtime/jsx.mjs");
const LOADER_MJS: &str = include_str!("../runtime/loader.mjs");

/// Maximum single JSON-RPC line length accepted from an extension worker (4 MiB).
pub const MAX_RPC_LINE: usize = 4 * 1024 * 1024;

/// Bounded capacity for host -> guest stdin channel.
const STDIN_CHANNEL_CAP: usize = 128;

/// Bounded capacity for guest -> host event channel.
const EVENT_CHANNEL_CAP: usize = 256;

/// Application metadata returned by `HostBridge` for Raycast's `Application` API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfo {
    pub name: String,
    pub path: String,
    #[serde(default, rename = "bundleId")]
    pub bundle_id: Option<String>,
}

/// Cross-command or intra-extension command launch request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchCommandRequest {
    pub plugin_id: PluginId,
    pub target_extension: Option<String>,
    pub command_name: String,
    pub arguments: BTreeMap<String, String>,
    pub context: Option<serde_json::Value>,
    pub fallback_text: Option<String>,
}

/// Confirmation dialog prompt request from an extension (`confirmAlert`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmAlertRequest {
    pub title: String,
    pub message: Option<String>,
    pub primary_action: Option<String>,
    pub dismiss_action: Option<String>,
    pub destructive: bool,
}

/// Bridge implemented by `cast-daemon` (and mocked in tests) providing privileged OS
/// and storage primitives after `ExtensionHost` enforces default-deny `CapabilitySet` checks.
pub trait HostBridge: Send + Sync {
    fn clipboard_read(&self) -> Result<Option<String>, String>;
    fn clipboard_write(&self, text: &str, concealed: bool) -> Result<(), String>;
    fn clipboard_paste(&self, text: &str) -> Result<(), String>;

    fn storage_get(&self, plugin_id: &PluginId, key: &str) -> Result<Option<String>, String>;
    fn storage_set(
        &self,
        plugin_id: &PluginId,
        key: &str,
        value: &str,
        is_secret: bool,
    ) -> Result<(), String>;
    fn storage_remove(&self, plugin_id: &PluginId, key: &str) -> Result<(), String>;
    fn storage_clear(&self, plugin_id: &PluginId) -> Result<(), String>;
    fn storage_all(&self, plugin_id: &PluginId) -> Result<BTreeMap<String, String>, String>;

    fn open_target(&self, target: &str, application: Option<&str>) -> Result<(), String>;
    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), String>;

    fn selected_text(&self) -> Result<String, String>;
    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, String>;
    fn frontmost_app(&self) -> Result<Option<AppInfo>, String>;
    fn applications(&self) -> Result<Vec<AppInfo>, String>;

    fn launch_command(&self, req: LaunchCommandRequest) -> Result<(), String>;
    fn open_preferences(&self, _plugin_id: &PluginId) -> Result<(), String> {
        Err("extension preferences are unavailable".into())
    }
    fn confirm_alert(&self, req: ConfirmAlertRequest) -> Result<bool, String>;
}

/// Extracted runtime script paths inside the content-addressed private cache directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub dir: PathBuf,
    pub loader: PathBuf,
    pub shim: PathBuf,
    pub jsx: PathBuf,
}

/// Configuration for `ExtensionHost`.
#[derive(Debug, Clone)]
pub struct ExtensionHostConfig {
    pub runtime_cache_dir: PathBuf,
    pub support_base_dir: PathBuf,
    pub node_path: Option<PathBuf>,
    pub bun_path: Option<PathBuf>,
    pub prefer_bun: bool,
    pub appearance: String,
    pub max_idle: Duration,
    /// Unconfigured hosts cannot execute extensions, even with broker grants.
    pub approvals: Option<ApprovalStore>,
    /// V8 old space on Node, sampled resident memory on Linux Bun/stdio.
    /// Neither is a hard process-tree memory limit.
    pub memory_limit_mb: usize,
    pub inline_timeout: Duration,
    pub command_timeout: Duration,
}

impl ExtensionHostConfig {
    pub fn new(runtime_cache_dir: PathBuf, support_base_dir: PathBuf) -> Self {
        Self {
            runtime_cache_dir,
            support_base_dir,
            node_path: None,
            bun_path: None,
            prefer_bun: false,
            appearance: "dark".to_string(),
            max_idle: Duration::from_secs(60),
            approvals: None,
            memory_limit_mb: 64,
            inline_timeout: Duration::from_millis(25),
            command_timeout: Duration::from_secs(30),
        }
    }
}

/// Events emitted by running extension workers toward `cast-daemon` / UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionEvent {
    RenderTree {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        view: ViewNode,
    },
    PushView {
        plugin_id: PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        view: ViewNode,
    },
    PopView {
        plugin_id: PluginId,
        session_id: SessionId,
    },
    PopToRoot {
        plugin_id: PluginId,
        session_id: SessionId,
        clear_search_bar: bool,
    },
    CloseMainWindow {
        plugin_id: PluginId,
        session_id: SessionId,
        clear_root_search: bool,
    },
    ShowToast {
        plugin_id: PluginId,
        toast: ToastModel,
    },
    ShowHud {
        plugin_id: PluginId,
        hud: HudModel,
    },
    CommandComplete {
        plugin_id: PluginId,
    },
    Error {
        plugin_id: PluginId,
        message: String,
    },
    Exited {
        plugin_id: PluginId,
        code: Option<i32>,
    },
}

#[derive(Debug, Error)]
pub enum HostError {
    #[error("Extension {0:?}: {1}. Run `aerocast plugin review <id>`. See docs/extensions.md.")]
    ExecutionDenied(String, String),
    #[error("invalid extension worker resource policy")]
    InvalidPolicy,
    #[error("cannot monitor Bun/stdio worker memory on this system")]
    MemoryPolicyUnavailable,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("discovery error: {0}")]
    Discovery(#[from] DiscoveryError),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported runtime kind: {0:?}")]
    UnsupportedRuntime(PluginRuntimeKind),
    #[error("no JS runtime (node or bun) available")]
    JsRuntimeUnavailable,
    #[error("extension '{0}' is not running")]
    NotRunning(String),
    #[error("failed to send RPC message to extension '{0}'")]
    ChannelClosed(String),
}

struct RunningExtension {
    root: PathBuf,
    approval: Approval,
    stdio_entry: Option<String>,
    grants: CapabilitySet,
    preferences: BTreeMap<String, String>,
    manifest: PluginManifest,
    pid: Option<u32>,
    #[cfg(unix)]
    pgid: Option<rustix::process::Pid>,
    stdin_tx: mpsc::Sender<PluginRpcToGuest>,
    last_activity: Arc<Mutex<Instant>>,
    invocation: tokio::sync::watch::Sender<Option<(SessionId, Instant, Duration)>>,
    reader_task: JoinHandle<()>,
    writer_task: JoinHandle<()>,
    waiter_task: JoinHandle<()>,
}

impl RunningExtension {
    fn touch(&self) {
        if let Ok(mut guard) = self.last_activity.lock() {
            *guard = Instant::now();
        }
    }

    fn idle_duration(&self) -> Duration {
        self.last_activity
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or(Duration::ZERO)
    }

    fn is_alive(&self) -> bool {
        !self.waiter_task.is_finished() && !self.stdin_tx.is_closed()
    }

    fn kill_now(&mut self) {
        #[cfg(unix)]
        if !self.waiter_task.is_finished()
            && let Some(pgid) = self.pgid
        {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
        }
        self.reader_task.abort();
        self.writer_task.abort();
        self.waiter_task.abort();
    }
}

/// Out-of-process extension supervisor managing Node, Bun, and Stdio workers.
pub struct ExtensionHost {
    config: ExtensionHostConfig,
    bridge: Arc<dyn HostBridge>,
    event_tx: mpsc::Sender<ExtensionEvent>,
    workers: HashMap<PluginId, RunningExtension>,
}

impl ExtensionHost {
    /// Creates a new `ExtensionHost` and returns the event receiver for daemon consumption.
    pub fn new(
        config: ExtensionHostConfig,
        bridge: Arc<dyn HostBridge>,
    ) -> (Self, mpsc::Receiver<ExtensionEvent>) {
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAP);
        (
            Self {
                config,
                bridge,
                event_tx,
                workers: HashMap::new(),
            },
            event_rx,
        )
    }

    /// Extracts embedded JS runtime scripts atomically into a content-hashed directory.
    pub fn ensure_runtime_extracted(&self) -> Result<RuntimePaths, HostError> {
        let mut hasher = blake3::Hasher::new();
        hasher.update(SHIM_MJS.as_bytes());
        hasher.update(b"\0");
        hasher.update(JSX_MJS.as_bytes());
        hasher.update(b"\0");
        hasher.update(LOADER_MJS.as_bytes());
        let hash_hex = hasher.finalize().to_hex();
        let dir_name = format!("aerocast-rt-{}", &hash_hex[..16]);

        self.prepare_cache()?;

        let target_dir = self.config.runtime_cache_dir.join(dir_name);
        let paths = RuntimePaths {
            loader: target_dir.join("loader.mjs"),
            shim: target_dir.join("shim.mjs"),
            jsx: target_dir.join("jsx.mjs"),
            dir: target_dir.clone(),
        };

        let valid = || {
            !target_dir.is_symlink()
                && [
                    (&paths.loader, LOADER_MJS),
                    (&paths.shim, SHIM_MJS),
                    (&paths.jsx, JSX_MJS),
                ]
                .iter()
                .all(|(path, expected)| {
                    path.symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == expected.len() as u64)
                        && fs::read(path).is_ok_and(|bytes| bytes == expected.as_bytes())
                })
        };
        if valid() {
            return Ok(paths);
        }

        let mut rand_bytes = [0u8; 8];
        let _ = getrandom::fill(&mut rand_bytes);
        let nonce: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let staging_dir = self
            .config
            .runtime_cache_dir
            .join(format!(".staging-{}-{nonce}", std::process::id()));

        fs::create_dir_all(&staging_dir)?;
        set_private_dir_perms(&staging_dir);

        write_private_file(&staging_dir.join("shim.mjs"), SHIM_MJS)?;
        write_private_file(&staging_dir.join("jsx.mjs"), JSX_MJS)?;
        write_private_file(&staging_dir.join("loader.mjs"), LOADER_MJS)?;

        match fs::rename(&staging_dir, &target_dir) {
            Ok(()) => Ok(paths),
            Err(err) => {
                // Another task/process may have populated the identical content-hashed dir concurrently.
                let _ = fs::remove_dir_all(&staging_dir);
                if valid() {
                    Ok(paths)
                } else {
                    Err(HostError::Io(err))
                }
            }
        }
    }

    /// Prewarms a worker. Multi-command stdio plugins require an explicit invocation.
    pub async fn spawn_extension(
        &mut self,
        ext: &DiscoveredExtension,
        preferences: BTreeMap<String, String>,
        granted_capabilities: CapabilitySet,
    ) -> Result<(), HostError> {
        let command = match ext.manifest.commands.as_slice() {
            [only] => Some(only.id.as_str()),
            _ => None,
        };
        self.spawn_for_command(ext, command, preferences, granted_capabilities)
            .await
    }

    async fn spawn_for_command(
        &mut self,
        ext: &DiscoveredExtension,
        command: Option<&str>,
        preferences: BTreeMap<String, String>,
        granted_capabilities: CapabilitySet,
    ) -> Result<(), HostError> {
        if !matches!(
            ext.manifest.runtime,
            PluginRuntimeKind::NodeCompat | PluginRuntimeKind::Stdio
        ) {
            return Err(HostError::UnsupportedRuntime(ext.manifest.runtime));
        }
        if !(16..=1024).contains(&self.config.memory_limit_mb)
            || self.config.max_idle.is_zero()
            || self.config.inline_timeout.is_zero()
            || self.config.command_timeout.is_zero()
        {
            return Err(HostError::InvalidPolicy);
        }
        let plugin_id = ext.manifest.id.clone();
        let denied = |reason: String| HostError::ExecutionDenied(plugin_id.as_str().into(), reason);
        let approvals = self
            .config
            .approvals
            .clone()
            .ok_or_else(|| denied("Execution approvals unavailable".into()))?;
        // Check before *every* invocation, including reuse. On a failed check a
        // previously running worker must not continue receiving UI messages.
        let (approval, package) = approvals.authorize(ext).map_err(|e| {
            self.terminate(&plugin_id);
            denied(e.to_string())
        })?;
        let isolated = approval.mode == ExecutionMode::Isolated;
        let stdio_entry = if ext.manifest.runtime == PluginRuntimeKind::Stdio {
            Some(
                command
                    .ok_or_else(|| {
                        DiscoveryError::InvalidCommandId("explicit stdio command required".into())
                    })?
                    .to_owned(),
            )
        } else {
            None
        };
        if let Some(existing) = self.workers.get(&plugin_id)
            && existing.is_alive()
            && existing.approval == approval
            && existing.root == ext.root_dir
            && existing.manifest == ext.manifest
            && existing.stdio_entry == stdio_entry
            && existing.grants == granted_capabilities
            && existing.preferences == preferences
            && existing.idle_duration() < self.config.max_idle
        {
            existing.touch();
            return Ok(());
        }
        // Clean up any dead stale entry
        if let Some(mut stale) = self.workers.remove(&plugin_id) {
            stale.kill_now();
        }

        self.prepare_cache()?;
        let (workspace, staged) = package.stage(&self.config.runtime_cache_dir)?;
        let worker_root = if isolated {
            PathBuf::from(isolation::PACKAGE)
        } else {
            runtime_path(staged.root_dir.clone())?
        };
        let worker_path = |path: PathBuf| -> Result<PathBuf, HostError> {
            let relative = path
                .strip_prefix(&staged.root_dir)
                .map_err(|_| HostError::InvalidPolicy)?;
            if isolated {
                Ok(worker_root.join(relative))
            } else {
                runtime_path(path)
            }
        };
        let reader_support = (!isolated)
            .then(|| self.ensure_support_dir(&plugin_id))
            .transpose()?;
        let support_dir = match &reader_support {
            Some(dir) => runtime_path(dir.clone())?,
            None => PathBuf::from(isolation::SUPPORT),
        };
        let assets_dir = staged
            .resolve_assets_dir()
            .map(worker_path)
            .transpose()?
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        // Resolve exclusively from the copy that matched the approval.
        let mut entrypoints_map: BTreeMap<String, String> = BTreeMap::new();
        let mut modes_map: BTreeMap<String, String> = BTreeMap::new();
        for cmd_spec in &ext.manifest.commands {
            match staged.resolve_command_entrypoint(&cmd_spec.id) {
                Ok(resolved) => {
                    entrypoints_map.insert(
                        cmd_spec.id.clone(),
                        worker_path(resolved)?.to_string_lossy().into_owned(),
                    );
                }
                Err(err) if command == Some(cmd_spec.id.as_str()) => return Err(err.into()),
                Err(_) => {}
            }
            let mode_str = match cmd_spec.mode {
                CommandMode::NoView => "no-view",
                CommandMode::View => "view",
                CommandMode::RootItemProvider => "root-item-provider",
                CommandMode::InlineProvider => "inline-provider",
                CommandMode::Fallback => "fallback",
                CommandMode::BackgroundRefresh => "background-refresh",
            };
            modes_map.insert(cmd_spec.id.clone(), mode_str.to_string());
        }

        let (mut cmd, runtime_dir, monitor_rss) = match ext.manifest.runtime {
            PluginRuntimeKind::NodeCompat => {
                let runtime_paths = self.ensure_runtime_extracted()?;
                let (bin, args, monitor_rss) = self.select_js_runtime(&runtime_paths.loader)?;
                let bin = fs::canonicalize(bin)?;
                if isolated {
                    if monitor_rss {
                        return Err(denied("Isolated extensions require Node, not Bun".into()));
                    }
                    let c = isolation::node(
                        &bin,
                        &staged.root_dir,
                        &runtime_paths,
                        self.config.memory_limit_mb,
                    )?;
                    (c, Some(PathBuf::from(isolation::RUNTIME)), false)
                } else {
                    let mut c = Command::new(runtime_path(bin)?);
                    c.args(args);
                    (
                        c,
                        Some(runtime_path(runtime_paths.dir.canonicalize()?)?),
                        monitor_rss,
                    )
                }
            }
            PluginRuntimeKind::Stdio => {
                let id = stdio_entry.as_deref().ok_or(HostError::InvalidPolicy)?;
                (
                    Command::new(staged.resolve_command_entrypoint(id)?),
                    None,
                    true,
                )
            }
            other => return Err(HostError::UnsupportedRuntime(other)),
        };
        if monitor_rss && resident_kib(std::process::id()).is_none() {
            return Err(HostError::MemoryPolicyUnavailable);
        }

        // Strict environment filtering: clear ALL parent env vars so parent secrets
        // (e.g. AEROCAST_AI_KEY, cloud tokens, SSH agents) never leak into extensions.
        cmd.env_clear();
        apply_sanitized_env(
            &mut cmd,
            &plugin_id,
            &worker_root,
            runtime_dir.as_deref(),
            &support_dir,
            &assets_dir,
            &self.config.appearance,
            &entrypoints_map,
            &modes_map,
            isolated,
        )?;

        if !isolated {
            cmd.current_dir(worker_root);
        }
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::null());
        #[cfg(unix)]
        cmd.process_group(0);

        if !approvals.current(&approval) {
            return Err(denied("Execution approval changed".into()));
        }
        #[cfg(not(windows))]
        let mut child = cmd.kill_on_drop(true).spawn()?;
        #[cfg(windows)]
        let mut child = {
            use process_wrap::tokio::{CommandWrap, CreationFlags, JobObject, KillOnDrop};
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // Assign the suspended worker before it can spawn descendants.
            // Cancelling the waiter closes the job and terminates the tree.
            CommandWrap::from(cmd)
                .wrap(CreationFlags(CREATE_NO_WINDOW))
                .wrap(KillOnDrop)
                .wrap(JobObject)
                .spawn()?
        };
        let pid = child.id();
        #[cfg(unix)]
        let pgid = pid.and_then(|id| rustix::process::Pid::from_raw(id as i32));

        #[cfg(windows)]
        let (stdin, stdout) = (child.stdin().take(), child.stdout().take());
        #[cfg(not(windows))]
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let mut child_stdin =
            stdin.ok_or_else(|| HostError::Io(std::io::Error::other("missing child stdin")))?;
        let child_stdout =
            stdout.ok_or_else(|| HostError::Io(std::io::Error::other("missing child stdout")))?;

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<PluginRpcToGuest>(STDIN_CHANNEL_CAP);
        let last_activity = Arc::new(Mutex::new(Instant::now()));
        let (invocation, mut pending) =
            tokio::sync::watch::channel::<Option<(SessionId, Instant, Duration)>>(None);
        let reader_invocation = invocation.clone();

        // Writer task: serializes PluginRpcToGuest messages as newline-delimited JSON
        let writer_plugin = plugin_id.clone();
        let writer_task = tokio::spawn(async move {
            while let Some(msg) = stdin_rx.recv().await {
                match serde_json::to_string(&msg) {
                    Ok(mut line) => {
                        line.push('\n');
                        if child_stdin.write_all(line.as_bytes()).await.is_err() {
                            break;
                        }
                        if child_stdin.flush().await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        warn!(
                            plugin = %writer_plugin.as_str(),
                            error = %err,
                            "failed to serialize PluginRpcToGuest"
                        );
                    }
                }
            }
        });

        // Reader task: reads bounded JSON-RPC lines from child stdout
        let reader_plugin = plugin_id.clone();
        let reader_event_tx = self.event_tx.clone();
        let reader_stdin_tx = stdin_tx.clone();
        let reader_bridge = Arc::clone(&self.bridge);
        let reader_caps = granted_capabilities.clone();
        let reader_approvals = approvals.clone();
        let reader_approval = approval.clone();
        #[cfg(unix)]
        let reader_pgid = pgid;

        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(child_stdout);
            let mut line_buf = Vec::with_capacity(4096);

            loop {
                line_buf.clear();
                match read_bounded_line(&mut reader, &mut line_buf, MAX_RPC_LINE).await {
                    Ok(0) => break, // EOF
                    Ok(_) => {
                        let line_str = match std::str::from_utf8(&line_buf) {
                            Ok(s) => s.trim(),
                            Err(err) => {
                                let _ = reader_event_tx
                                    .send(ExtensionEvent::Error {
                                        plugin_id: reader_plugin.clone(),
                                        message: format!("invalid UTF-8 from extension: {err}"),
                                    })
                                    .await;
                                continue;
                            }
                        };
                        if line_str.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<PluginRpcToHost>(line_str) {
                            Ok(PluginRpcToHost::HostRequest {
                                request_id,
                                op,
                                params,
                            }) => {
                                if !reader_approvals.current(&reader_approval) {
                                    break;
                                }
                                let bridge = Arc::clone(&reader_bridge);
                                let response = dispatch_host_request(
                                    bridge,
                                    &reader_plugin,
                                    &reader_caps,
                                    reader_support.as_deref(),
                                    request_id,
                                    &op,
                                    params,
                                )
                                .await;
                                if reader_stdin_tx.send(response).await.is_err() {
                                    break;
                                }
                            }
                            Ok(msg) => {
                                reader_invocation.send_if_modified(|current| {
                                    let Some((session, _, _)) = current.as_ref() else {
                                        return false;
                                    };
                                    match &msg {
                                        PluginRpcToHost::RenderTree { session_id, .. }
                                            if session_id == session => {}
                                        PluginRpcToHost::CommandComplete
                                        | PluginRpcToHost::Error { .. } => {}
                                        _ => return false,
                                    }
                                    *current = None;
                                    true
                                });
                                if let Some(evt) =
                                    rpc_to_extension_event(reader_plugin.clone(), msg)
                                    && reader_event_tx.send(evt).await.is_err()
                                {
                                    break;
                                }
                            }
                            Err(err) => {
                                debug!(
                                    plugin = %reader_plugin.as_str(),
                                    error = %err,
                                    "ignoring malformed JSON-RPC frame from extension"
                                );
                                let _ = reader_event_tx
                                    .send(ExtensionEvent::Error {
                                        plugin_id: reader_plugin.clone(),
                                        message: format!("invalid JSON-RPC frame: {err}"),
                                    })
                                    .await;
                            }
                        }
                    }
                    Err(LineReadError::TooLong) => {
                        warn!(
                            plugin = %reader_plugin.as_str(),
                            limit = MAX_RPC_LINE,
                            "extension exceeded MAX_RPC_LINE; terminating process group"
                        );
                        #[cfg(unix)]
                        if let Some(group) = reader_pgid {
                            let _ = rustix::process::kill_process_group(
                                group,
                                rustix::process::Signal::KILL,
                            );
                        }
                        let _ = reader_event_tx
                            .send(ExtensionEvent::Error {
                                plugin_id: reader_plugin.clone(),
                                message: format!(
                                    "extension exceeded {MAX_RPC_LINE}-byte RPC line limit"
                                ),
                            })
                            .await;
                        break;
                    }
                    Err(LineReadError::Io(err)) => {
                        debug!(
                            plugin = %reader_plugin.as_str(),
                            error = %err,
                            "extension stdout read error"
                        );
                        break;
                    }
                }
            }
        });

        // Waiter task: reaps child exit and emits ExtensionEvent::Exited
        let waiter_plugin = plugin_id.clone();
        let waiter_event_tx = self.event_tx.clone();
        #[cfg(unix)]
        let waiter_pgid = pgid;
        let activity = Arc::clone(&last_activity);
        let max_idle = self.config.max_idle;
        let memory_kib = self.config.memory_limit_mb * 1024;
        let stop_reader = reader_task.abort_handle();
        let stop_writer = writer_task.abort_handle();
        let waiter_approval = approval.clone();
        let waiter_task = tokio::spawn(async move {
            let _workspace = workspace;
            let deadline = async {
                loop {
                    if !approvals.current(&waiter_approval) {
                        break "extension execution approval revoked";
                    }
                    if monitor_rss
                        && pid
                            .and_then(resident_kib)
                            .is_none_or(|rss| rss > memory_kib)
                    {
                        break "worker memory budget exceeded or unavailable";
                    }
                    let idle = activity
                        .lock()
                        .map(|last| last.elapsed())
                        .unwrap_or(max_idle);
                    let mut remaining = max_idle.saturating_sub(idle);
                    if let Some((_, since, timeout)) = *pending.borrow_and_update() {
                        remaining = remaining.min(timeout.saturating_sub(since.elapsed()));
                    }
                    if remaining.is_zero() {
                        break "extension idle or command timeout";
                    }
                    remaining =
                        remaining.min(Duration::from_millis(if monitor_rss { 100 } else { 500 }));
                    tokio::select! {
                        _ = tokio::time::sleep(remaining) => {},
                        result = pending.changed() => if result.is_err() { break "worker channel closed"; },
                    }
                }
            };
            // Wait for the leader, not for any children it left behind.
            #[cfg(windows)]
            let leader = child.inner_mut();
            #[cfg(not(windows))]
            let leader = &mut child;
            let code = tokio::select! {
                status = leader.wait() => {
                    if isolated && !status.as_ref().is_ok_and(|s| s.success()) {
                        let _ = waiter_event_tx.try_send(ExtensionEvent::Error {
                            plugin_id: waiter_plugin.clone(),
                            message: isolation::FAILURE.into(),
                        });
                    }
                    status.ok().and_then(|s| s.code())
                }
                reason = deadline => {
                    stop_reader.abort();
                    stop_writer.abort();
                    if leader.start_kill().is_ok() {
                        let _ = leader.wait().await;
                    }
                    let _ = waiter_event_tx.try_send(ExtensionEvent::Error {
                        plugin_id: waiter_plugin.clone(),
                        message: reason.into(),
                    });
                    None
                }
            };
            #[cfg(windows)]
            drop(child);
            #[cfg(unix)]
            if let Some(group) = waiter_pgid {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = waiter_event_tx
                .send(ExtensionEvent::Exited {
                    plugin_id: waiter_plugin,
                    code,
                })
                .await;
        });

        let cap_labels = capability_summary_labels(&granted_capabilities);
        let init_msg = PluginRpcToGuest::Init {
            plugin_id: plugin_id.as_str().to_string(),
            preferences: preferences.clone(),
            capabilities: cap_labels,
            support_path: support_dir.to_string_lossy().into_owned(),
            assets_path: assets_dir,
            appearance: self.config.appearance.clone(),
        };

        stdin_tx
            .send(init_msg)
            .await
            .map_err(|_| HostError::ChannelClosed(plugin_id.as_str().to_string()))?;

        self.workers.insert(
            plugin_id.clone(),
            RunningExtension {
                root: ext.root_dir.clone(),
                approval,
                stdio_entry,
                grants: granted_capabilities,
                preferences,
                manifest: ext.manifest.clone(),
                pid,
                #[cfg(unix)]
                pgid,
                stdin_tx,
                last_activity,
                invocation,
                reader_task,
                writer_task,
                waiter_task,
            },
        );

        Ok(())
    }

    /// Invokes a command on an extension (spawning the worker on demand if not yet running).
    #[allow(clippy::too_many_arguments)]
    pub async fn invoke_command(
        &mut self,
        ext: &DiscoveredExtension,
        session_id: SessionId,
        command_id: &str,
        arguments: BTreeMap<String, String>,
        fallback_text: Option<String>,
        launch_context: Option<serde_json::Value>,
        preferences: BTreeMap<String, String>,
        granted_capabilities: CapabilitySet,
    ) -> Result<(), HostError> {
        if !ext.manifest.commands.iter().any(|c| c.id == command_id) {
            return Err(DiscoveryError::InvalidCommandId(command_id.into()).into());
        }
        self.spawn_for_command(ext, Some(command_id), preferences, granted_capabilities)
            .await?;

        self.send_rpc(
            &ext.manifest.id,
            PluginRpcToGuest::InvokeCommand {
                session_id,
                command_id: command_id.to_string(),
                arguments,
                fallback_text,
                launch_context,
            },
        )
        .await
    }

    /// Sends any `PluginRpcToGuest` message to a running extension worker.
    pub async fn send_rpc(
        &self,
        plugin_id: &PluginId,
        msg: PluginRpcToGuest,
    ) -> Result<(), HostError> {
        let worker = self
            .workers
            .get(plugin_id)
            .ok_or_else(|| HostError::NotRunning(plugin_id.as_str().to_string()))?;
        let permit = tokio::time::timeout(self.config.max_idle, worker.stdin_tx.reserve())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| HostError::ChannelClosed(plugin_id.as_str().to_string()))?;
        if !self
            .config
            .approvals
            .as_ref()
            .is_some_and(|store| store.current(&worker.approval))
        {
            return Err(HostError::ExecutionDenied(
                plugin_id.as_str().into(),
                "Execution approval changed".into(),
            ));
        }
        if let PluginRpcToGuest::InvokeCommand {
            session_id,
            command_id,
            ..
        } = &msg
        {
            let command = worker
                .manifest
                .commands
                .iter()
                .find(|cmd| cmd.id == *command_id)
                .filter(|_| {
                    worker
                        .stdio_entry
                        .as_ref()
                        .is_none_or(|id| id == command_id)
                })
                .ok_or_else(|| DiscoveryError::InvalidCommandId(command_id.clone()))?;
            let timeout = if command.mode == CommandMode::InlineProvider {
                self.config.inline_timeout
            } else {
                self.config.command_timeout
            };
            worker
                .invocation
                .send_replace(Some((*session_id, Instant::now(), timeout)));
        }
        worker.touch();
        permit.send(msg);
        Ok(())
    }

    pub async fn query_changed(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        query_gen: QueryGen,
        query: String,
    ) -> Result<(), HostError> {
        self.send_rpc(
            plugin_id,
            PluginRpcToGuest::QueryChanged {
                session_id,
                frame_id,
                query_gen,
                query,
            },
        )
        .await
    }

    pub async fn filter_changed(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        filter_id: String,
    ) -> Result<(), HostError> {
        self.send_rpc(
            plugin_id,
            PluginRpcToGuest::FilterChanged {
                session_id,
                frame_id,
                filter_id,
            },
        )
        .await
    }

    pub async fn execute_action(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        target_item_id: Option<ItemId>,
        action_id: ActionId,
    ) -> Result<(), HostError> {
        self.send_rpc(
            plugin_id,
            PluginRpcToGuest::ExecuteAction {
                session_id,
                frame_id,
                target_item_id,
                action_id,
            },
        )
        .await
    }

    pub async fn submit_form(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        frame_id: FrameId,
        values: BTreeMap<String, String>,
    ) -> Result<(), HostError> {
        self.send_rpc(
            plugin_id,
            PluginRpcToGuest::SubmitForm {
                session_id,
                frame_id,
                values,
            },
        )
        .await
    }

    pub async fn pop_view(
        &self,
        plugin_id: &PluginId,
        session_id: SessionId,
        frame_id: FrameId,
    ) -> Result<(), HostError> {
        self.send_rpc(
            plugin_id,
            PluginRpcToGuest::PopView {
                session_id,
                frame_id,
            },
        )
        .await
    }

    pub async fn send_ui_intent(
        &self,
        plugin_id: &PluginId,
        intent: UiIntent,
    ) -> Result<(), HostError> {
        self.send_rpc(plugin_id, PluginRpcToGuest::UiIntent { intent })
            .await
    }

    /// Terminates a single extension worker and its entire Unix process group immediately.
    pub fn terminate(&mut self, plugin_id: &PluginId) -> bool {
        if let Some(mut worker) = self.workers.remove(plugin_id) {
            worker.kill_now();
            true
        } else {
            false
        }
    }

    /// Immediately kills all running extension process groups (called on session lock,
    /// sleep, config reload, or `Drop`).
    pub fn terminate_all(&mut self) {
        for (_, mut worker) in self.workers.drain() {
            worker.kill_now();
        }
    }

    /// Reaps any worker whose last RPC activity exceeded `max_idle`, returning their IDs.
    pub fn reap_idle(&mut self, max_idle: Duration) -> Vec<PluginId> {
        let to_reap: Vec<PluginId> = self
            .workers
            .iter()
            .filter(|(_, w)| !w.is_alive() || w.idle_duration() >= max_idle)
            .map(|(id, _)| id.clone())
            .collect();

        for id in &to_reap {
            if let Some(mut worker) = self.workers.remove(id) {
                worker.kill_now();
            }
        }
        to_reap
    }

    /// Lists currently tracked plugin IDs.
    pub fn running_plugins(&self) -> Vec<PluginId> {
        self.workers
            .iter()
            .filter(|(_, w)| w.is_alive())
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Returns the OS process ID of a running extension worker, if alive.
    pub fn worker_pid(&self, plugin_id: &PluginId) -> Option<u32> {
        self.workers
            .get(plugin_id)
            .filter(|w| w.is_alive())
            .and_then(|w| w.pid)
    }

    fn prepare_cache(&self) -> Result<(), HostError> {
        let cache = &self.config.runtime_cache_dir;
        if !cache.is_absolute() || cache.is_symlink() {
            return Err(HostError::InvalidPolicy);
        }
        fs::create_dir_all(cache)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if cache.symlink_metadata()?.uid() != rustix::process::geteuid().as_raw() {
                return Err(HostError::InvalidPolicy);
            }
            fs::set_permissions(cache, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn ensure_support_dir(&self, plugin_id: &PluginId) -> Result<PathBuf, HostError> {
        let safe_id: String = plugin_id
            .as_str()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let dir = self.config.support_base_dir.join(safe_id);
        if matches!(plugin_id.as_str(), "" | "." | "..") || dir.is_symlink() {
            return Err(HostError::Io(std::io::Error::other(
                "unsafe extension support directory",
            )));
        }
        fs::create_dir_all(&dir)?;
        set_private_dir_perms(&dir);
        Ok(fs::canonicalize(dir)?)
    }

    fn select_js_runtime(
        &self,
        loader_path: &Path,
    ) -> Result<(PathBuf, Vec<String>, bool), HostError> {
        let loader_str = runtime_path(fs::canonicalize(loader_path)?)?
            .to_string_lossy()
            .into_owned();
        let heap = format!("--max-old-space-size={}", self.config.memory_limit_mb);
        let node_candidate = self
            .config
            .node_path
            .clone()
            .or_else(|| find_binary_on_path("node"));
        let bun_candidate = self
            .config
            .bun_path
            .clone()
            .or_else(|| find_binary_on_path("bun"));

        if self.config.prefer_bun {
            if let Some(bun) = bun_candidate {
                return Ok((bun, vec!["--no-install".into(), loader_str], true));
            }
            if let Some(node) = node_candidate {
                return Ok((node, vec![heap, "--no-warnings".into(), loader_str], false));
            }
        } else {
            if let Some(node) = node_candidate {
                return Ok((node, vec![heap, "--no-warnings".into(), loader_str], false));
            }
            if let Some(bun) = bun_candidate {
                return Ok((bun, vec!["--no-install".into(), loader_str], true));
            }
        }

        Err(HostError::JsRuntimeUnavailable)
    }
}

impl Drop for ExtensionHost {
    fn drop(&mut self) {
        self.terminate_all();
    }
}

// ============================================================================
// PluginRuntimeHost trait adapters (`cast-plugin-api`)
// ============================================================================

/// Availability probe for Node/Bun `NodeCompat` runtime host.
#[derive(Debug, Default, Clone)]
pub struct NodeCompatRuntimeHost {
    pub node_path: Option<PathBuf>,
    pub bun_path: Option<PathBuf>,
}

impl PluginRuntimeHost for NodeCompatRuntimeHost {
    fn runtime_kind(&self) -> PluginRuntimeKind {
        PluginRuntimeKind::NodeCompat
    }

    fn is_available(&self) -> bool {
        self.node_path.as_ref().is_some_and(|p| p.is_file())
            || find_binary_on_path("node").is_some()
            || (resident_kib(std::process::id()).is_some()
                && (self.bun_path.as_ref().is_some_and(|p| p.is_file())
                    || find_binary_on_path("bun").is_some()))
    }
}

/// Availability probe for native `Stdio` JSON-RPC plugin runtime host.
#[derive(Debug, Default, Clone)]
pub struct StdioRuntimeHost;

impl PluginRuntimeHost for StdioRuntimeHost {
    fn runtime_kind(&self) -> PluginRuntimeKind {
        PluginRuntimeKind::Stdio
    }

    fn is_available(&self) -> bool {
        resident_kib(std::process::id()).is_some()
    }
}

// ============================================================================
// Capability Guard & HostRequest Dispatcher
// ============================================================================

async fn dispatch_host_request(
    bridge: Arc<dyn HostBridge>,
    plugin_id: &PluginId,
    caps: &CapabilitySet,
    support_dir: Option<&Path>,
    request_id: u64,
    op: &str,
    params: serde_json::Value,
) -> PluginRpcToGuest {
    match handle_host_request(bridge, plugin_id, caps, support_dir, op, params).await {
        Ok(result) => PluginRpcToGuest::HostResponse {
            request_id,
            ok: true,
            result: Some(result),
            error: None,
        },
        Err(err) => PluginRpcToGuest::HostResponse {
            request_id,
            ok: false,
            result: None,
            error: Some(err),
        },
    }
}

async fn handle_host_request(
    bridge: Arc<dyn HostBridge>,
    plugin_id: &PluginId,
    caps: &CapabilitySet,
    support_dir: Option<&Path>,
    op: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if support_dir.is_none() {
        isolation::check_request(op, &params)?;
    }
    match op {
        // ---- Clipboard ----
        "clipboard.read" | "clipboard.read_text" => {
            if !caps.clipboard_read {
                return Err(format!(
                    "capability denied: '{}' lacks clipboard_read permission",
                    plugin_id.as_str()
                ));
            }
            let text = bridge.clipboard_read()?;
            Ok(serde_json::json!({ "text": text }))
        }
        "clipboard.copy" => {
            if !caps.clipboard_write {
                return Err(format!(
                    "capability denied: '{}' lacks clipboard_write permission",
                    plugin_id.as_str()
                ));
            }
            let text = params
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let concealed = params
                .get("concealed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            bridge.clipboard_write(text, concealed)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "clipboard.clear" => {
            if !caps.clipboard_write {
                return Err(format!(
                    "capability denied: '{}' lacks clipboard_write permission",
                    plugin_id.as_str()
                ));
            }
            bridge.clipboard_write("", false)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "clipboard.paste" => {
            if !caps.clipboard_paste {
                return Err(format!(
                    "capability denied: '{}' lacks clipboard_paste permission",
                    plugin_id.as_str()
                ));
            }
            let text = params
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            bridge.clipboard_paste(text)?;
            Ok(serde_json::json!({ "ok": true }))
        }

        // ---- LocalStorage (isolated strictly per plugin_id) ----
        "storage.get" => {
            let key = params
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing storage key".to_string())?;
            if key.starts_with("__oauth__:") {
                return Err("reserved storage key prefix".to_string());
            }
            let val = bridge.storage_get(plugin_id, key)?;
            Ok(serde_json::json!({ "value": val }))
        }
        "storage.set" => {
            let key = params
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing storage key".to_string())?;
            if key.starts_with("__oauth__:") {
                return Err("reserved storage key prefix".to_string());
            }
            let value = params
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let is_secret = params
                .get("is_secret")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            bridge.storage_set(plugin_id, key, value, is_secret)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "storage.remove" => {
            let key = params
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing storage key".to_string())?;
            if key.starts_with("__oauth__:") {
                return Err("reserved storage key prefix".to_string());
            }
            bridge.storage_remove(plugin_id, key)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "storage.clear" => {
            bridge.storage_clear(plugin_id)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "storage.all" => {
            let items = bridge.storage_all(plugin_id)?;
            Ok(serde_json::json!({ "items": items }))
        }

        // ---- System / Files / Applications ----
        "system.open" => {
            let target = params
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing open target".to_string())?;
            let application = match params.get("application") {
                None | Some(serde_json::Value::Null) => None,
                Some(serde_json::Value::String(app))
                    if app.len() <= 255
                        && app.trim() == app
                        && app.starts_with(char::is_alphanumeric)
                        && app
                            .chars()
                            .all(|c| c.is_alphanumeric() || " ._-".contains(c)) =>
                {
                    Some(app.as_str())
                }
                _ => return Err("capability denied: invalid application name".into()),
            };
            if !Path::new(target).is_absolute() {
                let parsed = Url::parse(target).map_err(|e| format!("invalid URL: {e}"))?;
                if !matches!(parsed.scheme(), "http" | "https")
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                {
                    return Err("capability denied: unsupported URL".into());
                }
                let host = parsed
                    .host_str()
                    .ok_or_else(|| "URL missing host".to_string())?;
                if !host_matches_allowlist(&caps.network_domains, host) {
                    return Err(format!(
                        "capability denied: '{}' cannot open network domain '{host}'",
                        plugin_id.as_str()
                    ));
                }
                bridge.open_target(parsed.as_str(), application)?;
            } else {
                let path = checked_path(&caps.filesystem_read, Path::new(target), support_dir)?;
                bridge.open_target(path.to_str().ok_or("invalid path encoding")?, application)?;
            }
            Ok(serde_json::json!({ "ok": true }))
        }
        "system.show_in_finder" => {
            let path = params
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing path".to_string())?;
            let path = checked_path(&caps.filesystem_read, Path::new(path), support_dir)?;
            bridge.open_target(
                path.to_str().ok_or("invalid path encoding")?,
                Some("__reveal__"),
            )?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "system.trash" => {
            let paths: Vec<PathBuf> = params
                .get("paths")
                .and_then(|v| v.as_array())
                .ok_or("missing paths")?
                .iter()
                .map(|v| {
                    let p = Path::new(v.as_str().ok_or("invalid path")?);
                    if p.is_symlink() {
                        return Err("cannot trash a symbolic link".to_owned());
                    }
                    checked_path(&caps.filesystem_write, p, None)
                })
                .collect::<Result<_, String>>()?;
            if paths.is_empty() {
                return Err("missing paths to trash".to_string());
            }
            bridge.trash_paths(&paths)?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "system.selected_text" => {
            if !caps.clipboard_read {
                return Err(format!(
                    "capability denied: '{}' lacks clipboard_read permission for selected text",
                    plugin_id.as_str()
                ));
            }
            let text = bridge.selected_text()?;
            Ok(serde_json::json!({ "text": text }))
        }
        "system.selected_finder_items" => {
            if caps.filesystem_read.is_empty() {
                return Err(format!(
                    "capability denied: '{}' lacks filesystem_read permission",
                    plugin_id.as_str()
                ));
            }
            let items = bridge.selected_finder_items()?;
            let serialized: Vec<serde_json::Value> = items
                .into_iter()
                .filter_map(|p| checked_path(&caps.filesystem_read, &p, None).ok())
                .map(|p| serde_json::json!({ "path": p.to_string_lossy() }))
                .collect();
            Ok(serde_json::json!({ "items": serialized }))
        }
        "system.frontmost_app" => {
            let app = bridge.frontmost_app()?;
            Ok(serde_json::to_value(app).unwrap_or(serde_json::Value::Null))
        }
        "system.applications" => {
            let apps = bridge.applications()?;
            Ok(serde_json::json!({ "applications": apps }))
        }
        "system.default_application" => {
            let apps = bridge.applications()?;
            Ok(serde_json::json!({ "application": apps.into_iter().next() }))
        }
        "system.launch_command" => {
            let command_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing command name".to_string())?
                .to_string();
            let mut target_extension = params
                .get("extensionName")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);

            // Authorize the exact ID the daemon will launch. In particular a
            // dotted short name must never be treated as self here and as a
            // different fully qualified plugin in the daemon.
            if let Some(target) = target_extension.as_deref() {
                let own = plugin_id.as_str();
                if target == own || Some(target) == own.strip_prefix("ext.") {
                    target_extension = None;
                } else {
                    let resolved = if target.contains('.') {
                        target.to_owned()
                    } else {
                        format!("ext.{target}")
                    };
                    if !caps
                        .cross_plugin
                        .iter()
                        .any(|p| p == "*" || p == target || p == &resolved)
                    {
                        return Err(format!(
                            "capability denied: '{own}' lacks cross_plugin grant for '{target}'"
                        ));
                    }
                    target_extension = Some(resolved);
                }
            }

            let arguments: BTreeMap<String, String> = params
                .get("arguments")
                .and_then(|v| v.as_object())
                .map(|obj| {
                    obj.iter()
                        .map(|(k, v)| {
                            let s = v
                                .as_str()
                                .map(ToString::to_string)
                                .unwrap_or_else(|| v.to_string());
                            (k.clone(), s)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let context = params.get("context").cloned().filter(|v| !v.is_null());
            let fallback_text = params
                .get("fallbackText")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);

            bridge.launch_command(LaunchCommandRequest {
                plugin_id: plugin_id.clone(),
                target_extension,
                command_name,
                arguments,
                context,
                fallback_text,
            })?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "system.confirm_alert" => {
            let req = ConfirmAlertRequest {
                title: params
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Confirm")
                    .to_string(),
                message: params
                    .get("message")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                primary_action: params
                    .get("primaryAction")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                dismiss_action: params
                    .get("dismissAction")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                destructive: params
                    .get("destructive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            let confirmed = bridge.confirm_alert(req)?;
            Ok(serde_json::json!({ "confirmed": confirmed }))
        }
        "system.open_preferences" => {
            bridge.open_preferences(plugin_id)?;
            Ok(serde_json::json!({ "ok": true }))
        }

        // ---- OAuth 2.0 PKCE ----
        "oauth.pkce_create" => {
            if caps.oauth_hosts.is_empty() {
                return Err(format!(
                    "capability denied: '{}' lacks oauth_hosts permission",
                    plugin_id.as_str()
                ));
            }
            let pkce = generate_pkce().map_err(|e| e.to_string())?;
            serde_json::to_value(pkce).map_err(|e| e.to_string())
        }
        "oauth.authorize" => {
            let raw_url = params
                .get("url")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing OAuth authorization URL".to_string())?;
            let state = params
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let timeout_secs = params
                .get("timeoutSecs")
                .and_then(|v| v.as_u64())
                .map(|s| Duration::from_secs(s.clamp(1, 300)))
                .unwrap_or(DEFAULT_OAUTH_TIMEOUT);

            let mut parsed = Url::parse(raw_url).map_err(|e| format!("invalid OAuth URL: {e}"))?;
            if state.trim().is_empty()
                || state.len() > 1024
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.fragment().is_some()
                || !parsed
                    .query_pairs()
                    .filter(|(k, _)| k == "state")
                    .map(|(_, v)| v)
                    .eq([state.as_str()])
            {
                return Err("invalid OAuth authorization URL or state".into());
            }
            let host = parsed
                .host_str()
                .ok_or_else(|| "OAuth URL missing host".to_string())?
                .to_string();
            let is_loopback = host == "127.0.0.1" || host == "localhost";
            if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_loopback) {
                return Err("OAuth authorization URL must use https".to_string());
            }
            if !host_matches_allowlist(&caps.oauth_hosts, &host) {
                return Err(format!(
                    "capability denied: '{}' lacks oauth_hosts grant for '{host}'",
                    plugin_id.as_str()
                ));
            }

            let server = LoopbackOAuthServer::bind()
                .await
                .map_err(|e| e.to_string())?;
            let redirect_uri = server.redirect_uri();

            // Rewrite redirect_uri to our ephemeral loopback callback listener
            let existing_pairs: Vec<(String, String)> = parsed
                .query_pairs()
                .filter(|(k, _)| k != "redirect_uri")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            {
                let mut qp = parsed.query_pairs_mut();
                qp.clear();
                for (k, v) in existing_pairs {
                    qp.append_pair(&k, &v);
                }
                qp.append_pair("redirect_uri", &redirect_uri);
            }

            bridge.open_target(parsed.as_str(), None)?;
            let cb = server
                .wait_for_callback(&state, timeout_secs)
                .await
                .map_err(|e| e.to_string())?;

            Ok(serde_json::json!({
                "authorizationCode": cb.authorization_code,
                "redirectUri": redirect_uri,
                "state": cb.state,
            }))
        }
        "oauth.set_tokens" => {
            if caps.oauth_hosts.is_empty() {
                return Err(format!(
                    "capability denied: '{}' lacks oauth_hosts permission",
                    plugin_id.as_str()
                ));
            }
            let provider_id = params
                .get("providerId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing providerId".to_string())?;
            let tokens = params
                .get("tokens")
                .ok_or_else(|| "missing tokens payload".to_string())?;
            store_tokens(bridge.as_ref(), plugin_id, provider_id, tokens)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "ok": true }))
        }
        "oauth.get_tokens" => {
            if caps.oauth_hosts.is_empty() {
                return Err(format!(
                    "capability denied: '{}' lacks oauth_hosts permission",
                    plugin_id.as_str()
                ));
            }
            let provider_id = params
                .get("providerId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing providerId".to_string())?;
            let tokens =
                load_tokens(bridge.as_ref(), plugin_id, provider_id).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "tokens": tokens }))
        }
        "oauth.remove_tokens" => {
            if caps.oauth_hosts.is_empty() {
                return Err(format!(
                    "capability denied: '{}' lacks oauth_hosts permission",
                    plugin_id.as_str()
                ));
            }
            let provider_id = params
                .get("providerId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing providerId".to_string())?;
            remove_tokens(bridge.as_ref(), plugin_id, provider_id).map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "ok": true }))
        }

        _ => Err(format!("unknown host request op '{op}'")),
    }
}

fn rpc_to_extension_event(plugin_id: PluginId, msg: PluginRpcToHost) -> Option<ExtensionEvent> {
    match msg {
        PluginRpcToHost::RenderTree {
            session_id,
            frame_id,
            view,
        } => Some(ExtensionEvent::RenderTree {
            plugin_id,
            session_id,
            frame_id,
            view,
        }),
        PluginRpcToHost::PushView {
            session_id,
            frame_id,
            view,
        } => Some(ExtensionEvent::PushView {
            plugin_id,
            session_id,
            frame_id,
            view,
        }),
        PluginRpcToHost::PopView { session_id } => Some(ExtensionEvent::PopView {
            plugin_id,
            session_id,
        }),
        PluginRpcToHost::PopToRoot {
            session_id,
            clear_search_bar,
        } => Some(ExtensionEvent::PopToRoot {
            plugin_id,
            session_id,
            clear_search_bar,
        }),
        PluginRpcToHost::CloseMainWindow {
            session_id,
            clear_root_search,
        } => Some(ExtensionEvent::CloseMainWindow {
            plugin_id,
            session_id,
            clear_root_search,
        }),
        PluginRpcToHost::ShowToast(toast) => Some(ExtensionEvent::ShowToast { plugin_id, toast }),
        PluginRpcToHost::ShowHud(hud) => Some(ExtensionEvent::ShowHud { plugin_id, hud }),
        PluginRpcToHost::CommandComplete => Some(ExtensionEvent::CommandComplete { plugin_id }),
        PluginRpcToHost::Error { message } => Some(ExtensionEvent::Error { plugin_id, message }),
        PluginRpcToHost::HostRequest { .. } => None,
    }
}

// ============================================================================
// Helpers: Bounded Line Reader, Capability Matching, Sanitized Env, Perms
// ============================================================================

enum LineReadError {
    TooLong,
    Io(std::io::Error),
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_len: usize,
) -> Result<usize, LineReadError> {
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().await.map_err(LineReadError::Io)?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total.saturating_add(take) > max_len {
                reader.consume(take);
                return Err(LineReadError::TooLong);
            }
            out.extend_from_slice(&available[..take]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let len = available.len();
        if total.saturating_add(len) > max_len {
            reader.consume(len);
            return Err(LineReadError::TooLong);
        }
        out.extend_from_slice(available);
        reader.consume(len);
        total += len;
    }
}

fn host_matches_allowlist(allowlist: &[String], host: &str) -> bool {
    let host_low = host.to_ascii_lowercase();
    allowlist.iter().any(|entry| {
        let pat = entry.trim().to_ascii_lowercase();
        if pat == "*" {
            return true;
        }
        if let Some(suffix) = pat.strip_prefix("*.") {
            return host_low == suffix || host_low.ends_with(&format!(".{suffix}"));
        }
        host_low == pat
    })
}

fn resident_kib(pid: u32) -> Option<usize> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn checked_path(
    allowlist: &[String],
    target: &Path,
    support_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let denied = || "capability denied: path outside allowed roots".to_string();
    if !target.is_absolute()
        || target
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(denied());
    }
    let resolved = fs::canonicalize(target).map_err(|_| denied())?;
    let inside = |root: &Path| {
        root.is_absolute() && fs::canonicalize(root).is_ok_and(|r| resolved.starts_with(r))
    };
    if support_dir.is_some_and(|root| resolved.starts_with(root))
        || allowlist
            .iter()
            .any(|entry| entry == "*" || inside(Path::new(entry)))
    {
        Ok(resolved)
    } else {
        Err(denied())
    }
}

#[cfg(test)]
#[test]
fn file_grants_require_existing_absolute_paths_even_with_wildcard() {
    let root = tempfile::tempdir().unwrap();
    let all = vec!["*".to_owned()];
    for p in [
        "file:///etc",
        "custom:thing",
        "relative",
        "https://example.org",
    ] {
        assert!(checked_path(&all, Path::new(p), None).is_err());
    }
    assert!(
        checked_path(
            &[],
            &root.path().join("missing/../secret"),
            Some(root.path())
        )
        .is_err()
    );
    let support = root.path().canonicalize().unwrap();
    assert!(checked_path(&[], root.path(), Some(&support)).is_ok());
}
fn capability_summary_labels(caps: &CapabilitySet) -> Vec<String> {
    let mut out = Vec::new();
    if caps.clipboard_read {
        out.push("clipboard_read".into());
    }
    if caps.clipboard_write {
        out.push("clipboard_write".into());
    }
    if caps.clipboard_paste {
        out.push("clipboard_paste".into());
    }
    if !caps.network_domains.is_empty() {
        out.push("network".into());
    }
    if !caps.filesystem_read.is_empty() {
        out.push("filesystem_read".into());
    }
    if !caps.filesystem_write.is_empty() {
        out.push("filesystem_write".into());
    }
    if !caps.oauth_hosts.is_empty() {
        out.push("oauth".into());
    }
    if !caps.cross_plugin.is_empty() {
        out.push("cross_plugin".into());
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn apply_sanitized_env(
    cmd: &mut Command,
    plugin_id: &PluginId,
    ext_root: &Path,
    runtime_dir: Option<&Path>,
    support_dir: &Path,
    assets_dir: &str,
    appearance: &str,
    entrypoints_map: &BTreeMap<String, String>,
    modes_map: &BTreeMap<String, String>,
    isolated: bool,
) -> Result<(), HostError> {
    if isolated {
        cmd.env("PATH", "/")
            .env("HOME", support_dir)
            .env("TMPDIR", "/tmp");
    } else {
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        } else if cfg!(unix) {
            cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin");
        }
        if let Ok(home) = std::env::var("HOME") {
            cmd.env("HOME", home);
        }
        let tmp_dir = support_dir.join("tmp");
        fs::create_dir_all(&tmp_dir)?;
        set_private_dir_perms(&tmp_dir);
        cmd.env("TMPDIR", &tmp_dir);
        #[cfg(windows)]
        {
            // Windows needs the system directory to initialize Node's native
            // dependencies. Keep the allowlist explicit after env_clear().
            for key in ["SystemRoot", "WINDIR", "SystemDrive"] {
                if let Some(value) = std::env::var_os(key) {
                    cmd.env(key, value);
                }
            }
            cmd.env("TEMP", &tmp_dir).env("TMP", &tmp_dir);
        }
        for safe_locale in ["LANG", "LC_ALL", "TZ"] {
            if let Ok(val) = std::env::var(safe_locale) {
                cmd.env(safe_locale, val);
            }
        }
    }

    cmd.env("NODE_NO_WARNINGS", "1");
    cmd.env("AEROCAST_EXT_ID", plugin_id.as_str());
    cmd.env("AEROCAST_EXT_ROOT", ext_root);
    if let Some(rt_dir) = runtime_dir {
        cmd.env("AEROCAST_RUNTIME_DIR", rt_dir);
    }
    cmd.env("AEROCAST_SUPPORT_PATH", support_dir);
    cmd.env("AEROCAST_ASSETS_PATH", assets_dir);
    cmd.env("AEROCAST_APPEARANCE", appearance);
    cmd.env(
        "AEROCAST_COMMAND_ENTRYPOINTS",
        serde_json::to_string(entrypoints_map)?,
    );
    cmd.env("AEROCAST_COMMAND_MODES", serde_json::to_string(modes_map)?);
    Ok(())
}

// Node's loader converts native paths to file: URLs. A Windows verbatim
// prefix can instead be interpreted as a UNC host. Only change the spelling
// at the process boundary, and only if it still names the same canonical file.
fn runtime_path(path: PathBuf) -> Result<PathBuf, HostError> {
    #[cfg(windows)]
    if let Some(rest) = path
        .to_str()
        .ok_or(HostError::InvalidPolicy)?
        .strip_prefix(r"\\?\")
    {
        let native = match rest.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None => PathBuf::from(rest),
        };
        if !native.is_absolute() || native.canonicalize()? != path {
            return Err(HostError::InvalidPolicy);
        }
        return Ok(native);
    }
    Ok(path)
}

fn find_binary_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let name = &format!("{name}.exe");
    std::env::split_paths(&path_var)
        .filter(|dir| !cfg!(windows) || dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn set_private_dir_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn write_private_file(path: &Path, content: &str) -> std::io::Result<()> {
    fs::write(path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}
