//! Private Search Browser transport, using cast-ipc's Windows pipe security.
use super::{ClientOptions, IpcRequest, pipe, security};
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(feature = "server")]
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::time::{sleep, timeout};
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

#[path = "frames.rs"]
mod frames;

struct Endpoint {
    sid: String,
    path: PathBuf,
}

impl Endpoint {
    fn current() -> io::Result<Self> {
        // Never use the daemon's AEROCAST_SOCKET override for browser data.
        let sid = security::user_sid()?;
        let session = security::session_id()?;
        let path = PathBuf::from(format!(r"\\.\pipe\aerocast-browser-{sid}-{session}"));
        Ok(Self { sid, path })
    }

    fn verify_server(&self, stream: &NamedPipeClient) -> io::Result<()> {
        pipe::verify_owner(&self.sid, &security::owner(stream)?)
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        // Reuse the connected-handle session check without granting foreground
        // rights. No daemon IPC message is sent to the browser host.
        security::prepare_request(stream, &IpcRequest::Status)
    }

    async fn exchange(&self, payload: &[u8]) -> io::Result<Vec<u8>> {
        let mut stream = loop {
            // Identification-only SQOS, just as for the daemon connection.
            match ClientOptions::new().open(&self.path) {
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    sleep(Duration::from_millis(20)).await;
                }
                result => break result?,
            }
        };
        self.verify_server(&stream)?;
        if stream.read_u8().await? != frames::READY {
            return Err(io::ErrorKind::InvalidData.into());
        }
        frames::write(&mut stream, payload, frames::MAX_REQUEST).await?;
        frames::read(&mut stream, frames::MAX_REPLY).await
    }
}

/// One request per pipe. Dropping the future disconnects a cancelled search,
/// even while waiting for the host to finish draining the previous reply.
pub async fn request(payload: &[u8]) -> io::Result<Vec<u8>> {
    timeout(
        Duration::from_secs(2),
        Endpoint::current()?.exchange(payload),
    )
    .await?
}

#[cfg(feature = "server")]
pub struct Listener {
    endpoint: Endpoint,
    next: NamedPipeServer,
}

#[cfg(feature = "server")]
impl Listener {
    pub fn bind() -> io::Result<Self> {
        Self::bind_endpoint(Endpoint::current()?)
    }

    fn bind_endpoint(endpoint: Endpoint) -> io::Result<Self> {
        // Protected user-only DACL, explicit user owner, reject remote clients
        // and refuse to replace an existing host (including another profile).
        let next = security::create(&endpoint.path, &endpoint.sid, true)?;
        Ok(Self { endpoint, next })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        loop {
            let connected = self.next.connect().await;
            // Retain ownership of the name across disconnects. At most one
            // client is served and one can wait for the readiness byte.
            let next = security::create(&self.endpoint.path, &self.endpoint.sid, false)?;
            let client = std::mem::replace(&mut self.next, next);
            match connected {
                Ok(()) if security::local_client(&client) => return Ok(client),
                Ok(()) => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                    ) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

#[cfg(all(test, feature = "server"))]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn endpoint() -> Endpoint {
        let mut endpoint = Endpoint::current().unwrap();
        endpoint
            .path
            .as_mut_os_string()
            .push(format!("-test-{}", std::process::id()));
        endpoint
    }

    #[tokio::test]
    async fn browser_pipe_is_exclusive_and_verifies_owner_before_sending() {
        let mut listener = Listener::bind_endpoint(endpoint()).unwrap();
        assert!(Listener::bind_endpoint(endpoint()).is_err());
        let stream = ClientOptions::new().open(&endpoint().path).unwrap();
        let mut wrong_owner = endpoint();
        wrong_owner.sid = "S-1-0-0".into();
        assert_eq!(
            wrong_owner.verify_server(&stream).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(listener.accept().await.unwrap());
        drop(stream);
        let host = async {
            let mut client = listener.accept().await.unwrap();
            client.write_u8(frames::READY).await.unwrap();
            assert_eq!(
                frames::read(&mut client, frames::MAX_REQUEST)
                    .await
                    .unwrap(),
                b"{}"
            );
            frames::write(&mut client, b"{\"rows\":[]}", frames::MAX_REPLY)
                .await
                .unwrap();
            let _ = client.read_u8().await;
        };
        let client = async {
            assert_eq!(endpoint().exchange(b"{}").await.unwrap(), b"{\"rows\":[]}");
        };
        timeout(Duration::from_secs(5), async { tokio::join!(host, client) })
            .await
            .unwrap();
    }
}
