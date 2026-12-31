use super::*;
use std::io;
use tokio::net::windows::named_pipe::ClientOptions;

use security::user_sid;

#[path = "../../../integrations/browser/pipe.rs"]
pub mod browser;

pub(super) fn endpoint() -> io::Result<PathBuf> {
    let sid = user_sid()?;
    let session = security::session_id()?;
    Ok(PathBuf::from(format!(r"\\.\pipe\aerocast-{sid}-{session}")))
}

#[cfg(all(test, feature = "server"))]
#[tokio::test]
async fn owner_only_roundtrip_and_duplicate_listener_rejected() {
    let path = PathBuf::from(format!(r"\\.\pipe\aerocast-test-{}", std::process::id()));
    let server = serve_windows(path.clone(), |req| {
        assert!(matches!(req, IpcRequest::Status));
        IpcResponse::Ok {
            message: None,
            data: None,
        }
    });
    tokio::select! {
        biased;
        result = server => panic!("listener stopped: {result:?}"),
        _ = async {
            // Biased polling above binds the first instance before this branch.
            assert!(tokio::time::timeout(IO_TIMEOUT, serve_windows(path.clone(), |_| unreachable!()))
                .await.unwrap().is_err());
            let response = tokio::task::spawn_blocking(move || send_request_sync(&path, &IpcRequest::Status))
                .await.unwrap().unwrap();
            assert!(matches!(response, IpcResponse::Ok { .. }));
        } => {}
    }
}

/// Use a dedicated runtime so blocking callers inside Tokio also work.
pub fn send_request_sync(path: &Path, req: &IpcRequest) -> Result<IpcResponse, IpcError> {
    pipe::validate_path(path)?;
    let sid = user_sid()?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .enable_time()
                    .build()?
                    .block_on(async {
                        // Tokio opens with identification-only SQOS. Check the
                        // connected object, not a PID or a name that can race.
                        let mut stream = ClientOptions::new().open(path)?;
                        pipe::verify_owner(&sid, &security::owner(&stream)?)?;
                        security::prepare_request(&stream, req)?;
                        pipe::request(&mut stream, req, IO_TIMEOUT).await
                    })
            })?
            .join()
            .map_err(|_| io::Error::other("IPC worker panicked"))?
    })
}

#[cfg(feature = "server")]
pub async fn serve_windows<F>(path: PathBuf, handler: F) -> Result<(), IpcError>
where
    F: Fn(IpcRequest) -> IpcResponse + Send + Sync + 'static,
{
    use std::sync::Arc;
    use tokio::io::AsyncReadExt;
    use tokio::sync::Semaphore;

    pipe::validate_path(&path)?;
    let sid = user_sid()?;
    let handler = Arc::new(handler);
    let slots = Arc::new(Semaphore::new(64));
    let mut listener = security::create(&path, &sid, true)?;
    loop {
        let permit = Arc::new(
            slots
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?,
        );
        let connected = listener.connect().await;
        // Keep at least one instance alive so nobody can replace the pipe.
        let next = security::create(&path, &sid, false)?;
        let mut stream = std::mem::replace(&mut listener, next);
        if let Err(e) = connected {
            if matches!(
                e.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
            ) {
                continue;
            }
            return Err(e.into());
        }
        if !security::local_client(&stream) {
            continue;
        }
        let handler = handler.clone();
        tokio::spawn(async move {
            let handler_permit = permit.clone();
            let response = pipe::respond(
                &mut stream,
                move |req| {
                    // A timed-out blocking handler still occupies its slot.
                    let _permit = handler_permit;
                    handler(req)
                },
                IO_TIMEOUT,
            )
            .await;
            // Let the peer consume pending overlapped writes before closing.
            if response.is_ok() {
                let _ = tokio::time::timeout(IO_TIMEOUT, stream.read_u8()).await;
            }
            drop(permit);
        });
    }
}

// The only FFI boundary: process token, pipe security descriptor and owner.
#[allow(unsafe_code)]
mod security {
    use super::*;
    use std::ffi::CStr;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use tokio::net::windows::named_pipe::NamedPipeClient;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::*, *},
        System::{
            Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId},
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
        },
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    };

    pub(super) fn session_id() -> io::Result<u32> {
        let mut id = 0;
        // SAFETY: The current process is alive and id is writable.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(id)
    }

    #[cfg(feature = "server")]
    pub(super) fn local_client(server: &tokio::net::windows::named_pipe::NamedPipeServer) -> bool {
        use windows_sys::Win32::System::Pipes::GetNamedPipeClientSessionId;
        let mut client = 0;
        // SAFETY: The connected pipe stays borrowed throughout the query.
        (unsafe { GetNamedPipeClientSessionId(server.as_raw_handle(), &mut client) != 0 })
            && session_id().is_ok_and(|ours| ours == client)
    }

    pub(super) fn prepare_request(stream: &NamedPipeClient, req: &IpcRequest) -> io::Result<()> {
        let mut server = 0;
        let handle = stream.as_raw_handle();
        // SAFETY: This is the same live pipe handle whose owner we just verified.
        if unsafe { GetNamedPipeServerSessionId(handle, &mut server) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if server != session_id()? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if matches!(
            req,
            IpcRequest::Show
                | IpcRequest::Toggle
                | IpcRequest::OpenDeeplink { .. }
                | IpcRequest::RunCommand { .. }
        ) {
            let mut pid = 0;
            // SAFETY: Query the connected server, never a caller-supplied PID.
            // Background clients may lack foreground rights; still deliver the request.
            unsafe {
                if GetNamedPipeServerProcessId(handle, &mut pid) != 0 && pid != 0 && pid != u32::MAX
                {
                    AllowSetForegroundWindow(pid);
                }
            }
        }
        Ok(())
    }

    // SAFETY: caller must keep the backing token or descriptor alive.
    unsafe fn sid_string(sid: PSID) -> io::Result<String> {
        if sid.is_null() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut text = null_mut();
        // SAFETY: successful conversion returns a LocalAlloc'd C string.
        unsafe {
            if ConvertSidToStringSidA(sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let result = CStr::from_ptr(text.cast()).to_str().map(str::to_owned);
            LocalFree(text.cast());
            result.map_err(io::Error::other)
        }
    }

    pub(crate) fn user_sid() -> io::Result<String> {
        let mut token = null_mut();
        // SAFETY: token is owned on success; the aligned buffer includes
        // space for the variable-length SID following TOKEN_USER.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(token);
            #[repr(C)]
            struct User {
                info: TOKEN_USER,
                sid: [u8; SECURITY_MAX_SID_SIZE as usize],
            }
            let mut user = std::mem::MaybeUninit::<User>::uninit();
            let mut size = 0;
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of::<User>() as u32,
                &mut size,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            sid_string((*user.as_ptr()).info.User.Sid)
        }
    }

    pub(super) fn owner(client: &NamedPipeClient) -> io::Result<String> {
        let mut owner = null_mut();
        let mut sd = null_mut();
        // SAFETY: the borrowed handle stays open, and owner points into
        // the returned descriptor until LocalFree.
        unsafe {
            let status = GetSecurityInfo(
                client.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut sd,
            );
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let result = sid_string(owner);
            LocalFree(sd);
            result
        }
    }

    #[cfg(feature = "server")]
    pub(super) fn create(
        path: &Path,
        sid: &str,
        first: bool,
    ) -> io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
        use tokio::net::windows::named_pipe::ServerOptions;
        let sddl = std::ffi::CString::new(pipe::descriptor(sid))?;
        let mut sd = null_mut();
        // SAFETY: SDDL is NUL terminated. Both attributes and the converted
        // descriptor live through the synchronous CreateNamedPipe call.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorA(
                sddl.as_ptr().cast(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let mut attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let result = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(path, std::ptr::from_mut(&mut attrs).cast());
            LocalFree(sd);
            result
        }
    }
}
