//! Trusted host actions run on the bounded action lane, never on the Brain.
use super::*;
use cast_platform::system::{Process, Signal, SystemAction};
use cast_plugins_builtin::system::Command;
use std::path::Path;
use std::process::Command as Child;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReloadTicket {
    favorites_saved: u64,
    epoch: u64,
    revision: u64,
}

impl BrainSender {
    pub(crate) fn reload_ticket(&self) -> ReloadTicket {
        ReloadTicket {
            favorites_saved: self.favorites_saved.load(Ordering::Acquire),
            epoch: self.epoch(),
            revision: self.revision.load(Ordering::Acquire),
        }
    }

    pub(crate) fn reload(
        &self,
        backend: &Arc<dyn PlatformBackend>,
        store: &Database,
        ticket: ReloadTicket,
    ) -> IpcResponse {
        if ticket.epoch % 2 == 1 || self.reload_ticket() != ticket {
            return error("stale_reload", "Session or config changed");
        }
        let result = load_config(backend.profile()).and_then(|cfg| stage(cfg, backend, store, CatalogLoad::Reload));
        match result {
            Err(e) => error("config_invalid", &e),
            Ok(staged) => self.request(move |brain| brain.commit_reload_staged(ticket, staged)),
        }
    }

    pub(super) fn await_lock(
        &self,
        epoch: u64,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let start = Instant::now();
        loop {
            // A real lock invalidates the action. Read evidence after cancellation
            // so a concurrent positive transition wins over that invalidation.
            let invalidated = cancelled();
            let current = self.epoch();
            if current == epoch + 1 && self.observed_lock.load(Ordering::Acquire) == current {
                return Ok(());
            }
            if current != epoch || invalidated || start.elapsed() >= timeout {
                return Err("Screen lock was not verified".into());
            }
            std::thread::sleep(
                Duration::from_millis(20).min(timeout.saturating_sub(start.elapsed())),
            );
        }
    }
}

impl BrainHost {
    #[cfg(all(test, unix))]
    pub(super) fn commit_reload(
        &mut self,
        ticket: ReloadTicket,
        (staged, plugins): (LauncherState, Providers),
    ) -> IpcResponse {
        let auto_expand = SnippetsPlugin::load(staged.config())
            .map(|s| s.auto_expand_entries())
            .unwrap_or_default();
        self.commit_reload_staged(
            ticket,
            StagedCatalog {
                extension_files: None,
                favorites: None,
                state: staged,
                plugins,
                discovered: Vec::new(),
                auto_expand,
            },
        )
    }

    pub(crate) fn commit_reload_staged(
        &mut self,
        ticket: ReloadTicket,
        staged: StagedCatalog,
    ) -> IpcResponse {
        if self.state.is_locked()
            || self.state.lock_epoch() != ticket.epoch
            || self.sender.favorites_pending.load(Ordering::Acquire) != 0
            || self.sender.reload_ticket() != ticket
        {
            return error("stale_reload", "Session or config changed");
        }
        self.workers.invalidate();
        self.workers.connections.purge();
        self.workers.extensions.terminate_all();
        self.workers.expander.clear();
        self.reset_scripts();
        if let Some(keys) = staged.favorites {
            self.state.set_favorites(keys);
        }
        // Settings searches only the staged in-memory preferences and provider list.
        // Resolve it here so the first reload snapshot already has the new rows.
        let settings_rows = self
            .state
            .active_search()
            .filter(|(_, owner, _)| owner.as_str() == "builtin.settings")
            .and_then(|(_, owner, query)| {
                staged.plugins.get(owner).map(|plugin| plugin.search_list(query, None, 100, &|| false))
            });
        self.state.install_catalog_with_settings(
            staged.state,
            self.now_monotonic(),
            self.now_wall(),
            settings_rows,
        );
        self.plugins = staged.plugins;
        self.workers.extensions.set_discovered(staged.discovered);
        self.watch_extensions(staged.extension_files);
        self.watch_apps();
        self.workers.extensions.update_policy(self.state.config());
        self.workers.expander.reload(
            self.state.config(),
            self.backend.profile(),
            staged.auto_expand,
        );
        self.apply_theme();
        self.configure_desktop_services();
        #[cfg(target_os = "macos")]
        crate::hotkeys::mac::refresh(&self.state);
        #[cfg(target_os = "linux")]
        crate::hotkeys::linux::refresh(&self.state);
        #[cfg(windows)]
        crate::hotkeys::windows::refresh(&self.state, &self.sender);
        self.init_history();
        self.state.show_reload_toast(self.now_monotonic());
        self.publish_snapshot();
        IpcResponse::Ok {
            message: Some("config reloaded".into()),
            data: None,
        }
    }

    pub(crate) fn reload_catalog_inline(&mut self) -> Result<(), String> {
        let ticket = self.sender.reload_ticket();
        let staged = stage(
            self.state.config().clone(),
            &self.backend,
            &self.store,
            CatalogLoad::Reload,
        )?;
        match self.commit_reload_staged(ticket, staged) {
            IpcResponse::Ok { .. } => Ok(()),
            IpcResponse::Error { message, .. } => Err(message),
        }
    }
}

type Choices = Vec<(String, SystemAction)>;
enum Completion {
    Choices(Choices),
    Done(String),
    Hide,
}

pub(super) fn editor(spec: &str, path: &Path) -> Result<Child, String> {
    let words = shlex::split(spec).ok_or("Invalid quoting in $EDITOR")?;
    let (program, args) = words
        .split_first()
        .filter(|(p, _)| !p.is_empty())
        .ok_or("Set $EDITOR first")?;
    let mut child = Child::new(program);
    child.args(args).arg(path);
    Ok(child)
}

pub(super) fn process_choices(mut rows: Vec<Process>, profile: OsProfile) -> Choices {
    let windows = profile == OsProfile::Windows;
    let labels = if windows {
        rows.sort_by_cached_key(|p| (p.name.to_lowercase(), p.id.pid));
        [("Quit", Signal::Term), ("Force Quit", Signal::Kill)]
    } else {
        rows.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(a.id.pid.cmp(&b.id.pid)));
        [("SIGTERM", Signal::Term), ("SIGKILL", Signal::Kill)]
    };
    rows.into_iter()
        .flat_map(|row| {
            let name: String = row
                .name
                .rsplit('/')
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect();
            labels.map(|(label, sig)| {
                let title = if windows {
                    format!("{label} · {name} · PID {}", row.id.pid)
                } else {
                    format!(
                        "{label} · PID {} · {:.1}% CPU · {} MiB · {name}",
                        row.id.pid,
                        row.cpu,
                        row.rss_kib / 1024
                    )
                };
                (title, SystemAction::Signal(row.id.clone(), sig))
            })
        })
        .collect()
}

pub(super) fn write_report(path: &Path, data: &serde_json::Value) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())
}

fn execute(
    cmd: Command,
    ticket: ReloadTicket,
    backend: &Arc<dyn PlatformBackend>,
    sender: &BrainSender,
    store: &Database,
    cancelled: &dyn Fn() -> bool,
) -> Result<Completion, String> {
    let system = || backend.system().ok_or("System controls unavailable");
    match cmd {
        Command::Perform(action) => {
            let result = system()?.perform(&action, cancelled);
            if action == SystemAction::Lock {
                // The lock transition may cancel the helper before it exits.
                if sender.epoch() == ticket.epoch {
                    result?;
                }
                sender.await_lock(ticket.epoch, Duration::from_secs(3), cancelled)?;
                return Ok(Completion::Hide);
            }
            result?;
            if matches!(action, SystemAction::Sleep) {
                Ok(Completion::Hide)
            } else {
                Ok(Completion::Done("System command completed".into()))
            }
        }
        Command::Devices(d) => Ok(Completion::Choices(
            system()?
                .devices(d, cancelled)?
                .into_iter()
                .map(|name| (name.clone(), SystemAction::Device(d, name)))
                .collect(),
        )),
        Command::Processes => Ok(Completion::Choices(process_choices(
            system()?.processes(cancelled)?,
            backend.profile(),
        ))),
        Command::Volume => Ok(Completion::Choices(
            (0..=100)
                .map(|n| (format!("{n}% output volume"), SystemAction::Volume(n)))
                .collect(),
        )),
        Command::Reload => match sender.reload(backend, store, ticket) {
            IpcResponse::Ok { .. } => Ok(Completion::Done("Config reloaded".into())),
            IpcResponse::Error { message, .. } => Err(message),
        },
        Command::Edit => {
            let spec = std::env::var("EDITOR").map_err(|_| "Set $EDITOR first")?;
            let path = std::path::absolute(config_path()).map_err(|e| e.to_string())?;
            let mut command = editor(&spec, &path)?;
            if cancelled() {
                return Err("Cancelled".into());
            }
            let mut child = command
                .spawn()
                .map_err(|e| format!("Cannot launch editor: {e}"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(Completion::Hide)
        }
        #[cfg(unix)]
        Command::Restart => {
            use std::os::unix::process::CommandExt;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            if cancelled() {
                return Err("Cancelled".into());
            }
            Err(Child::new(exe)
                .args(std::env::args_os().skip(1))
                .exec()
                .to_string())
        }
        #[cfg(windows)]
        Command::Restart => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            if cancelled() {
                return Err("Cancelled".into());
            }
            // The replacement waits for our per-session lock before touching
            // the database. Keep the existing daemon if CreateProcess fails.
            let mut child = Child::new(exe);
            child.arg("--wait-for-exit");
            if should_start_hidden() {
                child.arg("--hidden");
            }
            child.spawn().map_err(|e| e.to_string())?;
            std::process::exit(0);
        }
        Command::Export => {
            let data = match dispatch(sender, backend, store, IpcRequest::Doctor) {
                IpcResponse::Ok {
                    data: Some(data), ..
                } => data,
                IpcResponse::Error { message, .. } => return Err(message),
                _ => return Err("No doctor data".into()),
            };
            let mut bytes = [0; 8];
            getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
            let dest = dirs::home_dir().ok_or("Home unavailable")?.join(format!(
                "aerocast-doctor-{:016x}.json",
                u64::from_ne_bytes(bytes)
            ));
            if cancelled() {
                return Err("Cancelled".into());
            }
            write_report(&dest, &data)?;
            Ok(Completion::Done(format!("Saved {}", dest.display())))
        }
    }
}

impl BrainHost {
    fn watch_process_panel(&self, revision: u64) {
        let sender = self.sender.clone();
        let backend = self.backend.clone();
        let cancelled = self.cancellation();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if cancelled() {
                    break;
                }
                let active = sender.request(move |brain| {
                    if brain.state.process_panel() == Some(revision) {
                        IpcResponse::Ok {
                            message: None,
                            data: None,
                        }
                    } else {
                        error("closed", "Process picker closed")
                    }
                });
                if !matches!(active, IpcResponse::Ok { .. }) || cancelled() {
                    break;
                }
                let Some(system) = backend.system() else {
                    break;
                };
                let result = system
                    .processes(&cancelled)
                    .map(|rows| process_choices(rows, backend.profile()));
                if cancelled() {
                    break;
                }
                if sender
                    .tx
                    .send(Box::new(move |brain| {
                        if brain.state.process_panel() != Some(revision) {
                            return;
                        }
                        match result {
                            Ok(rows) => brain.state.refresh_processes(revision, rows),
                            Err(e) => {
                                brain.state.refresh_processes(revision, vec![]);
                                brain.state.show_toast(ToastStyle::Failure, e, None);
                            }
                        }
                        brain.publish_snapshot();
                    }))
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    pub(crate) fn system_command(&mut self, command: Command) {
        let plugin = PluginId::new("builtin.system");
        if self.state.is_locked() || !self.state.plugins().is_active(&plugin) {
            return;
        }
        if matches!(command, Command::Perform(SystemAction::Confetti)) {
            self.mailbox.publish(BrainToUi::Confetti {
                lock_epoch: self.state.lock_epoch(),
            });
            self.state.show_hud("Confetti!");
            self.state.mark_action_completed();
            self.publish_snapshot();
            return;
        }
        let Some((ticket, _)) = self.state.active_root_query() else {
            return;
        };
        let cancelled = self.action_cancellation(true);
        let reload_ticket = self.sender.reload_ticket();
        let backend = self.backend.clone();
        let store = self.store.clone();
        let sender = self.sender.clone();
        Self::schedule(&mut self.state, &self.workers.actions, move || {
            if cancelled() {
                return;
            }
            let lock = matches!(command, Command::Perform(SystemAction::Lock));
            let result = execute(
                command,
                reload_ticket,
                &backend,
                &sender,
                &store,
                &cancelled,
            );
            if lock && let Err(message) = &result {
                tracing::warn!("Lock request failed: {message}");
            }
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled()
                    || brain.state.active_root_query().map(|x| x.0) != Some(ticket)
                    || !brain.state.plugins().is_active(&plugin)
                {
                    if !brain.state.is_locked()
                        && matches!(result, Ok(Completion::Done(_) | Completion::Hide))
                    {
                        brain
                            .state
                            .clear_saved_state_for_session(ticket.session_id());
                    }
                    return;
                }
                match result {
                    Ok(Completion::Choices(options)) if options.is_empty() => brain
                        .state
                        .show_toast(ToastStyle::Info, "No available choices", None),
                    Ok(Completion::Choices(options)) => {
                        let previous = brain.state.process_panel();
                        brain.state.system_choices(ticket, options);
                        if previous.is_none()
                            && let Some(revision) = brain.state.process_panel()
                        {
                            brain.watch_process_panel(revision);
                        }
                    }
                    Ok(Completion::Done(msg)) => {
                        brain.state.show_toast(ToastStyle::Success, msg, None);
                        brain.state.mark_action_completed();
                    }
                    Ok(Completion::Hide) => {
                        brain.state.hide_after_action(brain.now_monotonic());
                    }
                    Err(msg) => brain.state.show_toast(ToastStyle::Failure, msg, None),
                }
                brain.publish_snapshot();
            }));
        });
    }
}
