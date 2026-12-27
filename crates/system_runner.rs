//! Shared by the two native backends. Run only on a worker.
use cast_platform::system::check_cancelled;
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::io::{ErrorKind, Read};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Native<'a>(pub &'a dyn Fn() -> bool);
impl cast_platform::system::Runner for Native<'_> {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        check_cancelled(self.0)?;
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot start {program}: {e}"))?;
        let result = self.collect(program, &mut child);
        if result.is_err() {
            // Child::kill is a no-op after try_wait reaped it. Never signal a
            // descendant by numeric PID, and never leave a detached pipe reader.
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}
impl Native<'_> {
    fn collect(&self, program: &str, child: &mut Child) -> Result<String, String> {
        let mut stdout = child.stdout.take().ok_or("Missing stdout")?;
        fcntl_getfl(&stdout)
            .and_then(|flags| fcntl_setfl(&stdout, flags | OFlags::NONBLOCK))
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        let mut buf = [0u8; 16384];
        let start = Instant::now();
        let mut exited = false;
        let mut eof = false;
        loop {
            check_cancelled(self.0)?;
            if start.elapsed() >= Duration::from_secs(10) {
                return Err(format!("{program} timed out"));
            }
            if !exited && let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                if !status.success() {
                    return Err(format!("{program} failed ({status})"));
                }
                exited = true;
            }
            if !eof {
                match stdout.read(&mut buf) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if bytes.len() + n > 4 * 1024 * 1024 {
                            return Err(format!("{program} output too large"));
                        }
                        bytes.extend_from_slice(&buf[..n]);
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if exited {
                            return Err(format!("{program} left stdout open"));
                        }
                    }
                    Err(e) => return Err(e.to_string()),
                }
            }
            if exited && eof {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        String::from_utf8(bytes).map_err(|_| format!("Invalid {program} output"))
    }
}
