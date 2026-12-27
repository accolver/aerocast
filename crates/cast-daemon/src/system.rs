//! Trusted host actions run on the bounded action lane, never on the Brain.
use super::*;
use cast_platform::system::{Process, Signal, SystemAction};
use cast_plugins_builtin::system::Command;
use std::path::Path;
use std::process::Command as Child;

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

pub(super) fn process_choices(mut rows: Vec<Process>) -> Choices {
    rows.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(a.id.pid.cmp(&b.id.pid)));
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
            [("SIGTERM", Signal::Term), ("SIGKILL", Signal::Kill)].map(|(label, sig)| {
                (
                    format!(
                        "{label} · PID {} · {:.1}% CPU · {} MiB · {name}",
                        row.id.pid,
                        row.cpu,
                        row.rss_kib / 1024
                    ),
                    SystemAction::Signal(row.id.clone(), sig),
                )
            })
        })
        .collect()
}

#[cfg(unix)]
pub(super) fn write_report(path: &Path, data: &serde_json::Value) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())
}

fn execute(
    cmd: Command,
    backend: &Arc<dyn PlatformBackend>,
    sender: &BrainSender,
    store: &Database,
    cancelled: &dyn Fn() -> bool,
) -> Result<Completion, String> {
    let system = || backend.system().ok_or("System controls unavailable");
    match cmd {
        Command::Perform(action) => {
            system()?.perform(&action)?;
            if matches!(action, SystemAction::Lock | SystemAction::Sleep) {
                Ok(Completion::Hide)
            } else {
                Ok(Completion::Done("System command completed".into()))
            }
        }
        Command::Devices(d) => Ok(Completion::Choices(
            system()?
                .devices(d)?
                .into_iter()
                .map(|name| (name.clone(), SystemAction::Device(d, name)))
                .collect(),
        )),
        Command::Processes => Ok(Completion::Choices(process_choices(system()?.processes()?))),
        Command::Volume => Ok(Completion::Choices(
            (0..=100)
                .map(|n| (format!("{n}% output volume"), SystemAction::Volume(n)))
                .collect(),
        )),
        Command::Reload => match dispatch(sender, backend, store, IpcRequest::ReloadConfig) {
            IpcResponse::Ok { .. } => Ok(Completion::Done("Config reloaded".into())),
            IpcResponse::Error { message, .. } => Err(message),
        },
        Command::Edit => {
            let spec = std::env::var("EDITOR").map_err(|_| "Set $EDITOR first")?;
            let path = std::path::absolute(config_path()).map_err(|e| e.to_string())?;
            let mut child = editor(&spec, &path)?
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
        #[cfg(unix)]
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
        #[cfg(not(unix))]
        _ => Err("Unsupported platform".into()),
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
                let result = system.processes().map(process_choices);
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

    pub(super) fn system_command(&mut self, command: Command) {
        let Some((ticket, _)) = self.state.active_root_query() else {
            return;
        };
        let plugin = PluginId::new("builtin.system");
        if !self.state.plugins().is_active(&plugin) {
            return;
        }
        let cancelled = self.cancellation();
        let backend = self.backend.clone();
        let store = self.store.clone();
        let sender = self.sender.clone();
        Self::schedule(&mut self.state, &self.workers.actions, move || {
            if cancelled() {
                return;
            }
            let result = execute(command, &backend, &sender, &store, &cancelled);
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled()
                    || brain.state.active_root_query().map(|x| x.0) != Some(ticket)
                    || !brain.state.plugins().is_active(&plugin)
                {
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
                        brain.state.show_toast(ToastStyle::Success, msg, None)
                    }
                    Ok(Completion::Hide) => {
                        brain.state.hide(false, brain.now_monotonic());
                    }
                    Err(msg) => brain.state.show_toast(ToastStyle::Failure, msg, None),
                }
                brain.publish_snapshot();
            }));
        });
    }
}
