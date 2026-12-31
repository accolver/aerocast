#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

//! Hardened local IPC (`v1` explicit handshake + length-prefixed framing) and
//! blocking `std` client for `< 5 ms` `cast-cli`, plus optional Tokio server (`server` feature)
//! and AeroGrid sibling IPC discovery.

use cast_protocol::{IpcRequest, IpcResponse};
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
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

/// Resolves the local socket or per-user, per-desktop-session Windows pipe.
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
    #[cfg(windows)]
    {
        // An empty path fails validation; never fall back to a shared pipe.
        windows::endpoint()
            .unwrap_or_default()
    }
    #[cfg(not(any(unix, windows)))]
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

pub fn encode_json_frame<T: serde::Serialize>(
    msg: &T,
    max_frame: usize,
) -> Result<Vec<u8>, IpcError> {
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
        return Err(IpcError::Protocol(format!(
            "handshake rejected with status {status}"
        )));
    }

    let frame = encode_json_frame(req, MAX_CLI_FRAME_BYTES)?;
    stream.write_all(&frame)?;
    stream.flush()?;

    read_json_frame_sync(&mut stream, MAX_CLI_FRAME_BYTES)
}

#[cfg(any(windows, feature = "server", test))]
mod pipe;
#[cfg(windows)]
pub use pipe::local_pipe_name;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::browser;
#[cfg(windows)]
pub use windows::send_request_sync;
#[cfg(all(feature = "server", windows))]
pub mod server {
    pub use super::windows::serve_windows;
}

#[cfg(not(any(unix, windows)))]
pub fn send_request_sync(_socket_path: &Path, _req: &IpcRequest) -> Result<IpcResponse, IpcError> {
    Err(IpcError::UnsupportedPlatform)
}

/// Async Tokio Unix Domain Socket server (`server` feature, used by `cast-daemon`).
#[cfg(all(feature = "server", unix))]
pub mod server {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::sync::Arc;
    use tokio::net::UnixListener;
    use tokio::sync::Semaphore;

    const MAX_CONCURRENT_CLI_CONNS: usize = 64;

    pub async fn serve_unix<F>(socket_path: PathBuf, handler: F) -> Result<(), IpcError>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
    {
        let uid = rustix::process::geteuid().as_raw();
        if let Some(parent) = socket_path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            let meta = std::fs::symlink_metadata(parent)?;
            if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
                return Err(IpcError::Protocol("unsafe IPC directory".into()));
            }
        }
        if let Ok(meta) = std::fs::symlink_metadata(&socket_path) {
            if !meta.file_type().is_socket() || meta.uid() != uid {
                return Err(IpcError::Protocol(
                    "refusing to replace non-owned socket or file".into(),
                ));
            }
            match tokio::net::UnixStream::connect(&socket_path).await {
                Ok(_) => return Err(IpcError::Protocol("daemon already running".into())),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&socket_path)?;
                }
                Err(e) => return Err(e.into()),
            }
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
            let (mut stream, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                if !stream.peer_cred().is_ok_and(|cred| cred.uid() == uid) {
                    return;
                }
                // A timed-out connection can still have a running blocking handler.
                let permit = Arc::new(permit);
                let handler_permit = permit.clone();
                let _ = pipe::respond(
                    &mut stream,
                    move |req| {
                        let _permit = handler_permit;
                        h(req)
                    },
                    IO_TIMEOUT,
                )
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
    fn windows_endpoint_is_local_and_owner_must_match() {
        assert!(pipe::validate_path(Path::new(r"\\.\pipe\aerocast-test")).is_ok());
        for path in [
            r"\\host\pipe\aerocast",
            r"\\.\pipe\",
            r"\\.\pipe\a\b",
            r"\\.\pipe\..\file",
            r"\\.\pipe\a/b",
            "\\\\.\\pipe\\a\0b",
            "file",
        ] {
            assert!(pipe::validate_path(Path::new(path)).is_err(), "{path:?}");
        }
        assert!(pipe::verify_owner("S-1-5-21-1", "S-1-5-21-1").is_ok());
        assert!(pipe::verify_owner("S-1-5-21-1", "S-1-5-21-2").is_err());
        assert!(pipe::verify_owner("", "").is_err());
        assert_eq!(
            pipe::descriptor("S-1-5-21-1"),
            "O:S-1-5-21-1D:P(A;;GA;;;S-1-5-21-1)"
        );
    }

    #[tokio::test]
    async fn windows_pipe_protocol_roundtrip_and_bounds() {
        use tokio::io::AsyncWriteExt;
        let (mut client, mut server) = tokio::io::duplex(32);
        let (response, result) = tokio::join!(
            pipe::request(&mut client, &IpcRequest::Status, IO_TIMEOUT),
            pipe::respond(
                &mut server,
                |req| {
                    assert!(matches!(req, IpcRequest::Status));
                    IpcResponse::Ok {
                        message: None,
                        data: None,
                    }
                },
                IO_TIMEOUT
            )
        );
        result.unwrap();
        assert!(matches!(response.unwrap(), IpcResponse::Ok { .. }));
        for length in [0u32, MAX_CLI_FRAME_BYTES as u32 + 1] {
            let (mut client, mut server) = tokio::io::duplex(32);
            client.write_u32_le(IPC_VERSION).await.unwrap();
            client.write_u32_le(length).await.unwrap();
            assert!(matches!(
                pipe::respond(&mut server, |_| unreachable!(), IO_TIMEOUT).await,
                Err(IpcError::Protocol(_))
            ));
        }
    }

    #[tokio::test]
    async fn windows_pipe_stalled_peers_time_out() {
        let (mut client, mut server) = tokio::io::duplex(32);
        let limit = Duration::from_millis(10);
        let err = pipe::respond(&mut server, |_| unreachable!(), limit)
            .await
            .unwrap_err();
        assert!(matches!(err, IpcError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut));
        let err = pipe::request(&mut client, &IpcRequest::Status, limit)
            .await
            .unwrap_err();
        assert!(matches!(err, IpcError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut));
    }

    #[cfg(all(feature = "server", unix))]
    #[tokio::test]
    async fn never_remove_regular_files_at_socket_path() {
        let dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("test.sock");
        std::fs::write(&path, "user data").unwrap();
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            server::serve_unix(path.clone(), |_| unreachable!()),
        )
        .await;
        assert!(matches!(result, Ok(Err(_))));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "user data");
    }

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
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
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
        let resp =
            tokio::task::spawn_blocking(move || send_request_sync(&sock_cli, &IpcRequest::Status))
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
