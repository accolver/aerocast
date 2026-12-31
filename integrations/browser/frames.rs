//! One little-endian native-messaging frame in each direction. The host
//! announces readiness only after checking the connected client's session.
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const READY: u8 = 1;
pub const MAX_REQUEST: usize = 8192;
pub const MAX_REPLY: usize = 256 * 1024;

pub async fn read(reader: &mut (impl AsyncRead + Unpin), max: usize) -> io::Result<Vec<u8>> {
    let len = reader.read_u32_le().await? as usize;
    if !(1..=max).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload).await?;
    Ok(payload)
}

pub async fn write(
    writer: &mut (impl AsyncWrite + Unpin),
    payload: &[u8],
    max: usize,
) -> io::Result<()> {
    if !(1..=max).contains(&payload.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.write_u32_le(payload.len() as u32).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}
