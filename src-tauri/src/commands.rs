//! Typed, thin WebView commands. Only service snapshots mutate desktop state.
//! Auth, invitations and credentials are never sent directly from the WebView.
use crate::{state::AppState, transport, tray::update_tray};
use pmman_protocol::{
    Action, ClientSnapshot, InvitationRequest, InvitationResult, IpcRequest, PortForwardProtocol,
};
use tauri::{AppHandle, Manager};

type Reply = Result<ClientSnapshot, String>;

pub(super) async fn dispatch(app: &AppHandle, request: IpcRequest) -> Reply {
    let state = app.state::<AppState>();
    let read = matches!(request.action, Action::Status);
    if app
        .state::<crate::Lifecycle>()
        .quitting
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return if read {
            Ok(state.value())
        } else {
            Err("正在安全退出或安装更新".into())
        };
    }
    let _command = if read { None } else { Some(state.command()?) };
    let revision = read.then(|| state.begin_read());
    let result = transport::request(request).await;
    let (snapshot, error) = match result {
        Ok(response) => {
            let error = (!response.ok).then(|| response.status.message.clone());
            (state.finish(revision, Ok(response.status)), error)
        }
        Err(error) => (state.finish(revision, Err(error.clone())), Some(error)),
    };
    update_tray(app, &snapshot);
    if !read {
        if let Some(error) = error {
            return Err(error);
        }
    }
    Ok(snapshot)
}

#[tauri::command]
pub(super) async fn invitation_request(
    app: AppHandle,
    request: InvitationRequest,
) -> Result<InvitationResult, String> {
    let state = app.state::<AppState>();
    let _command = state.command()?;
    if app
        .state::<crate::Lifecycle>()
        .quitting
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err("正在退出".into());
    }
    let mut ipc = IpcRequest::new(Action::Invitation);
    ipc.invitation_request = Some(request);
    let response = transport::request(ipc).await?;
    if !response.ok {
        return Err(response.status.message);
    }
    response
        .status
        .invitation_result
        .ok_or_else(|| "邀请服务未返回结果".into())
}

#[tauri::command]
pub(super) async fn get_status(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::Status)).await
}
#[tauri::command]
pub(super) async fn check_update(app: AppHandle, channel: String) -> Reply {
    dispatch(&app, IpcRequest::update(Action::CheckUpdate, channel)).await
}
#[tauri::command]
pub(super) async fn download_update(app: AppHandle, channel: String) -> Reply {
    dispatch(&app, IpcRequest::update(Action::DownloadUpdate, channel)).await
}
#[tauri::command]
pub(super) async fn upload_diagnostics(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::UploadDiagnostics)).await
}
#[tauri::command]
pub(super) async fn login(app: AppHandle, username: String, password: String) -> Reply {
    dispatch(&app, IpcRequest::login(username, password)).await
}
#[tauri::command]
pub(super) async fn change_password(
    app: AppHandle,
    current_password: String,
    new_password: String,
) -> Reply {
    dispatch(
        &app,
        IpcRequest::change_password(current_password, new_password),
    )
    .await
}
#[tauri::command]
pub(super) async fn list_nodes(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::ListNodes)).await
}
#[tauri::command]
pub(super) async fn select_node(app: AppHandle, node_id: Option<String>) -> Reply {
    dispatch(&app, IpcRequest::select_node(node_id)).await
}
#[tauri::command]
pub(super) async fn set_p2p(app: AppHandle, enabled: bool) -> Reply {
    dispatch(&app, IpcRequest::set_p2p(enabled)).await
}
#[tauri::command]
pub(super) async fn list_port_forward_entries(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::ListPortForwardEntries)).await
}
#[tauri::command]
pub(super) async fn list_port_forward_quota(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::ListPortForwardQuota)).await
}
#[tauri::command]
pub(super) async fn list_port_forwards(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::ListPortForwards)).await
}
#[tauri::command]
pub(super) async fn create_port_forward(
    app: AppHandle,
    device_id: Option<String>,
    entry_id: Option<String>,
    protocols: Vec<PortForwardProtocol>,
    target_port: u16,
) -> Reply {
    let mut request = IpcRequest::new(Action::CreatePortForward);
    request.device_id = device_id;
    request.entry_id = entry_id;
    request.protocols = Some(protocols);
    request.target_port = Some(target_port);
    dispatch(&app, request).await
}
#[tauri::command]
pub(super) async fn release_port_forward(app: AppHandle, forward_id: String) -> Reply {
    let mut request = IpcRequest::new(Action::ReleasePortForward);
    request.forward_id = Some(forward_id);
    dispatch(&app, request).await
}
#[tauri::command]
pub(super) async fn set_traffic_mode(
    app: AppHandle,
    ipv4_mode: String,
    ipv6_mode: String,
) -> Reply {
    dispatch(&app, IpcRequest::set_traffic_mode(ipv4_mode, ipv6_mode)).await
}
#[tauri::command]
pub(super) async fn connect(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::Connect)).await
}
#[tauri::command]
pub(super) async fn cancel_connect() -> Result<(), String> {
    let result = transport::request(IpcRequest::new(Action::CancelConnect)).await?;
    if result.ok {
        Ok(())
    } else {
        Err(result.status.message)
    }
}
#[tauri::command]
pub(super) async fn disconnect(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::Disconnect)).await
}
#[tauri::command]
pub(super) async fn logout(app: AppHandle) -> Reply {
    dispatch(&app, IpcRequest::new(Action::Logout)).await
}
