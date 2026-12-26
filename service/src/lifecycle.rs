//! Coordinate explicit shutdown, updates, and the unexpected loss of the UI.
//! A normal disconnect may revoke asynchronously. A process exit cannot leave
//! those workers or firewall operations running after the helper disappears.
use super::*;

pub(super) fn probe_response(request: IpcRequest) -> IpcResponse {
    IpcResponse {
        ok: matches!(request.action, Action::Status),
        status: ClientSnapshot {
            state: "disconnected".into(),
            client_update: current_client_update(),
            ..Default::default()
        },
    }
}

// Called only after we exclusively own the pipe. Acquire the mutation gate
// before dispatching any IPC request, but never block status on SCM or HTTP.
pub(super) fn start(state: ServiceState) -> io::Result<()> {
    #[cfg(windows)]
    watch_parent(state.clone())?;
    let (ready, held) = std::sync::mpsc::sync_channel(0);
    let worker = state.clone();
    std::thread::Builder::new()
        .name("pmman-startup".into())
        .spawn(move || {
            let _command = worker.command_gate.lock().expect("command gate poisoned");
            if ready.send(()).is_err() {
                return;
            }
            #[cfg(windows)]
            let cleanup = || {
                let _gate = worker
                    .tunnel
                    .session_gate
                    .lock()
                    .expect("session gate poisoned");
                worker.tunnel.cleanup_system()
            };
            #[cfg(not(windows))]
            let cleanup = || Ok(());
            if !recover(&worker, cleanup, || {
                let (login, warning) = match load_login_credentials() {
                    Ok(saved) => (saved, None),
                    Err(_) => {
                        diagnostics::log("auth", "stored_login_unavailable");
                        (None, Some("本机登录状态不可用，请重新登录"))
                    }
                };
                {
                    let mut snapshot = worker.snapshot.lock().expect("service state poisoned");
                    snapshot.auth_restore_pending = login.is_some();
                    snapshot.message = warning
                        .unwrap_or(if login.is_some() {
                            "正在恢复登录状态"
                        } else {
                            "服务已启动，等待用户点击连接"
                        })
                        .into();
                }
                restore_login_in_background(worker.clone(), login);
            }) {
                #[cfg(windows)]
                worker.tunnel.retry_cleanup();
            }
            // Login may proceed while firewall housekeeping completes. The
            // command gate prevents a new tunnel or rule set replacing this one.
            let result = worker.tunnel.sync_port_forward_firewall(&[]);
            let mut snapshot = worker.snapshot.lock().expect("service state poisoned");
            let _ = firewall_sync_response(&mut snapshot, "startup", result);
        })?;
    held.recv()
        .map_err(|_| io::Error::other("startup worker failed"))?;
    Ok(())
}

pub(super) fn recover(
    state: &ServiceState,
    cleanup: impl FnOnce() -> Result<(), String>,
    restore: impl FnOnce(),
) -> bool {
    if cleanup().is_err() {
        diagnostics::log("lifecycle", "startup_cleanup_failed");
        state.tunnel.cleanup_pending.store(true, Ordering::Release);
        let mut snapshot = state.snapshot.lock().expect("service state poisoned");
        snapshot.auth_restore_pending = false;
        apply_remote_revocation(state, &mut snapshot);
        return false;
    }
    restore();
    true
}

pub(super) struct ExitCleanup {
    pub remote: Option<String>,
    pub firewall: Result<(), String>,
}

pub(super) fn finish_exit(state: &ServiceState) -> Result<ExitCleanup, String> {
    state.tunnel.remove()?;
    let remote = state.tunnel.wait_for_revocations();
    let _gate = state
        .tunnel
        .session_gate
        .lock()
        .map_err(|_| "隧道状态不可用")?;
    // The interface is gone. A failed removal of its scoped firewall rules
    // is an actionable warning, not evidence that the tunnel is still live.
    let firewall = state.tunnel.sync_port_forward_firewall(&[]);
    if firewall.is_err() {
        diagnostics::log("firewall", "exit_cleanup_failed");
    }
    Ok(ExitCleanup { remote, firewall })
}

pub(super) fn exit_response(
    mut snapshot: ClientSnapshot,
    result: Result<ExitCleanup, String>,
) -> IpcResponse {
    match result {
        Ok(done) => {
            clear_connection(&mut snapshot);
            snapshot.message = done
                .remote
                .map(|e| format!("本机已断开，主控撤销尚未确认：{e}"))
                .unwrap_or_else(|| {
                    if done.firewall.is_err() {
                        "本机已断开，防火墙规则清理未确认".into()
                    } else {
                        "可以安全退出".into()
                    }
                });
            firewall_sync_response(&mut snapshot, "exit", done.firewall)
        }
        Err(error) => {
            snapshot.message = format!("清理未完成，请稍后重试退出：{error}");
            IpcResponse {
                ok: false,
                status: snapshot,
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn watch_parent(state: ServiceState) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE},
    };
    let Some(raw) = env::var_os("PMMAN_UI_PARENT_PID") else {
        return Ok(());
    };
    let pid = raw
        .to_str()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&v| v > 0 && v != std::process::id())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid UI process ID"))?;
    // Hold a process object, not a PID that can be recycled while waiting.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let owned = handle as usize;
    std::thread::spawn(move || {
        let code = unsafe {
            let result = WaitForSingleObject(owned as _, INFINITE);
            CloseHandle(owned as _);
            result
        };
        diagnostics::log(
            "lifecycle",
            if code == WAIT_OBJECT_0 {
                "ui_exited"
            } else {
                "ui_wait_failed"
            },
        );
        state
            .tunnel
            .connect_cancelled
            .store(true, Ordering::Release);
        let _command = state.command_gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut cleared = false;
        for _ in 0..2 {
            if finish_exit(&state).is_ok() {
                cleared = true;
                break;
            }
            diagnostics::log("lifecycle", "orphan_cleanup_retry");
        }
        diagnostics::log(
            "lifecycle",
            if cleared {
                "orphan_cleanup_complete"
            } else {
                "orphan_cleanup_failed"
            },
        );
        std::process::exit(if cleared { 0 } else { 1 });
    });
    Ok(())
}
