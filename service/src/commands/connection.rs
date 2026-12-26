use super::*;

pub(super) fn execute(
    state: &ServiceState,
    request: IpcRequest,
    mut snapshot: ClientSnapshot,
) -> IpcResponse {
    match request.action {
        Action::SetTrafficMode => {
            let Some(session) = state.auth.lock().expect("auth state poisoned").clone() else {
                snapshot.message = "请先登录后设置流量模式".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            if state
                .tunnel
                .active_config
                .lock()
                .expect("tunnel state poisoned")
                .is_some()
            {
                snapshot.message = "请先断开隧道再修改流量模式".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            let ipv4_mode = request.ipv4_mode.as_deref().unwrap_or("internal");
            let ipv6_mode = request.ipv6_mode.as_deref().unwrap_or("internal");
            let allowed = |mode: &str, global: bool, split: bool| match mode {
                "internal" => true,
                "global" => global,
                "split" => split,
                _ => false,
            };
            if !allowed(
                ipv4_mode,
                session.allow_ipv4_global,
                session.allow_ipv4_split,
            ) || !allowed(
                ipv6_mode,
                session.allow_ipv6_global,
                session.allow_ipv6_split,
            ) {
                snapshot.message = "所选流量模式未获主控授权".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            snapshot.ipv4_mode = ipv4_mode.into();
            snapshot.ipv6_mode = ipv6_mode.into();
            snapshot.message = "网络模式已更新".into();
            IpcResponse {
                ok: true,
                status: snapshot,
            }
        }
        Action::ListNodes => {
            let session = state.auth.lock().expect("auth state poisoned").clone();
            let Some(session) = session else {
                snapshot.message = "请先登录后查看节点".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match refresh_directory(state, &mut snapshot, &session) {
                Ok(_) => {
                    snapshot.node_rate_limit = NodeRateLimit::default();
                    snapshot.message = "节点列表和账户授权已刷新".into();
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
        Action::SelectNode => {
            if snapshot.tunnel_mode.is_some() {
                snapshot.message = "请先断开连接再切换节点".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            let session = state.auth.lock().expect("auth state poisoned").clone();
            let Some(session) = session else {
                snapshot.message = "请先登录后选择节点".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            match choose_node_with_session_refresh(
                state,
                &mut snapshot,
                session,
                request.node_id.as_deref(),
            ) {
                Ok((_, node)) => {
                    snapshot.selected_node_id = request.node_id.clone();
                    snapshot.selected_node_name = request.node_id.as_ref().and_then(|_| {
                        snapshot
                            .nodes
                            .iter()
                            .find(|candidate| node_entry_id(candidate) == node_entry_id(&node))
                            .map(|candidate| candidate.name.clone())
                    });
                    snapshot.node_selection = if request.node_id.is_some() {
                        "manual".into()
                    } else {
                        "auto".into()
                    };
                    *state
                        .selected_node
                        .lock()
                        .expect("selected node state poisoned") = request.node_id.map(|_| node);
                    snapshot.message = if snapshot.node_selection == "auto" {
                        "已切换为自动选择最低延迟节点".into()
                    } else {
                        format!(
                            "已选择节点 {}",
                            snapshot.selected_node_name.as_deref().unwrap_or("")
                        )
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
        Action::Connect => {
            if snapshot.tunnel_mode.is_some()
                || state
                    .tunnel
                    .active_config
                    .lock()
                    .expect("tunnel state poisoned")
                    .is_some()
            {
                snapshot.message = "当前已有连接，请先断开".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            if current_client_update().mandatory {
                snapshot.message = "当前版本必须更新后才能连接".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            }
            diagnostics::log("connection", "connect_started");
            let session = state.auth.lock().expect("auth state poisoned").clone();
            let Some(session) = session else {
                snapshot.state = "error".into();
                snapshot.message = "请先登录后再连接内部网络".into();
                return IpcResponse {
                    ok: false,
                    status: snapshot,
                };
            };
            let selected_node_id = state
                .selected_node
                .lock()
                .expect("selected node state poisoned")
                .as_ref()
                .map(|node| node_entry_id(node).to_owned());
            let (session, node) = match choose_node_with_session_refresh(
                state,
                &mut snapshot,
                session,
                selected_node_id.as_deref(),
            ) {
                Ok(result) => result,
                Err(error) => {
                    snapshot.state = "error".into();
                    snapshot.message = error;
                    return IpcResponse {
                        ok: false,
                        status: snapshot,
                    };
                }
            };
            snapshot.selected_node_id = Some(node_entry_id(&node).to_owned());
            snapshot.selected_node_name = Some(node.name.clone());
            snapshot.node_rate_limit = node.rate_limit;
            let ipv4_mode = if snapshot.ipv4_mode.is_empty() {
                "internal".to_string()
            } else {
                snapshot.ipv4_mode.clone()
            };
            let ipv6_mode = if snapshot.ipv6_mode.is_empty() {
                "internal".to_string()
            } else {
                snapshot.ipv6_mode.clone()
            };
            match state
                .tunnel
                .apply(
                    &session,
                    state.connection_auth(&session),
                    &node,
                    &ipv4_mode,
                    &ipv6_mode,
                    &state.snapshot,
                )
                .map(
                    |Established {
                         config,
                         details: split_diagnostics,
                         allowed_ips,
                         route_count,
                         dns_servers,
                     }| {
                        snapshot.state = "connected".into();
                        snapshot.authenticated = true;
                        snapshot.user_id = Some(session.user_id.clone());
                        snapshot.username = Some(session.username.clone());
                        snapshot.role = Some(session.role.clone());
                        snapshot.device_id = Some(config.device_id.to_string());
                        snapshot.ipv4 = Some(config.ipv4);
                        snapshot.ipv6 = Some(config.ipv6);
                        snapshot.allowed_ips = allowed_ips;
                        snapshot.node_dns_servers = config.dns_servers.clone();
                        snapshot.dns_servers = dns_servers;
                        snapshot.dns_split_enabled = config.dns_policy.is_some();
                        snapshot.ipv4_mode = config.ipv4_mode;
                        snapshot.ipv6_mode = config.ipv6_mode;
                        snapshot.node_rate_limit = config.rate_limit;
                        snapshot.tunnel_mode = Some("wireguard".into());
                        snapshot.split_route_source = split_diagnostics.source;
                        snapshot.split_route_version = split_diagnostics.version;
                        snapshot.split_route_snapshot = split_diagnostics.snapshot;
                        snapshot.split_ipv4_prefix_count = split_diagnostics.ipv4_count;
                        snapshot.split_ipv6_prefix_count = split_diagnostics.ipv6_count;
                        snapshot.split_route_install_ms = split_diagnostics.install_ms;
                        snapshot.message = if snapshot.split_route_source.is_some() {
                            format!(
                                "已连接到内网；客户端分流规则 {} 已安装（IPv4 {} 条，IPv6 {} 条）",
                                snapshot.split_route_version.as_deref().unwrap_or("内置"),
                                snapshot.split_ipv4_prefix_count,
                                snapshot.split_ipv6_prefix_count
                            )
                        } else {
                            "已连接到内网".into()
                        };
                        diagnostics::log(
                            "connection",
                            &format!(
                                "connect_tunnel_ready node={} ipv4_mode={} ipv6_mode={} routes={}",
                                node_entry_id(&node),
                                snapshot.ipv4_mode,
                                snapshot.ipv6_mode,
                                route_count
                            ),
                        );
                    },
                ) {
                Ok(()) => {
                    let firewall_result = state
                        .tunnel
                        .sync_port_forward_firewall(&snapshot.port_forwards);
                    firewall_sync_response(&mut snapshot, "connect", firewall_result)
                }
                Err(error) => connection_error_response(&mut snapshot, error),
            }
        }
        Action::PrepareExit => lifecycle::exit_response(snapshot, lifecycle::finish_exit(state)),
        Action::Disconnect => match state.tunnel.remove() {
            Ok(()) => {
                diagnostics::log("connection", "disconnect_succeeded");
                clear_connection(&mut snapshot);
                snapshot.message = "已断开内网连接".into();
                IpcResponse {
                    ok: true,
                    status: snapshot,
                }
            }
            Err(error) => {
                diagnostics::log("connection", &format!("disconnect_failed error={error}"));
                snapshot.state = "error".into();
                snapshot.message = error;
                IpcResponse {
                    ok: false,
                    status: snapshot,
                }
            }
        },
        _ => unreachable!("validated by the IPC dispatcher"),
    }
}
