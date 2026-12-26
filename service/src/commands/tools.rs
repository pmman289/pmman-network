use super::*;

pub(super) fn execute(
    state: &ServiceState,
    request: IpcRequest,
    mut snapshot: ClientSnapshot,
) -> IpcResponse {
    match request.action {
        Action::CheckUpdate | Action::DownloadUpdate => {
            let download = matches!(request.action, Action::DownloadUpdate);
            let channel = request.update_channel.unwrap_or_else(|| "stable".into());
            let result = start_update(channel, download);
            snapshot.client_update = current_client_update();
            if let Err(error) = result {
                snapshot.message = error;
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            IpcResponse {
                ok: true,
                status: snapshot,
            }
        }
        Action::UploadDiagnostics => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                snapshot.diagnostic_upload_state = "error".into();
                snapshot.diagnostic_upload_message = "请先登录后上报日志".into();
                return IpcResponse {
                    ok: true,
                    status: snapshot,
                };
            };
            snapshot.diagnostic_upload_state = "uploading".into();
            snapshot.diagnostic_upload_message = "正在整理日志".into();
            let summary = format!(
                "version={} state={} node={} device={}",
                CLIENT_DISPLAY_VERSION,
                snapshot.state,
                snapshot.selected_node_id.as_deref().unwrap_or("none"),
                snapshot.device_id.as_deref().unwrap_or("none")
            );
            let result = diagnostics::bundle(&summary).and_then(|bundle| {
                state.connection_auth(&session).call(|session| {
                    control_plane_upload_diagnostics(
                        session,
                        snapshot.device_id.as_deref(),
                        bundle.clone(),
                    )
                })
            });
            match result {
                Ok((report_id, bytes)) => {
                    diagnostics::log(
                        "diagnostics",
                        &format!("upload_succeeded report_id={} bytes={bytes}", report_id),
                    );
                    snapshot.diagnostic_upload_state = "uploaded".into();
                    snapshot.diagnostic_upload_id = Some(report_id.clone());
                    snapshot.diagnostic_upload_message =
                        format!("日志已上报，报告编号：{report_id}");
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => {
                    diagnostics::log("diagnostics", &format!("upload_failed error={error}"));
                    snapshot.diagnostic_upload_state = "error".into();
                    snapshot.diagnostic_upload_message = error;
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
            }
        }
        Action::SetP2p => {
            let Some(enabled) = request.p2p_enabled else {
                return IpcResponse {
                    ok: false,
                    status: ClientSnapshot {
                        message: "缺少 P2P 开关值".into(),
                        ..snapshot.clone()
                    },
                };
            };
            if let Err(error) = save_p2p_preference(enabled) {
                return IpcResponse {
                    ok: false,
                    status: ClientSnapshot {
                        message: error,
                        ..snapshot.clone()
                    },
                };
            }
            state.tunnel.p2p_enabled.store(enabled, Ordering::Release);
            snapshot.p2p_enabled = enabled;
            snapshot.p2p_message = if enabled {
                "设备互联已开启"
            } else {
                "设备互联已关闭"
            }
            .into();
            IpcResponse {
                ok: true,
                status: snapshot,
            }
        }
        _ => unreachable!("validated by the IPC dispatcher"),
    }
}
