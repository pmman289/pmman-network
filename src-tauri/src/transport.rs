//! Single-line IPC. A broken helper cannot block the window thread, accumulate
//! unlimited data, or redirect a password to another process owning the pipe.
use pmman_protocol::{Action, IpcRequest, IpcResponse, IPC_MAX_REQUEST, IPC_MAX_RESPONSE};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};

fn budget(action: &Action) -> Duration {
    Duration::from_secs(match action {
        // Registration alone can spend 90 s awaiting old address cleanup.
        Action::Connect => 240,
        Action::Status | Action::CancelConnect => 8,
        Action::CheckUpdate | Action::DownloadUpdate => 15,
        Action::PrepareExit | Action::Logout | Action::Disconnect => 90,
        _ => 60,
    })
}

#[cfg(windows)]
async fn open(pid: u32) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    for attempt in 0..50 {
        match ClientOptions::new().open(pmman_protocol::WINDOWS_PIPE_NAME) {
            Ok(pipe) => {
                let mut owner = 0;
                // SAFETY: the owning client and the output u32 live for this call.
                let ok = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut owner) };
                if ok == 0 || owner != pid {
                    return Err("后台服务身份不匹配，已停止发送请求".into());
                }
                return Ok(pipe);
            }
            Err(error) if matches!(error.raw_os_error(), Some(2 | 231)) && attempt < 49 => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => {
                return Err(match error.raw_os_error() {
                    Some(231) => "后台服务繁忙，请稍后重试（IPC 231）".into(),
                    Some(5) => "无法访问后台服务，请退出 Pmman Network 后重新打开（IPC 5）".into(),
                    _ => format!("无法连接后台服务：{error}"),
                })
            }
        }
    }
    Err("等待后台服务超时".into())
}

#[cfg(unix)]
async fn open(pid: u32) -> Result<tokio::net::UnixStream, String> {
    let stream = tokio::net::UnixStream::connect(pmman_protocol::UNIX_SOCKET_PATH)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(owner) = stream.peer_cred().map_err(|e| e.to_string())?.pid() {
        if owner as u32 != pid {
            return Err("后台服务身份不匹配".into());
        }
    }
    Ok(stream)
}

fn encode(request: &IpcRequest) -> Result<Vec<u8>, String> {
    let mut data = serde_json::to_vec(request).map_err(|_| "后台请求编码失败")?;
    if data.len() >= IPC_MAX_REQUEST {
        return Err("后台请求过大，请减少一次提交的内容".into());
    }
    data.push(b'\n');
    Ok(data)
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    request: Vec<u8>,
) -> Result<IpcResponse, String> {
    stream
        .write_all(&request)
        .await
        .map_err(|_| "向后台服务写入请求失败")?;
    drop(request);
    stream.flush().await.map_err(|_| "向后台服务提交请求失败")?;
    let mut line = Vec::new();
    let limited = stream.take(IPC_MAX_RESPONSE as u64 + 1);
    BufReader::new(limited)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| "读取后台响应失败")?;
    if line.len() > IPC_MAX_RESPONSE {
        return Err("后台服务响应过大".into());
    }
    if line.last() != Some(&b'\n') {
        return Err("后台服务未返回完整响应".into());
    }
    serde_json::from_slice(&line).map_err(|_| "后台服务响应格式无效".into())
}

pub(super) async fn probe_version(expected: &str) -> bool {
    let Ok(Ok(pid)) =
        tauri::async_runtime::spawn_blocking(super::service::start_update_probe).await
    else {
        return false;
    };
    let Ok(data) = encode(&IpcRequest::new(Action::Status)) else {
        return false;
    };
    // Keep the same PID throughout the probe. A slow cold start may outlast
    // the normal connection window, but must not spawn a new helper on retry.
    timeout(Duration::from_secs(22), async {
        loop {
            if let Ok(pipe) = open(pid).await {
                if let Ok(result) = exchange(pipe, data.clone()).await {
                    return result.ok && result.status.client_update.current_version == expected;
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn request(request: IpcRequest) -> Result<IpcResponse, String> {
    let limit = budget(&request.action);
    let data = encode(&request)?;
    let pid = tauri::async_runtime::spawn_blocking(super::service::ensure_running)
        .await
        .map_err(|_| "后台服务启动任务异常")??;
    timeout(limit, async { exchange(open(pid).await?, data).await })
        .await
        .map_err(|_| "后台服务响应超时，正在等待下一次状态同步".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use pmman_protocol::ClientSnapshot;
    use tokio::io::duplex;

    #[tokio::test]
    async fn application_error_preserves_the_authoritative_snapshot() {
        let (client, mut server) = duplex(4096);
        let reply = IpcResponse {
            ok: false,
            status: ClientSnapshot {
                state: "connected".into(),
                tunnel_mode: Some("wireguard".into()),
                ..Default::default()
            },
        };
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.extend_from_slice(b"\r\n");
        server.write_all(&bytes).await.unwrap();
        let result = exchange(client, encode(&IpcRequest::new(Action::Status)).unwrap())
            .await
            .unwrap();
        assert!(!result.ok);
        assert_eq!(result.status.state, "connected");
    }

    #[tokio::test]
    async fn incomplete_and_invalid_payloads_are_not_reflected() {
        for body in [b"private".as_slice(), b"private\n", b""] {
            let (client, mut server) = duplex(1024);
            server.write_all(body).await.unwrap();
            server.shutdown().await.unwrap();
            let error = exchange(client, vec![b'\n']).await.unwrap_err();
            assert!(!error.contains("private"));
        }
    }

    #[tokio::test]
    async fn read_limit_is_independent_of_terminator_and_a_stalled_service_can_be_cancelled() {
        let (client, mut server) = duplex(IPC_MAX_RESPONSE + 8);
        server
            .write_all(&vec![b'a'; IPC_MAX_RESPONSE + 1])
            .await
            .unwrap();
        let error = exchange(client, vec![b'\n']).await.unwrap_err();
        assert!(error.contains("过大"));
        let (client, _server) = duplex(128);
        assert!(
            timeout(Duration::from_millis(30), exchange(client, vec![b'\n']))
                .await
                .is_err()
        );
    }

    #[test]
    fn serialized_request_limit_includes_escapes_and_newline() {
        let request = IpcRequest::login("account".into(), "\n".repeat(IPC_MAX_REQUEST / 2));
        assert!(encode(&request).is_err());
        assert!(budget(&Action::Connect) > Duration::from_secs(90));
    }
}
