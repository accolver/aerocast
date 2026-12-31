//! Shared asynchronous IPC framing and Windows named-pipe policy.
use super::*;
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

#[cfg(any(windows, test))]
pub fn local_pipe_name(path: &Path) -> Result<&str, IpcError> {
    let name = path.to_str().and_then(|s| s.strip_prefix(r"\\.\pipe\"));
    name.filter(|&s| {
        (1..=240).contains(&s.len())
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
    .ok_or_else(|| IpcError::Protocol("invalid local pipe name".into()))
}

#[cfg(any(windows, test))]
pub(super) fn validate_path(path: &Path) -> Result<(), IpcError> {
    local_pipe_name(path).map(|_| ())
}

#[cfg(any(windows, test))]
pub(super) fn verify_owner(user: &str, owner: &str) -> Result<(), IpcError> {
    if user.is_empty() || owner != user {
        return Err(IpcError::Protocol("unexpected pipe owner".into()));
    }
    Ok(())
}

#[cfg(any(all(windows, feature = "server"), test))]
pub(super) fn descriptor(sid: &str) -> String {
    // Explicit owner (including elevated tokens), protected DACL, one allow ACE.
    format!("O:{sid}D:P(A;;GA;;;{sid})")
}

async fn frame(stream: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>, IpcError> {
    let len = stream.read_u32_le().await? as usize;
    if !(1..=MAX_CLI_FRAME_BYTES).contains(&len) {
        return Err(IpcError::Protocol(format!("invalid frame length {len}")));
    }
    if stream.read_u8().await? != FRAME_TAG_JSON {
        return Err(IpcError::Protocol("unexpected frame tag".into()));
    }
    let mut payload = vec![0; len - 1];
    stream.read_exact(&mut payload).await?;
    Ok(payload)
}

#[cfg(any(windows, test))]
pub(super) async fn request(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    req: &IpcRequest,
    limit: Duration,
) -> Result<IpcResponse, IpcError> {
    timeout(limit, async {
        stream.write_u32_le(IPC_VERSION).await?;
        if stream.read_u32_le().await? != 0 {
            return Err(IpcError::Protocol("handshake rejected".into()));
        }
        stream
            .write_all(&encode_json_frame(req, MAX_CLI_FRAME_BYTES)?)
            .await?;
        Ok(serde_json::from_slice(&frame(stream).await?)?)
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

#[cfg(any(feature = "server", test))]
pub(super) async fn respond(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    handler: impl FnOnce(IpcRequest) -> IpcResponse + Send + 'static,
    limit: Duration,
) -> Result<(), IpcError> {
    timeout(limit, async {
        if stream.read_u32_le().await? != IPC_VERSION {
            stream.write_u32_le(1).await?;
            return Err(IpcError::Protocol("unsupported IPC version".into()));
        }
        stream.write_u32_le(0).await?;
        let response = match serde_json::from_slice(&frame(stream).await?) {
            Ok(req) => tokio::task::spawn_blocking(move || handler(req))
                .await
                .map_err(io::Error::other)?,
            Err(err) => IpcResponse::Error {
                code: "bad_request".into(),
                message: err.to_string(),
            },
        };
        stream
            .write_all(&encode_json_frame(&response, MAX_CLI_FRAME_BYTES)?)
            .await?;
        stream.flush().await?;
        Ok(())
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}
