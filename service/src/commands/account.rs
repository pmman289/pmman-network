use super::*;

pub(super) fn execute(
    state: &ServiceState,
    request: IpcRequest,
    mut snapshot: ClientSnapshot,
) -> IpcResponse {
    match request.action {
        Action::Login => {
            if snapshot.authenticated || state.auth.lock().expect("auth state poisoned").is_some() {
                snapshot.message = "请先退出当前账户再登录".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            let username = request.username.unwrap_or_default();
            let password = request.password.unwrap_or_default();
            if username.is_empty() || password.is_empty() {
                snapshot.state = "error".into();
                snapshot.message = "请输入用户名和密码".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            if state
                .tunnel
                .active_config
                .lock()
                .expect("tunnel state poisoned")
                .is_some()
            {
                snapshot.message = "请先断开当前隧道再切换账户".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            state.auth_generation.fetch_add(1, Ordering::AcqRel);
            match control_plane_login(&username, &password) {
                Ok(session) => {
                    diagnostics::log("auth", "login_succeeded");
                    let (nodes, message) = match fetch_nodes(&session.token) {
                        Ok(nodes) if nodes.is_empty() => (nodes, "登录成功，暂无可用节点".into()),
                        Ok(nodes) => (nodes, "登录成功".into()),
                        Err(_) => {
                            diagnostics::log("auth", "initial_node_refresh_failed");
                            (
                                Vec::new(),
                                "登录成功，节点列表读取失败，请刷新后重试".into(),
                            )
                        }
                    };
                    state.tunnel.auth_expired.store(false, Ordering::Release);
                    state.tunnel.remote_revoked.store(false, Ordering::Release);
                    state.tunnel.reset_traffic();
                    apply_authenticated_snapshot(&mut snapshot, &session, nodes, message);
                    *state.auth.lock().expect("auth state poisoned") = Some(session.clone());
                    if let Err(error) = save_login_credentials(&session, &password) {
                        if clear_login_credentials().is_err() {
                            diagnostics::log("auth", "login_cleanup_failed");
                        }
                        snapshot.message = format!("登录成功，但无法保存登录状态：{error}");
                    }
                    *state
                        .selected_node
                        .lock()
                        .expect("selected node state poisoned") = None;
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => {
                    diagnostics::log("auth", &format!("login_failed error={error}"));
                    reset_account(&mut snapshot);
                    snapshot.state = "error".into();
                    snapshot.message = error;
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::ChangePassword => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                snapshot.message = "请先登录后修改密码".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            let current_password = request.current_password.unwrap_or_default();
            let new_password = request.new_password.unwrap_or_default();
            if current_password.is_empty() || new_password.is_empty() {
                snapshot.message = "请输入当前密码和新密码".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            if new_password.len() < 6 || new_password.len() > 256 {
                snapshot.message = "新密码长度应为 6 至 256 位".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            match control_plane_change_password(&session, &current_password, &new_password) {
                Ok(()) => {
                    // The current bearer session remains valid on the master,
                    // so the user can keep an active tunnel. Update the
                    // encrypted local credential immediately for the next
                    // automatic login after restart.
                    snapshot.message = match save_login_credentials(&session, &new_password) {
                        Ok(()) => "密码已修改，当前连接保持不变".into(),
                        Err(error) => {
                            if clear_login_credentials().is_err() {
                                diagnostics::log("auth", "password_cleanup_failed");
                            }
                            format!(
                                "密码已修改，但无法保存本机登录状态；下次启动需要手动登录：{error}"
                            )
                        }
                    };
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => {
                    snapshot.message = error;
                    IpcResponse {
                        ok: false,
                        status: snapshot,
                    }
                }
            }
        }
        Action::Logout => {
            match state.tunnel.remove() {
                Ok(()) => {
                    // remove() revokes the device using this token. Only
                    // invalidate the token after that request has completed.
                    let revoke_error = state.tunnel.wait_for_revocations();
                    let logout_session = state.take_auth_for_logout();
                    let remote_logout_error = logout_session
                        .as_ref()
                        .and_then(|session| control_plane_logout(session).err());
                    let credential_error = clear_login_credentials()
                        .err()
                        .or(remote_logout_error)
                        .or(revoke_error);
                    reset_account(&mut snapshot);
                    state.tunnel.reset_traffic();
                    snapshot.message = credential_error
                        .map(|error| format!("已退出登录，但会话清理未完全成功：{error}"))
                        .unwrap_or_else(|| "已退出登录".into());
                    *state
                        .selected_node
                        .lock()
                        .expect("selected node state poisoned") = None;
                    IpcResponse {
                        ok: true,
                        status: snapshot,
                    }
                }
                Err(error) => IpcResponse {
                    ok: false,
                    status: ClientSnapshot {
                        state: "error".into(),
                        message: error,
                        ..snapshot.clone()
                    },
                },
            }
        }
        _ => unreachable!("validated by the IPC dispatcher"),
    }
}
