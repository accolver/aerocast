//! One native port, strictly serial request/response pairing.
use super::frames;
use std::io::{self, Read, Write};
use std::thread;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;

const CLIENT_IO: Duration = Duration::from_secs(1);
const BROWSER_IO: Duration = Duration::from_secs(3);

fn read_reply(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    if !(1..=frames::MAX_REPLY).contains(&len) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub struct Browser {
    requests: mpsc::Sender<Vec<u8>>,
    pub replies: mpsc::Receiver<Vec<u8>>,
}

impl Browser {
    pub fn new(
        mut input: impl Read + Send + 'static,
        mut output: impl Write + Send + 'static,
    ) -> io::Result<Self> {
        // Native stdio can block indefinitely. Keep it off the runtime with
        // one dedicated thread per direction and no unbounded task queues.
        let (send, replies) = mpsc::channel(1);
        thread::Builder::new().spawn(move || {
            while let Ok(reply) = read_reply(&mut input) {
                if send.try_send(reply).is_err() {
                    break;
                }
            }
        })?;
        let (requests, mut receive) = mpsc::channel::<Vec<u8>>(1);
        thread::Builder::new().spawn(move || {
            while let Some(request) = receive.blocking_recv() {
                if output
                    .write_all(&(request.len() as u32).to_le_bytes())
                    .is_err()
                    || output.write_all(&request).is_err()
                    || output.flush().is_err()
                {
                    break;
                }
            }
        })?;
        Ok(Self { requests, replies })
    }

    pub async fn relay(
        &mut self,
        mut client: impl AsyncRead + AsyncWrite + Unpin,
    ) -> io::Result<()> {
        let receive = async {
            client.write_u8(frames::READY).await?;
            frames::read(&mut client, frames::MAX_REQUEST).await
        };
        let Ok(Ok(request)) = timeout(CLIENT_IO, receive).await else {
            return Ok(()); // dropped, stalled or oversized client
        };
        if !serde_json::from_slice::<serde_json::Value>(&request).is_ok_and(|v| v.is_object()) {
            return Ok(());
        }
        self.requests
            .try_send(request)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        // Always consume the response after dispatch, even on cancellation.
        // The protocol has no request IDs: a lost boundary or timeout must
        // terminate this host so a late reply cannot reach another search.
        let reply = timeout(BROWSER_IO, self.replies.recv())
            .await?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let _ = timeout(CLIENT_IO, async {
            frames::write(&mut client, &reply, frames::MAX_REPLY).await?;
            // Keep the pipe open until the client has consumed the write.
            client.read_u8().await
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn native_frames_are_bounded_and_partial_input_closes_the_port() {
        for bad in [0_u32, frames::MAX_REPLY as u32 + 1, u32::MAX, 50] {
            let mut browser = Browser::new(io::Cursor::new(bad.to_le_bytes()), io::sink()).unwrap();
            assert!(browser.replies.recv().await.is_none());
        }
    }

    #[tokio::test]
    async fn invalid_pipe_requests_never_reach_the_browser() {
        let (requests, mut dispatched) = mpsc::channel(1);
        let (_tx, replies) = mpsc::channel(1);
        let mut browser = Browser { requests, replies };
        for frame in [u32::MAX.to_le_bytes().to_vec(), b"\x02\0\0\0[]".to_vec()] {
            let (mut client, server) = duplex(64);
            client.write_all(&frame).await.unwrap();
            browser.relay(server).await.unwrap();
            assert!(dispatched.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn cancelled_client_is_drained_before_the_next_search() {
        let (input, mut replies) = io::pipe().unwrap();
        let (mut requests, output) = io::pipe().unwrap();
        let mut browser = Browser::new(input, output).unwrap();
        let extension = thread::spawn(move || {
            for reply in [b"stale".as_slice(), br#"{"rows":[]}"#] {
                let mut request = [0; 19];
                requests.read_exact(&mut request).unwrap();
                assert_eq!(&request, b"\x0f\0\0\0{\"op\":\"search\"}");
                replies
                    .write_all(&(reply.len() as u32).to_le_bytes())
                    .unwrap();
                replies.write_all(reply).unwrap();
            }
        });
        for cancelled in [true, false] {
            let (mut client, server) = duplex(64);
            let peer = async move {
                assert_eq!(client.read_u8().await.unwrap(), frames::READY);
                frames::write(&mut client, br#"{"op":"search"}"#, frames::MAX_REQUEST)
                    .await
                    .unwrap();
                if !cancelled {
                    let reply = frames::read(&mut client, frames::MAX_REPLY).await.unwrap();
                    assert_eq!(reply, br#"{"rows":[]}"#);
                }
            };
            let (result, ()) = tokio::join!(browser.relay(server), peer);
            result.unwrap();
        }
        extension.join().unwrap();
    }
}
