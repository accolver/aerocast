//! Reserve the Windows desktop session before indexing, opening the database
//! or registering any hooks. The named pipe becomes ready later in startup.
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

fn acquire(path: &Path, timeout: Duration, forward: impl Fn() -> bool) -> io::Result<Option<File>> {
    let guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        match guard.try_lock() {
            Ok(()) => return Ok(Some(guard)),
            Err(TryLockError::Error(e)) => return Err(e),
            Err(TryLockError::WouldBlock) => {}
        }
        if forward() {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "resident launcher unavailable",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(windows)]
pub(super) fn start() -> io::Result<Option<File>> {
    use super::{IpcRequest, default_socket_path, should_start_hidden};
    let pipe = default_socket_path();
    let name = cast_ipc::local_pipe_name(&pipe).map_err(io::Error::other)?;
    let dir = dirs::data_local_dir()
        .ok_or_else(|| io::Error::other("local profile unavailable"))?
        .join("aerocast");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("resident-{name}.lock"));
    let hidden = should_start_hidden();
    let restart = std::env::args_os().any(|arg| arg == "--wait-for-exit");
    acquire(&path, Duration::from_secs(15), || {
        !restart && (hidden || cast_ipc::send_request_sync(&pipe, &IpcRequest::Show).is_ok())
    })
}

#[test]
fn startup_excludes_racing_watchers_and_releases_on_exit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.lock");
    let first = acquire(&path, Duration::ZERO, || unreachable!())
        .unwrap()
        .unwrap();
    assert!(acquire(&path, Duration::ZERO, || true).unwrap().is_none());
    assert_eq!(
        acquire(&path, Duration::ZERO, || false).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    drop(first);
    assert!(
        acquire(&path, Duration::ZERO, || unreachable!())
            .unwrap()
            .is_some()
    );
}
