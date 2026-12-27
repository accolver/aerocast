#![forbid(unsafe_code)]

//! Hardened local IPC (`v1` explicit handshake + length-prefixed framing) and
//! blocking `std` client for `< 5 ms` `cast-cli`, plus optional Tokio server (`server` feature)
//! and AeroGrid sibling IPC discovery.

use cast_protocol::{IpcRequest, IpcResponse};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

pub const IPC_VERSION: u32 = 1;
pub const FRAME_TAG_JSON: u8 = 0x01;
pub const MAX_CLI_FRAME_BYTES: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("ipc io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ipc json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ipc protocol error: {0}")]
    Protocol(String),
    #[error("unsupported platform transport")]
    UnsupportedPlatform,
}

/// Resolves the canonical owner-only local socket path (macOS & Linux).
pub fn default_socket_path() -> PathBuf {
    if let Ok(override_path) = std::env::var("AEROCAST_SOCKET") {
        return PathBuf::from(override_path);
    }
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
        let candidate = home.join(".local/state/aerocast/s.sock");
        if candidate.as_os_str().len() <= 103 {
            return candidate;
        }
        return std::env::temp_dir().join("aerocast/s.sock");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            return PathBuf::from(xdg).join("aerocast/s.sock");
        }
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
        return home.join(".local/state/aerocast/s.sock");
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(r"\\.\pipe\aerocast-default")
    }
}

/// Resolves sibling AeroGrid socket path when running on macOS/Linux.
pub fn discover_aerogrid_socket() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let p = dirs::home_dir()?.join(".local/state/aerogrid/s.sock");
        return p.exists().then_some(p);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(xdg).join("aerogrid/aerogrid.sock");
            if p.exists() {
                return Some(p);
            }
        }
        let p = dirs::home_dir()?.join(".local/state/aerogrid/aerogrid.sock");
        return p.exists().then_some(p);
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub fn encode_json_frame<T: serde::Serialize>(msg: &T, max_frame: usize) -> Result<Vec<u8>, IpcError> {
    let payload = serde_json::to_vec(msg)?;
    let frame_len = payload
        .len()
        .checked_add(1)
        .ok_or_else(|| IpcError::Protocol("frame length overflow".into()))?;
    if frame_len > max_frame {
        return Err(IpcError::Protocol(format!(
            "frame size {frame_len} exceeds limit {max_frame}"
        )));
    }
    let mut buf = Vec::with_capacity(4 + frame_len);
    buf.extend_from_slice(&(frame_len as u32).to_le_bytes());
    buf.push(FRAME_TAG_JSON);
    buf.extend_from_slice(&payload);
    Ok(buf)
}

pub fn read_json_frame_sync<R: Read, T: serde::de::DeserializeOwned>(
    reader: &mut R,
    max_frame: usize,
) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    // Reject len < 1 || len > max_frame BEFORE allocation!
    if len < 1 || len > max_frame {
        return Err(IpcError::Protocol(format!("invalid frame length {len}")));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    if body[0] != FRAME_TAG_JSON {
        return Err(IpcError::Protocol(format!(
            "unexpected frame tag 0x{:02x}",
            body[0]
        )));
    }
    Ok(serde_json::from_slice(&body[1..])?)
}

/// Blocking `std` IPC client used by `cast-cli` (`< 5 ms` round-trip, zero Tokio).
#[cfg(unix)]
pub fn send_request_sync(socket_path: &Path, req: &IpcRequest) -> Result<IpcResponse, IpcError> {
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;

    // Explicit v1 connection handshake
    stream.write_all(&IPC_VERSION.to_le_bytes())?;
    let mut status_buf = [0u8; 4];
    stream.read_exact(&mut status_buf)?;
    let status = u32::from_le_bytes(status_buf);
    if status != 0 {
        return Err(IpcError::Protocol(format!("handshake rejected with status {status}")));
    }

    let frame = encode_json_frame(req, MAX_CLI_FRAME_BYTES)?;
    stream.write_all(&frame)?;
    stream.flush()?;

    read_json_frame_sync(&mut stream, MAX_CLI_FRAME_BYTES)
}

#[cfg(not(unix))]
pub fn send_request_sync(_socket_path: &Path, _req: &IpcRequest) -> Result<IpcResponse, IpcError> {
    Err(IpcError::UnsupportedPlatform)
}

/// Async Tokio Unix Domain Socket server (`server` feature, used by `cast-daemon`).
#[cfg(all(feature = "server", unix))]
pub mod server {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;
    use tokio::sync::Semaphore;

    const MAX_CONCURRENT_CLI_CONNS: usize = 64;

    pub async fn serve_unix<F>(socket_path: PathBuf, handler: F) -> Result<(), IpcError>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        if socket_path.exists() {
            let _ = std::fs::remove_file(&socket_path);
        }
        let listener = UnixListener::bind(&socket_path)?;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;
        let handler = Arc::new(handler);
        let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_CLI_CONNS));

        loop {
            let permit = match sem.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => break,
            };
            let (mut stream, _) = listener.accept().await?;
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let _permit = permit;
                // Enforce mutual peer UID check (same-UID only)
                if let Ok(cred) = stream.peer_cred() {
                    if let Ok(meta) = std::fs::metadata("/proc/self") {
                        use std::os::unix::fs::MetadataExt;
                        if cred.uid() != meta.uid() {
                            return;
                        }
                    }
                }
                let _ = tokio::time::timeout(IO_TIMEOUT, async move {
                    let mut ver_buf = [0u8; 4];
                    if stream.read_exact(&mut ver_buf).await.is_err() {
                        return;
                    }
                    let ver = u32::from_le_bytes(ver_buf);
                    if ver != IPC_VERSION {
                        let _ = stream.write_all(&1u32.to_le_bytes()).await;
                        return;
                    }
                    if stream.write_all(&0u32.to_le_bytes()).await.is_err() {
                        return;
                    }

                    let mut len_buf = [0u8; 4];
                    if stream.read_exact(&mut len_buf).await.is_err() {
                        return;
                    }
                    let len = u32::from_le_bytes(len_buf) as usize;
                    if len < 1 || len > MAX_CLI_FRAME_BYTES {
                        return;
                    }
                    let mut body = vec![0u8; len];
                    if stream.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    if body[0] != FRAME_TAG_JSON {
                        return;
                    }
                    let req: IpcRequest = match serde_json::from_slice(&body[1..]) {
                        Ok(r) => r,
                        Err(e) => {
                            let resp = IpcResponse::Error {
                                code: "bad_request".into(),
                                message: e.to_string(),
                            };
                            if let Ok(frame) = encode_json_frame(&resp, MAX_CLI_FRAME_BYTES) {
                                let _ = stream.write_all(&frame).await;
                            }
                            return;
                        }
                    };
                    let Ok(resp) = tokio::task::spawn_blocking(move || h(req)).await else {
                        return;
                    };
                    if let Ok(frame) = encode_json_frame(&resp, MAX_CLI_FRAME_BYTES) {
                        let _ = stream.write_all(&frame).await;
                        let _ = stream.flush().await;
                    }
                })
                .await;
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_length_and_oversized_frames_before_alloc() {
        let mut zero: &[u8] = &[0, 0, 0, 0];
        assert!(read_json_frame_sync::<_, IpcRequest>(&mut zero, MAX_CLI_FRAME_BYTES).is_err());

        let mut huge: &[u8] = &[0xFF, 0xFF, 0xFF, 0x7F];
        assert!(read_json_frame_sync::<_, IpcRequest>(&mut huge, MAX_CLI_FRAME_BYTES).is_err());

        // Unexpected frame tag 0x99 must be rejected
        let mut bad_tag: &[u8] = &[3, 0, 0, 0, 0x99, b'{', b'}'];
        assert!(read_json_frame_sync::<_, IpcRequest>(&mut bad_tag, MAX_CLI_FRAME_BYTES).is_err());
    }

    #[cfg(all(feature = "server", unix))]
    #[tokio::test]
    async fn uds_roundtrip_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("test.sock");
        let sock_srv = sock.clone();
        let handle = tokio::spawn(async move {
            let _ = server::serve_unix(sock_srv, |req| match req {
                IpcRequest::Status => IpcResponse::Ok {
                    message: Some("alive".into()),
                    data: None,
                },
                _ => IpcResponse::Error {
                    code: "unexpected".into(),
                    message: "nope".into(),
                },
            })
            .await;
        });

        for _ in 0..40 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let sock_cli = sock.clone();
        let resp = tokio::task::spawn_blocking(move || send_request_sync(&sock_cli, &IpcRequest::Status))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            resp,
            IpcResponse::Ok {
                message: Some("alive".into()),
                data: None
            }
        );
        handle.abort();
    }
}
