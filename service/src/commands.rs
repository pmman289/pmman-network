//! One mutation at a time. Reads and cancellation remain available while
//! a blocking operation works on a private snapshot.
use super::*;
mod account;
mod connection;
mod forwarding;
mod tools;

pub(super) fn connection_error_response(
    snapshot: &mut ClientSnapshot,
    error: String,
) -> IpcResponse {
    let cancelled = error == connection_retry::CANCELLED;
    diagnostics::log(
        "connection",
        &format!(
            "{} error={error}",
            if cancelled {
                "connect_cancelled"
            } else {
                "connect_failed"
            }
        ),
    );
    snapshot.state = if cancelled { "disconnected" } else { "error" }.into();
    snapshot.connection_waiting_cleanup = false;
    snapshot.tunnel_mode = None;
    snapshot.message = error;
    // Intentional cancellation must survive send_ipc as a successful outcome;
    // an IPC failure would be converted back to state=error by Tauri.
    IpcResponse {
        ok: cancelled,
        status: snapshot.clone(),
    }
}

pub(super) fn handle_request(state: &ServiceState, request: IpcRequest) -> IpcResponse {
    if matches!(request.action, Action::Status) {
        return handle_request_inner(state, request);
    }
    if matches!(request.action, Action::CancelConnect) {
        let mut status = state.snapshot.lock().expect("service state poisoned");
        let accepted = status.state == "connecting" && status.connection_waiting_cleanup;
        if accepted {
            state
                .tunnel
                .connect_cancelled
                .store(true, Ordering::Release);
            status.message = "正在取消连接…".into();
            diagnostics::log("connection", "address_cleanup_cancel_requested");
        }
        let mut result = status.clone();
        if !accepted {
            result.message = "当前不在等待地址切换".into();
        }
        return IpcResponse {
            ok: accepted,
            status: result,
        };
    }
    // Serialize mutations, not the transport or status readers. Do not queue
    // unbounded blocking workers behind a slow connect/disconnect operation.
    let Ok(_command) = state.command_gate.try_lock() else {
        let mut status = state
            .snapshot
            .lock()
            .expect("service state poisoned")
            .clone();
        status.message = "正在处理其他操作，请稍后重试".into();
        status.command_busy = true;
        return IpcResponse { ok: false, status };
    };
    if state.tunnel.cleanup_pending.load(Ordering::Acquire)
        && !matches!(
            request.action,
            Action::PrepareExit | Action::Disconnect | Action::Logout | Action::UploadDiagnostics
        )
    {
        let mut status = state
            .snapshot
            .lock()
            .expect("service state poisoned")
            .clone();
        apply_remote_revocation(state, &mut status);
        return IpcResponse { ok: false, status };
    }
    let started = std::time::Instant::now();
    let action = format!("{:?}", request.action);
    let invitation = matches!(request.action, Action::Invitation);
    if matches!(request.action, Action::Connect) {
        state
            .tunnel
            .connect_cancelled
            .store(false, Ordering::Release);
    }
    let network_change = matches!(
        request.action,
        Action::Connect | Action::Disconnect | Action::PrepareExit
    );
    let pending = match request.action {
        Action::Connect => Some(("connecting", "正在连接")),
        Action::Disconnect | Action::Logout | Action::PrepareExit => {
            Some(("disconnecting", "正在断开连接"))
        }
        _ => None,
    };
    // The handler works on a private snapshot. Network I/O, route teardown and
    // worker joins must never own the shared UI snapshot mutex.
    let mut response = handle_request_inner_with_pending(state, request, pending);
    response.status.connection_waiting_cleanup = false;
    if !response.ok
        && session::is_permanent_auth_error(&response.status.message)
        && state
            .tunnel
            .active_config
            .lock()
            .expect("tunnel state poisoned")
            .is_none()
    {
        // A disconnected client has no heartbeat to retire an expired login.
        state.take_auth_for_logout();
        reset_account(&mut response.status);
        response.status.message = "登录凭据已失效，请重新登录".into();
        response.status.connection_warning = Some(response.status.message.clone());
        if clear_login_credentials().is_err() {
            diagnostics::log("auth", "expired_login_cleanup_failed");
        }
        *state.selected_node.lock().expect("node state poisoned") = None;
        *state.snapshot.lock().expect("service state poisoned") = response.status.clone();
    }
    if network_change {
        if response.ok {
            response.status.connection_error = None;
            response.status.connection_warning = None;
        } else if response.status.state == "error" {
            response.status.connection_error = Some(response.status.message.clone());
        }
    }
    if !invitation {
        refresh_live_status(state, &mut response.status);
        *state.snapshot.lock().expect("service state poisoned") = response.status.clone();
    }
    diagnostics::log(
        "ipc",
        &format!(
            "action={action} completed ok={} elapsed_ms={}",
            response.ok,
            started.elapsed().as_millis()
        ),
    );
    response
}

pub(super) fn handle_request_inner(state: &ServiceState, request: IpcRequest) -> IpcResponse {
    handle_request_inner_with_pending(state, request, None)
}

fn handle_request_inner_with_pending(
    state: &ServiceState,
    request: IpcRequest,
    pending: Option<(&str, &str)>,
) -> IpcResponse {
    if matches!(request.action, Action::Invitation) {
        diagnostics::log("invitation", "request");
        return invitations::handle(state, request.invitation_request);
    }
    let mut snapshot = state
        .snapshot
        .lock()
        .expect("service state poisoned")
        .clone();
    apply_remote_revocation(state, &mut snapshot);
    if let Some((phase, message)) = pending {
        let mut shared = state.snapshot.lock().expect("service state poisoned");
        shared.state = phase.into();
        shared.message = message.into();
        shared.connection_waiting_cleanup = false;
    }
    if !matches!(&request.action, Action::Status) {
        diagnostics::log("ipc", &format!("action={:?}", request.action));
    }
    match request.action {
        Action::CancelConnect => unreachable!("handled before the mutation gate"),
        Action::Invitation => unreachable!(),
        Action::Status => {
            refresh_live_status(state, &mut snapshot);
            IpcResponse {
                ok: true,
                status: snapshot,
            }
        }
        Action::CheckUpdate
        | Action::DownloadUpdate
        | Action::UploadDiagnostics
        | Action::SetP2p => tools::execute(state, request, snapshot),
        Action::Login | Action::ChangePassword | Action::Logout => {
            account::execute(state, request, snapshot)
        }
        Action::ListPortForwardEntries
        | Action::ListPortForwardQuota
        | Action::ListPortForwards
        | Action::CreatePortForward
        | Action::ReleasePortForward => forwarding::execute(state, request, snapshot),
        Action::ListNodes
        | Action::SelectNode
        | Action::SetTrafficMode
        | Action::Connect
        | Action::Disconnect
        | Action::PrepareExit => connection::execute(state, request, snapshot),
    }
}
