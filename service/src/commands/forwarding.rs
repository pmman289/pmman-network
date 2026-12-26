use super::*;

pub(super) fn execute(
    state: &ServiceState,
    request: IpcRequest,
    mut snapshot: ClientSnapshot,
) -> IpcResponse {
    match request.action {
        Action::ListPortForwardEntries => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                set_port_forward_error(&mut snapshot, "请先登录后查看端口转发入口");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match state
                .connection_auth(&session)
                .call(|s| control_plane_port_forward_entries(&s.token))
            {
                Ok(entries) => {
                    snapshot.port_forward_entries = entries;
                    snapshot.port_forward_message = "入口列表已更新".into();
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => {
                    set_port_forward_error(&mut snapshot, error);
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::ListPortForwardQuota => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                set_port_forward_error(&mut snapshot, "请先登录后查看端口转发配额");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match state
                .connection_auth(&session)
                .call(|s| control_plane_port_forward_quota(&s.token))
            {
                Ok(quota) => {
                    snapshot.port_forward_quota = quota;
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => {
                    set_port_forward_error(&mut snapshot, error);
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::ListPortForwards => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                set_port_forward_error(&mut snapshot, "请先登录后查看端口转发");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match state
                .connection_auth(&session)
                .call(|s| control_plane_port_forwards(&s.token))
            {
                Ok(forwards) => {
                    let firewall_result = if state
                        .tunnel
                        .active_config
                        .lock()
                        .expect("tunnel state poisoned")
                        .is_some()
                    {
                        state.tunnel.sync_port_forward_firewall(&forwards)
                    } else {
                        // A disconnected client cannot safely bind rules to a
                        // missing tunnel interface; also remove any stale
                        // rules left by a previous process.
                        state.tunnel.sync_port_forward_firewall(&[])
                    };
                    snapshot.port_forwards = forwards;
                    snapshot.port_forward_message = "端口转发列表已更新".into();
                    firewall_sync_response(&mut snapshot, "list", firewall_result)
                }
                Err(error) => {
                    set_port_forward_error(&mut snapshot, error);
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::CreatePortForward => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                set_port_forward_error(&mut snapshot, "请先登录后创建端口转发");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            let device_id = request.device_id.or_else(|| snapshot.device_id.clone());
            let Some(device_id) = device_id else {
                set_port_forward_error(&mut snapshot, "当前没有可用的已连接设备");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            let Some(protocols) = request.protocols else {
                set_port_forward_error(&mut snapshot, "请选择转发协议");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            let Some(target_port) = request.target_port else {
                set_port_forward_error(&mut snapshot, "请输入目标端口");
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match state.connection_auth(&session).call(|s| {
                control_plane_create_port_forward(
                    &s.token,
                    &device_id,
                    request.entry_id.clone(),
                    protocols.clone(),
                    target_port,
                )
            }) {
                Ok(forward) => {
                    snapshot
                        .port_forwards
                        .retain(|item| item.forward_id != forward.forward_id);
                    snapshot.port_forwards.push(forward);
                    let firewall_result = state
                        .tunnel
                        .sync_port_forward_firewall(&snapshot.port_forwards);
                    snapshot.port_forward_message = "端口转发已建立".into();
                    firewall_sync_response(&mut snapshot, "create", firewall_result)
                }
                Err(error) => {
                    set_port_forward_error(&mut snapshot, error);
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::ReleasePortForward => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                let mut status = snapshot.clone();
                set_port_forward_error(&mut status, "请先登录");
                return IpcResponse { ok: false, status };
            };
            let Some(forward_id) = request.forward_id else {
                let mut status = snapshot.clone();
                set_port_forward_error(&mut status, "缺少转发 ID");
                return IpcResponse { ok: false, status };
            };
            match state
                .connection_auth(&session)
                .call(|s| control_plane_release_port_forward(&s.token, &forward_id))
            {
                Ok(()) => {
                    // A 204 here means the master accepted release. Only a
                    // subsequent node acknowledgement makes the port reusable.
                    if let Some(item) = snapshot
                        .port_forwards
                        .iter_mut()
                        .find(|item| item.forward_id == forward_id)
                    {
                        if !matches!(item.state.as_str(), "released" | "expired") {
                            item.state = "releasing".into();
                            item.error_message = None;
                        }
                    }
                    let firewall_result = state
                        .tunnel
                        .sync_port_forward_firewall(&snapshot.port_forwards);
                    snapshot.port_forward_message = "已提交释放请求，等待节点确认".into();
                    firewall_sync_response(&mut snapshot, "release", firewall_result)
                }
                Err(error) => {
                    set_port_forward_error(&mut snapshot, error);
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        _ => unreachable!("validated by the IPC dispatcher"),
    }
}
