use super::{MacOsBackend, system_runner::Native};
use cast_platform::system::*;

fn identity(pid: u32) -> Option<(ProcessId, String)> {
    if !safe_pid(pid, std::process::id()) {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let len = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: PROC_PIDTBSDINFO expects a writable proc_bsdinfo of exactly len bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            len,
        )
    };
    if written != len {
        return None;
    }
    // SAFETY: the kernel filled a full structure of integers and byte arrays.
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid || info.pbi_start_tvsec == 0 || info.pbi_start_tvusec >= 1_000_000 {
        return None;
    }
    let start = format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec);
    let name = if info.pbi_name[0] != 0 {
        &info.pbi_name[..]
    } else {
        &info.pbi_comm[..]
    };
    let bytes: Vec<_> = name
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    Some((
        ProcessId { pid, start },
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn send(pid: u32, signal: Signal) -> Result<(), String> {
    let sig = match signal {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: kill takes only scalars. verified_signal excludes special PIDs.
    if unsafe { libc::kill(pid as i32, sig) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}
impl SystemActionsBackend for MacOsBackend {
    fn devices(&self, d: Direction, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        devices(&Native(cancelled), Desktop::Mac, d)
    }
    fn perform(&self, action: &SystemAction, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        match action {
            SystemAction::Signal(id, sig) => verified_signal(
                id,
                std::process::id(),
                *sig,
                |pid| identity(pid).map(|x| x.0),
                send,
                cancelled,
            ),
            _ => apply(
                &Guarded::new(&Native(cancelled), cancelled),
                Desktop::Mac,
                action,
            ),
        }
    }
    fn processes(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<Process>, String> {
        let rows = Native(cancelled).run("/bin/ps", &["-axww", "-o", PS_FORMAT])?;
        Ok(parse_ps(&rows)
            .into_iter()
            .take_while(|_| !cancelled())
            .filter_map(|mut row| {
                // ps supplies metrics only. Bind the displayed name and high-resolution
                // identity to a single kernel snapshot, dropping exited processes.
                (row.id, row.name) = identity(row.id.pid)?;
                Some(row)
            })
            .collect())
    }
    fn disks(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        check_cancelled(cancelled)?;
        let raw = Native(cancelled).run(
            "/usr/sbin/diskutil",
            &["list", "-plist", "external", "physical"],
        )?;
        Ok(super::capabilities::parse_diskutil_plist(&raw))
    }
    fn battery_status(&self, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        check_cancelled(cancelled)?;
        let raw = Native(cancelled).run("/usr/bin/pmset", &["-g", "batt"])?;
        super::capabilities::parse_pmset_batt(&raw)
    }
}
