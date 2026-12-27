//! Shared by the two native backends. Run only on a worker.
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Native;
impl cast_platform::system::Runner for Native {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot start {program}: {e}"))?;
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        const LIMIT: u64 = 4 * 1024 * 1024;
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let result = stdout.take(LIMIT + 1).read_to_end(&mut out);
            let _ = tx.send(result.map(|_| out));
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(status)) => return Err(format!("{program} failed ({status})")),
                Ok(None) if start.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{program} timed out or failed"));
                }
            }
        }
        let bytes = rx
            .recv_timeout(Duration::from_secs(1))
            .map_err(|_| format!("{program} output timed out"))?
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err(format!("{program} output too large"));
        }
        String::from_utf8(bytes).map_err(|_| format!("Invalid {program} output"))
    }
}
