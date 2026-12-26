//! Restore and renew sessions without re-authenticating a superseded account.
use super::*;

pub(super) fn is_session_expired_error(error: &str) -> bool {
    error.split('；').next().unwrap_or("").contains("HTTP 401")
}

pub(super) fn update_authenticated_snapshot(snapshot: &mut ClientSnapshot, session: &AuthSession) {
    snapshot.auth_restore_pending = false;
    snapshot.authenticated = true;
    snapshot.user_id = Some(session.user_id.clone());
    snapshot.username = Some(session.username.clone());
    snapshot.role = Some(session.role.clone());
    snapshot.allow_ipv4_global = session.allow_ipv4_global;
    snapshot.allow_ipv6_global = session.allow_ipv6_global;
    snapshot.allow_ipv4_split = session.allow_ipv4_split;
    snapshot.allow_ipv6_split = session.allow_ipv6_split;

    // A permission change can revoke the mode that was selected before the
    // refresh.  Do not leave the UI showing an option that the next connect
    // request will reject.  An active tunnel keeps its actual mode until the
    // heartbeat/revocation path tears it down.
    if snapshot.state != "connected" {
        if snapshot.ipv4_mode == "global" && !session.allow_ipv4_global
            || snapshot.ipv4_mode == "split" && !session.allow_ipv4_split
        {
            snapshot.ipv4_mode = "internal".into();
        }
        if snapshot.ipv6_mode == "global" && !session.allow_ipv6_global
            || snapshot.ipv6_mode == "split" && !session.allow_ipv6_split
        {
            snapshot.ipv6_mode = "internal".into();
        }
    }
}

pub(super) fn refresh_authenticated_session(
    state: &ServiceState,
    snapshot: &mut ClientSnapshot,
) -> Result<AuthSession, String> {
    let current = state
        .auth
        .lock()
        .expect("auth state poisoned")
        .clone()
        .ok_or_else(|| "登录会话已失效，请重新登录".to_string())?;
    let session = state.connection_auth(&current).refresh()?;
    update_authenticated_snapshot(snapshot, &session);
    Ok(session)
}

pub(super) fn install_directory_grants(
    state: &ServiceState,
    issued: &AuthSession,
    grants: Option<pmman_protocol::control::TrafficGrants>,
) -> Result<AuthSession, String> {
    let mut slots = state.auth.lock().expect("auth state poisoned");
    let current = slots
        .as_mut()
        .filter(|v| v.user_id == issued.user_id && v.username == issued.username)
        .ok_or_else(|| "登录状态已变更，请重新登录".to_owned())?;
    if let Some(grants) = grants.filter(|_| current.token == issued.token) {
        current.allow_ipv4_global = grants.ipv4_global;
        current.allow_ipv6_global = grants.ipv6_global;
        current.allow_ipv4_split = grants.ipv4_split;
        current.allow_ipv6_split = grants.ipv6_split;
    }
    Ok(current.clone())
}

pub(super) fn refresh_directory(
    state: &ServiceState,
    snapshot: &mut ClientSnapshot,
    session: &AuthSession,
) -> Result<AuthSession, String> {
    let (issued, directory) = state
        .connection_auth(session)
        .call(|current| fetch_directory(&current.token).map(|v| (current.clone(), v)))?;
    let current = install_directory_grants(state, &issued, directory.grants)?;
    update_authenticated_snapshot(snapshot, &current);
    snapshot.nodes = probe_candidates(directory.nodes);
    Ok(current)
}

pub(super) fn choose_node_with_session_refresh(
    state: &ServiceState,
    snapshot: &mut ClientSnapshot,
    session: AuthSession,
    selected_node_id: Option<&str>,
) -> Result<(AuthSession, NodeInfo), String> {
    let current = refresh_directory(state, snapshot, &session)?;
    let node = choose_node(&snapshot.nodes, selected_node_id)?;
    Ok((current, node))
}

pub(super) fn apply_authenticated_snapshot(
    snapshot: &mut ClientSnapshot,
    session: &AuthSession,
    nodes: Vec<NodeInfo>,
    message: String,
) {
    reset_account(snapshot);
    update_authenticated_snapshot(snapshot, session);
    snapshot.nodes = nodes;
    snapshot.node_rate_limit = NodeRateLimit::default();
    snapshot.selected_node_id = None;
    snapshot.selected_node_name = None;
    snapshot.node_selection = "auto".into();
    snapshot.message = message;
}

pub(super) fn commit_restored_login(
    state: &ServiceState,
    session: &AuthSession,
    nodes: Vec<NodeInfo>,
    generation: u64,
) -> bool {
    // Use handle_request's lock order, and commit auth/UI together so a
    // logout or replacement login cannot be overwritten by a late response.
    let _command = state.command_gate.lock().expect("command gate poisoned");
    let mut snapshot = state.snapshot.lock().expect("service state poisoned");
    let mut auth = state.auth.lock().expect("auth state poisoned");
    if auth.is_some() || state.auth_generation.load(Ordering::Acquire) != generation {
        return false;
    }
    *auth = Some(session.clone());
    apply_authenticated_snapshot(&mut snapshot, session, nodes, "已恢复登录状态".into());
    true
}

pub(super) fn restore_login_in_background(state: ServiceState, credentials: Option<LoginBinding>) {
    let Some(LoginBinding {
        username,
        password,
        user_id,
        ..
    }) = credentials
    else {
        return;
    };
    let restore_generation = state.auth_generation.load(Ordering::Acquire);
    std::thread::spawn(move || {
        let result = control_plane_login(&username, &password).and_then(|session| {
            if session.user_id != user_id || session.username != username {
                let _ = control_plane_logout(&session);
                return Err("账户身份已变更，请重新登录".into());
            }
            Ok(session)
        });
        match result {
            Ok(session) => {
                let nodes = fetch_nodes(&session.token).unwrap_or_else(|_| {
                    diagnostics::log("auth", "restored_node_list_refresh_failed");
                    Vec::new()
                });
                if !commit_restored_login(&state, &session, nodes, restore_generation) {
                    let _ = control_plane_logout(&session);
                }
            }
            Err(_) => {
                let _command = state.command_gate.lock().expect("command gate poisoned");
                let mut snapshot = state.snapshot.lock().expect("service state poisoned");
                snapshot.auth_restore_pending = false;
                if !snapshot.authenticated
                    && state.auth_generation.load(Ordering::Acquire) == restore_generation
                {
                    snapshot.message = "登录状态已失效，请重新登录".into();
                }
            }
        }
    });
}
