//! Create access-controlled IPC endpoints and hand accepted streams to the bounded transport.
use super::*;
#[cfg(not(windows))]
use pmman_protocol::UNIX_SOCKET_PATH;
#[cfg(windows)]
use pmman_protocol::WINDOWS_PIPE_NAME;

#[cfg(windows)]
pub(super) fn current_user_pipe_sddl() -> io::Result<String> {
    use std::ffi::CStr;
    use windows_sys::core::PSTR;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_INSUFFICIENT_BUFFER};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidA;
    use windows_sys::Win32::Security::{
        GetTokenInformation, IsValidSid, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        let mut length = 0u32;
        let first =
            unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut length) };
        if first != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u8; length as usize];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "当前进程令牌没有有效用户 SID",
            ));
        }
        let mut sid_text: PSTR = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidA(sid, &mut sid_text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let value = unsafe { CStr::from_ptr(sid_text.cast()) }
            .to_str()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "用户 SID 不是有效文本"))?
            .to_owned();
        unsafe { windows_sys::Win32::Foundation::LocalFree(sid_text.cast()) };
        Ok(format!("D:P(A;;GA;;;{value})"))
    })();
    unsafe { CloseHandle(token) };
    result
}

#[cfg(windows)]
pub(super) async fn run_listener(
    on_bound: impl FnOnce() -> io::Result<()>,
    dispatch: impl Fn(IpcRequest) -> IpcResponse + Clone + Send + 'static,
) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    let sddl_text = current_user_pipe_sddl()?;
    let sddl: Vec<u16> = std::ffi::OsStr::new(&sddl_text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let valid = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if valid == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let result = async {
        let mut create = |first| {
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .access_outbound(true)
                .access_inbound(true);
            unsafe {
                options.create_with_security_attributes_raw(
                    WINDOWS_PIPE_NAME,
                    (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
                )
            }
        };
        let transport = new_ipc_transport();
        let mut pending = create(true)?;
        // The pipe owner alone may clean up stale resources or restore login.
        on_bound()?;
        loop {
            let connected = pending.connect().await;
            // Keep ownership of the pipe name and an accepting instance even
            // while another client performs a slow tunnel operation.
            let next = create(false)?;
            let server = std::mem::replace(&mut pending, next);
            if let Err(error) = connected {
                diagnostics::log(
                    "ipc_transport",
                    &format!("pipe_connect_failed kind={:?}", error.kind()),
                );
                continue;
            }
            let _ = transport.try_spawn(server, dispatch.clone());
        }
    }
    .await;
    unsafe { windows_sys::Win32::Foundation::LocalFree(descriptor.cast()) };
    result
}

#[cfg(not(windows))]
pub(super) async fn run_listener(
    on_bound: impl FnOnce() -> io::Result<()>,
    dispatch: impl Fn(IpcRequest) -> IpcResponse + Clone + Send + 'static,
) -> io::Result<()> {
    use tokio::net::UnixListener;
    let _ = fs::remove_file(UNIX_SOCKET_PATH);
    let listener = UnixListener::bind(UNIX_SOCKET_PATH)?;
    // The helper has permission to configure the local tunnel. Do not leave
    // the default umask-dependent socket mode in place, otherwise another
    // local account could issue IPC commands as this user.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(UNIX_SOCKET_PATH, fs::Permissions::from_mode(0o600))?;
    let transport = new_ipc_transport();
    on_bound()?;
    loop {
        let (stream, _) = listener.accept().await?;
        let _ = transport.try_spawn(stream, dispatch.clone());
    }
}

pub(super) fn new_ipc_transport() -> ipc_transport::IpcTransport {
    ipc_transport::IpcTransport::new(ipc_transport::TransportConfig::default(), |error| {
        diagnostics::log("ipc_transport", &error.to_string());
    })
}
