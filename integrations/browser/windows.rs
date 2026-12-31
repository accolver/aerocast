//! Native-messaging executable for the optional Windows browser companion.
#![forbid(unsafe_code)]

#[cfg(any(windows, test))]
mod frames;
#[cfg(any(windows, test))]
mod native;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsHandle;

    // Use raw binary pipes, independent of the console encoding and the
    // standard streams' global locks (including during process shutdown).
    let input = File::from(io::stdin().as_handle().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_handle().try_clone_to_owned()?);
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?
        .block_on(async {
            let mut listener = cast_ipc::browser::Listener::bind()?;
            let mut browser = native::Browser::new(input, output)?;
            loop {
                let client = tokio::select! {
                    biased;
                    // Native port closed, malformed or unsolicited reply.
                    _ = browser.replies.recv() => return Ok(()),
                    client = listener.accept() => client?,
                };
                browser.relay(client).await?;
            }
        })
}

#[cfg(not(windows))]
fn main() -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
