#![forbid(unsafe_code)]
//! Bounded desktop opener handoff shared by native backends.
use cast_platform::PlatformError;
use std::process::Command;

pub fn launch(command: &mut Command) -> Result<(), PlatformError> {
    use std::process::Child;
    use std::sync::{OnceLock, mpsc};
    use std::time::Duration;

    // Some xdg-open implementations stay alive until the editor closes.
    // Reap those children together without tying up command workers.
    static REAPER: OnceLock<mpsc::Sender<Child>> = OnceLock::new();
    let reaper = REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Child>();
        std::thread::spawn(move || {
            let mut children = Vec::new();
            while let Ok(child) = rx.recv() {
                children.push(child);
                while !children.is_empty() {
                    children.extend(rx.try_iter());
                    children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
                    if !children.is_empty() {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        });
        tx
    });
    let mut child = command
        .spawn()
        .map_err(|e| PlatformError::Failed(e.to_string()))?;
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(5));
        if let Some(status) = child
            .try_wait()
            .map_err(|e| PlatformError::Failed(e.to_string()))?
        {
            return if status.success() {
                Ok(())
            } else {
                Err(PlatformError::Failed(format!(
                    "launcher exited with {status}"
                )))
            };
        }
    }
    reaper
        .send(child)
        .map_err(|_| PlatformError::Failed("child reaper unavailable".into()))
}

#[cfg(unix)]
#[test]
fn long_lived_child_does_not_hold_the_action_worker() {
    let started = std::time::Instant::now();
    launch(Command::new("/bin/sleep").arg("2")).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[cfg(unix)]
#[test]
fn opener_reports_immediate_failure() {
    let result = launch(Command::new("/bin/sh").args(["-c", "exit 1"]));
    assert!(matches!(result, Err(PlatformError::Failed(msg)) if msg.contains("exited")));
    assert!(launch(Command::new("/bin/sh").args(["-c", "exit 0"])).is_ok());
}
