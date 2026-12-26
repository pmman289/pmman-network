//! The account boundary is an allow-list. Newly added fields never leak
//! into another identity by default.
use super::*;

pub(super) fn reset_account(snapshot: &mut ClientSnapshot) {
    *snapshot = ClientSnapshot {
        state: "disconnected".into(),
        node_selection: "auto".into(),
        ipv4_mode: "internal".into(),
        ipv6_mode: "internal".into(),
        client_update: std::mem::take(&mut snapshot.client_update),
        p2p_enabled: snapshot.p2p_enabled,
        ..Default::default()
    }
}

pub(super) fn clear_connection(snapshot: &mut ClientSnapshot) {
    snapshot.state = "disconnected".into();
    snapshot.connection_error = None;
    snapshot.connection_warning = None;
    snapshot.connection_waiting_cleanup = false;
    snapshot.cleanup_pending = false;
    snapshot.ipv4 = None;
    snapshot.ipv6 = None;
    snapshot.tunnel_mode = None;
    snapshot.allowed_ips.clear();
    snapshot.node_dns_servers.clear();
    snapshot.dns_servers.clear();
    snapshot.dns_split_enabled = false;
    snapshot.split_route_source = None;
    snapshot.split_route_version = None;
    snapshot.split_route_snapshot = None;
    snapshot.split_ipv4_prefix_count = 0;
    snapshot.split_ipv6_prefix_count = 0;
    snapshot.split_route_install_ms = 0;
    snapshot.traffic_stats = TrafficStats::default();
    snapshot.p2p_peers.clear();
    snapshot.p2p_message.clear();
}

pub(super) fn apply_remote_revocation(state: &ServiceState, snapshot: &mut ClientSnapshot) {
    if state.tunnel.auth_expired.load(Ordering::Acquire)
        && state.auth.try_lock().is_ok_and(|auth| auth.is_none())
        && (snapshot.authenticated || snapshot.user_id.is_some() || snapshot.tunnel_mode.is_some())
    {
        reset_account(snapshot);
        snapshot.message = "登录凭据已失效，请重新登录".into();
        snapshot.connection_warning = Some(snapshot.message.clone());
    } else if state.tunnel.take_remote_revocation() && snapshot.tunnel_mode.is_some() {
        clear_connection(snapshot);
        snapshot.message = if state.tunnel.authorization_lost.load(Ordering::Acquire) {
            "主控长时间不可达，设备授权已过期并断开".into()
        } else {
            "连接已被服务端撤销".into()
        };
        snapshot.connection_warning = Some(snapshot.message.clone());
    }
    if state.tunnel.cleanup_pending.load(Ordering::Acquire) {
        clear_connection(snapshot);
        snapshot.cleanup_pending = true;
        snapshot.state = "error".into();
        snapshot.message = "本机隧道或路由尚未清理完成，请重试清理".into();
        snapshot.connection_error = Some(snapshot.message.clone());
    } else if snapshot.cleanup_pending {
        clear_connection(snapshot);
        snapshot.message = "本机隧道与路由已清理".into();
    }
    if snapshot.state == "disconnected" && snapshot.authenticated {
        if let Ok(notice) = state.tunnel.revoke_notice.try_lock() {
            if let Some((_, message)) = notice
                .as_ref()
                .filter(|(id, _)| snapshot.device_id.as_ref() == Some(id))
            {
                snapshot.message = format!("本机已断开，{message}");
                snapshot.connection_warning = Some(snapshot.message.clone());
            }
        }
    }
}

pub(super) fn refresh_live_status(state: &ServiceState, snapshot: &mut ClientSnapshot) {
    snapshot.client_update = current_client_update();
    snapshot.p2p_enabled = state.tunnel.p2p_enabled.load(Ordering::Relaxed);
    if let Ok(traffic) = state.tunnel.traffic.try_lock() {
        snapshot.traffic_stats = *traffic;
    }
    if let Ok(proxy) = state.tunnel.node_proxy.try_lock() {
        // Heartbeat updates the live limiter while a tunnel remains
        // connected. Reflect that value in the UI instead of showing
        // the limit captured at connect time indefinitely.
        if let Some(proxy) = proxy.as_ref() {
            snapshot.node_rate_limit = proxy.limits();
        }
    }
    let transport = state.tunnel.p2p.try_lock().ok().map(|value| value.clone());
    if let Some(Some(transport)) = &transport {
        if let Ok(peers) = transport.statuses.try_lock() {
            snapshot.p2p_peers = peers.clone();
        }
        if let Ok(message) = transport.message.try_lock() {
            snapshot.p2p_message = message.clone();
        }
        if let Ok(upnp_status) = transport.upnp_status.try_lock() {
            if !upnp_status.is_empty() {
                snapshot.p2p_message = format!("{}；{}", snapshot.p2p_message, upnp_status);
            }
        }
    } else if matches!(transport, Some(None)) {
        snapshot.p2p_peers.clear();
        snapshot.p2p_message.clear();
    }
    if let Ok(auth) = state.auth.try_lock() {
        if let Some(session) = auth
            .as_ref()
            .filter(|session| snapshot.user_id.as_deref() == Some(session.user_id.as_str()))
        {
            update_authenticated_snapshot(snapshot, session);
        }
    }
    apply_remote_revocation(state, snapshot);

    if !snapshot.authenticated || snapshot.tunnel_mode.as_deref() != Some("wireguard") {
        snapshot.traffic_stats = TrafficStats::default();
        snapshot.p2p_peers.clear();
        snapshot.p2p_message.clear();
    }
}
