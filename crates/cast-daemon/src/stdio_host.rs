//! Tier-2 Out-of-Process `StdioJsonRpcHost` (`aerocast-plugin-v1`):
//! Spawns external `runtime = "stdio"` executables lazily on demand with:
//! - `env_clear()` scrubbed environment (blocking linker/interpreter/daemon injection vars)
//! - Strictly length-prefixed framing (`[len: u32 LE][utf8 json]`, reject `len == 0 || len > 2 MiB` before alloc)
//! - Explicit child process termination on `SessionLocked` or idle reap.

use cast_plugin_api::{PluginRuntimeHost, PluginRuntimeKind};
use cast_protocol::{PluginRpcToGuest, PluginRpcToHost};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

pub const MAX_PLUGIN_RPC_FRAME: usize = 2 * 1024 * 1024;

pub struct StdioJsonRpcHost;

impl PluginRuntimeHost for StdioJsonRpcHost {
    fn runtime_kind(&self) -> PluginRuntimeKind {
        PluginRuntimeKind::Stdio
    }

    fn is_available(&self) -> bool {
        true
    }
}

pub struct StdioPluginSession {
    child: Child,
}

impl StdioPluginSession {
    /// Spawns a plugin executable with a scrubbed environment (`env_clear()`).
    pub fn spawn(executable: &Path, allowed_env: &[(&str, &str)]) -> Result<Self, String> {
        let mut cmd = Command::new(executable);
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in allowed_env {
            if !is_allowed_env_key(k) {
                return Err(format!("disallowed environment variable '{k}'"));
            }
            cmd.env(k, v);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn stdio plugin {}: {e}", executable.display()))?;
        Ok(Self { child })
    }

    pub fn send(&mut self, msg: &PluginRpcToGuest) -> Result<(), String> {
        let bytes = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        if bytes.is_empty() || bytes.len() > MAX_PLUGIN_RPC_FRAME {
            return Err("outgoing plugin RPC frame out of bounds".into());
        }
        let stdin = self.child.stdin.as_mut().ok_or("plugin stdin closed")?;
        stdin
            .write_all(&(bytes.len() as u32).to_le_bytes())
            .map_err(|e| e.to_string())?;
        stdin.write_all(&bytes).map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())
    }

    pub fn recv(&mut self) -> Result<PluginRpcToHost, String> {
        let stdout = self.child.stdout.as_mut().ok_or("plugin stdout closed")?;
        let mut len_buf = [0u8; 4];
        stdout.read_exact(&mut len_buf).map_err(|e| e.to_string())?;
        let len = u32::from_le_bytes(len_buf) as usize;
        // Reject len == 0 || len > 2 MiB BEFORE allocation!
        if len == 0 || len > MAX_PLUGIN_RPC_FRAME {
            return Err(format!("invalid plugin RPC frame length {len}"));
        }
        let mut body = vec![0u8; len];
        stdout.read_exact(&mut body).map_err(|e| e.to_string())?;
        serde_json::from_slice(&body).map_err(|e| e.to_string())
    }

    pub fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for StdioPluginSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Strict allowlist for safe non-injectable environment variables (TDD §8.4).
pub fn is_allowed_env_key(key: &str) -> bool {
    matches!(
        key.to_ascii_uppercase().as_str(),
        "LANG" | "LC_ALL" | "TZ" | "NO_COLOR" | "TERM" | "HOME"
    )
}
