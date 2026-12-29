use super::{LinuxBackend, system_runner::Native};
use cast_platform::system::*;
use rustix::process::{Pid, PidfdFlags, pidfd_open, pidfd_send_signal};
use std::fs;

fn desktop() -> Desktop {
    let session = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if session.contains("gnome") {
        Desktop::Gnome
    } else if session.contains("kde") || session.contains("plasma") {
        Desktop::Kde
    } else {
        Desktop::Other
    }
}

// /proc/<pid>/stat: comm can itself contain spaces, parentheses and newlines.
pub(super) fn parse_stat(raw: &str, hz: u64, page_size: usize, uptime: f64) -> Option<Process> {
    let (pid, rest) = raw.split_once(" (")?;
    let pid = pid.parse().ok()?;
    let (name, tail) = rest.rsplit_once(") ")?;
    let fields: Vec<_> = tail.split_whitespace().take(22).collect();
    let value = |field: usize| fields.get(field - 3)?.parse::<u64>().ok();
    let start = value(22)?;
    let ticks = value(14)?.checked_add(value(15)?)?;
    let elapsed = (uptime * hz as f64 - start as f64).max(1.);
    let rss_kib = value(24)?.checked_mul(page_size as u64)? / 1024;
    Some(Process {
        id: ProcessId {
            pid,
            start: start.to_string(),
        },
        name: name.into(),
        cpu: 100. * ticks as f64 / elapsed,
        rss_kib,
    })
}
pub(super) fn same_process(id: &ProcessId, stat: &str) -> bool {
    parse_stat(stat, 1, 1, 0.).is_some_and(|row| row.id == *id)
}
fn signal(id: &ProcessId, signal: Signal, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if !safe_pid(id.pid, std::process::id()) {
        return Err("Protected PID".into());
    }
    // Pin first. If the PID changes hands after verification, this descriptor
    // still addresses only the old process; never fall back to kill(pid).
    let fd = pidfd_open(
        Pid::from_raw(id.pid as i32).ok_or("Invalid PID")?,
        PidfdFlags::empty(),
    )
    .map_err(|e| e.to_string())?;
    let stat = fs::read_to_string(format!("/proc/{}/stat", id.pid)).map_err(|e| e.to_string())?;
    if !same_process(id, &stat) {
        return Err("Process exited or identity changed".into());
    }
    let sig = match signal {
        Signal::Term => rustix::process::Signal::TERM,
        Signal::Kill => rustix::process::Signal::KILL,
    };
    check_cancelled(cancelled)?;
    pidfd_send_signal(fd, sig).map_err(|e| e.to_string())
}
impl SystemActionsBackend for LinuxBackend {
    fn devices(&self, d: Direction, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        devices(&Native(cancelled), desktop(), d)
    }
    fn perform(&self, action: &SystemAction, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        check_cancelled(cancelled)?;
        let native = Native(cancelled);
        let runner = Guarded::new(&native, cancelled);
        match action {
            SystemAction::ShowDesktop | SystemAction::RestoreWindows
                if self.profile != cast_platform::OsProfile::LinuxX11 =>
            {
                Err("Desktop visibility requires an X11 window manager with wmctrl".into())
            }
            SystemAction::Signal(id, sig) => signal(id, *sig, cancelled),
            SystemAction::EjectDisk(mount) => {
                // Resolve again at execution: the displayed mount may have disappeared.
                let raw = runner.run("lsblk", &["-rn", "-o", "NAME,RM,MOUNTPOINT"])?;
                let mut matches = super::capabilities::removable_volumes(&raw)
                    .into_iter()
                    .filter(|(path, _)| path == mount);
                let (_, device) = matches.next().ok_or("Removable volume no longer mounted")?;
                if matches.next().is_some() {
                    return Err("Ambiguous removable mount".into());
                }
                apply(&runner, desktop(), &SystemAction::EjectDisk(device))
            }
            SystemAction::Lock => {
                let id = self
                    .watched_session
                    .lock()
                    .unwrap()
                    .clone()
                    .ok_or("No verified login session to lock")?;
                linux_lock(&runner, &id)
            }
            _ => apply(&runner, desktop(), action),
        }
    }
    fn processes(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<Process>, String> {
        check_cancelled(cancelled)?;
        let uptime = fs::read_to_string("/proc/uptime")
            .map_err(|e| e.to_string())?
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or("Invalid /proc/uptime")?;
        let hz = rustix::param::clock_ticks_per_second();
        let page = rustix::param::page_size();
        Ok(fs::read_dir("/proc")
            .map_err(|e| e.to_string())?
            .flatten()
            .take_while(|_| !cancelled())
            .filter_map(|entry| {
                let pid = entry.file_name().to_str()?.parse().ok()?;
                if !safe_pid(pid, std::process::id()) {
                    return None;
                }
                let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
                let row = parse_stat(&stat, hz, page, uptime)?;
                (row.id.pid == pid).then_some(row)
            })
            .collect())
    }
    fn disks(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        check_cancelled(cancelled)?;
        let raw = Native(cancelled).run("lsblk", &["-rn", "-o", "NAME,RM,MOUNTPOINT"])?;
        Ok(super::capabilities::parse_lsblk_removable_disks(&raw))
    }
    fn battery_status(&self, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        check_cancelled(cancelled)?;
        super::capabilities::read_battery_status_from_dir(std::path::Path::new(
            "/sys/class/power_supply",
        ))
    }
}
