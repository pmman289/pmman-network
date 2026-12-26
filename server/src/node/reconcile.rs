//! Serialize changes to the active kernel peers and their authorization lease.
use super::inventory::{exact_peer, kernel_peers, wg_addresses, ReturnInventory, RouteJournal};
use super::*;

/// Record ownership before revoking keys, including on the first upgrade
/// from a version that recorded return hosts only in WireGuard.
fn prepare_peers(
    config: &mut NodeConfig,
    heartbeat: &NodeHeartbeatResponse,
    peers: &mut HashMap<Uuid, PeerState>,
    pending: &mut HashMap<String, PeerState>,
) -> Result<(HashMap<String, String>, ReturnInventory), String> {
    let mut installed = kernel_peers(config)?;
    let mut journal = RouteJournal::open(config, &installed)?;
    let desired: HashMap<_, _> = heartbeat
        .active
        .iter()
        .map(|peer| {
            (
                peer.public_key.as_str(),
                PeerState {
                    public_key: peer.public_key.clone(),
                    ipv4: peer.ipv4.clone(),
                    ipv6: peer.ipv6.clone(),
                    config_version: peer.config_version,
                },
            )
        })
        .collect();
    let mut failure = None;
    // A changed address on a retained key is a revocation too. Keep only
    // exact, non-pending peers as evidence of an unchanged return path.
    installed.retain(|key, ips| {
        if !pending.contains_key(key)
            && desired
                .get(key.as_str())
                .is_some_and(|peer| exact_peer(ips, peer))
        {
            return true;
        }
        pending.entry(key.clone()).or_insert_with(|| PeerState {
            public_key: key.clone(),
            ipv4: wg_addresses(ips)
                .find(|ip| !ip.contains(':'))
                .unwrap_or_default()
                .into(),
            ipv6: wg_addresses(ips)
                .find(|ip| ip.contains(':'))
                .unwrap_or_default()
                .into(),
            config_version: 0,
        });
        if let Err(error) = remove_gateway_peer(config, key) {
            failure = Some(format!("WireGuard peer removal: {error}"));
        }
        false
    });
    // A route deletion failure must never keep a revoked key authorized.
    // Conversely, a failed key removal does not stop return-path withdrawal.
    // Pin the local commands and journal to one physical table. A revoked
    // snapshot can always drain recorded IDs even after an alias disappears.
    let target = if heartbeat.active.is_empty() {
        None
    } else {
        RouteJournal::physical_table(config, heartbeat.route_table.as_deref())?
    };
    journal.withdraw(config, target.as_deref(), &installed)?;
    if let Some(error) = failure {
        return Err(error);
    }
    pending.clear();
    let active: HashSet<_> = heartbeat.active.iter().map(|peer| peer.device_id).collect();
    peers.retain(|id, peer| active.contains(id) && installed.contains_key(&peer.public_key));
    config.route_table = target;
    let inventory = journal.prepare(config, &heartbeat.active)?;
    Ok((installed, inventory))
}

pub(super) fn reconcile(
    state: &NodeState,
    heartbeat: NodeHeartbeatResponse,
    pending_cleanup: &mut HashMap<String, PeerState>,
    deadline: Instant,
) -> NodeHeartbeatRequest {
    let mut report = NodeHeartbeatRequest::default();
    let revoked_forward_ids: std::collections::HashSet<_> =
        heartbeat.revoked_forward_ids.iter().cloned().collect();
    let desired_port_forwards = heartbeat
        .port_forwards
        .iter()
        .filter(|forward| !revoked_forward_ids.contains(&forward.forward_id))
        .cloned()
        .collect::<Vec<_>>();
    let mut live_config = state.config.write().expect("node config poisoned");
    let mut config = live_config.clone();
    config.command_deadline = Some(deadline);
    let mut peers = state.peers.write().expect("node peer registry poisoned");
    let outcome = prepare_peers(&mut config, &heartbeat, &mut peers, pending_cleanup);
    let (installed, inventory, cleanup_error) = match outcome {
        Ok((installed, inventory)) => {
            live_config.route_table = heartbeat.route_table;
            (installed, inventory, None)
        }
        Err(error) => {
            eprintln!("node peer cleanup incomplete: {error}");
            (HashMap::new(), ReturnInventory::default(), Some(error))
        }
    };
    report.route_table = live_config.route_table.clone();
    for desired in heartbeat.active {
        let peer = PeerState {
            public_key: desired.public_key.clone(),
            ipv4: desired.ipv4,
            ipv6: desired.ipv6,
            config_version: desired.config_version,
        };
        let result = match &cleanup_error {
            Some(error) => Err(error.clone()),
            None if peers.get(&desired.device_id) == Some(&peer)
                && installed
                    .get(&peer.public_key)
                    .is_some_and(|ips| exact_peer(ips, &peer))
                && inventory.confirms(&peer) =>
            {
                Ok(())
            }
            None => {
                let result = install_peer(&config, &peer);
                if result.is_err() {
                    // Rollback can fail too; retain both addresses for retry.
                    pending_cleanup.insert(peer.public_key.clone(), peer.clone());
                }
                result
            }
        };
        match result {
            Ok(()) => {
                report.applied.push(AppliedPeer {
                    device_id: desired.device_id,
                    public_key: peer.public_key.clone(),
                    config_version: peer.config_version,
                });
                peers.insert(desired.device_id, peer);
            }
            Err(error) => report.errors.push(SyncError {
                device_id: desired.device_id,
                public_key: peer.public_key,
                config_version: peer.config_version,
                error,
            }),
        }
    }
    let peers_clean = cleanup_error.is_none() && pending_cleanup.is_empty();
    let forwards_clean = reconcile_port_forwards(
        &config,
        if peers_clean {
            &desired_port_forwards
        } else {
            &[]
        },
        heartbeat.port_forward_snat_ipv4.as_deref(),
        &mut report,
    );
    if !peers_clean {
        report
            .port_forward_errors
            .extend(
                desired_port_forwards
                    .into_iter()
                    .map(|forward| PortForwardSyncError {
                        forward_id: forward.forward_id,
                        config_version: forward.config_version,
                        error: "node gateway cleanup incomplete".into(),
                    }),
            );
    }
    if forwards_clean {
        report.released_forward_ids = revoked_forward_ids.into_iter().collect();
    }
    report.cleanup_ok = peers_clean && forwards_clean;
    report
}

pub(super) fn accept_heartbeat(
    state: &NodeState,
    relay: &RwLock<RelayRegistry>,
    heartbeat: NodeHeartbeatResponse,
) -> Option<NodeRelease> {
    let release = heartbeat.release.clone();
    accept_heartbeat_at(state, relay, heartbeat, Instant::now());
    release
}

pub(super) fn accept_heartbeat_at(
    state: &NodeState,
    relay: &RwLock<RelayRegistry>,
    mut heartbeat: NodeHeartbeatResponse,
    received: Instant,
) {
    if received.elapsed() >= MASTER_AUTH_LEASE {
        return;
    }
    if let Some(table) = &heartbeat.route_table {
        if validate_route_table(table).is_err() {
            eprintln!("master returned a reserved or invalid return table");
            return;
        }
    }
    // Fetch outside the kernel mutation gate. In particular, a blocked download
    // must never hold the config lock required by the expiry watchdog.
    let mut config = state.config.read().expect("node config poisoned").clone();
    config.command_deadline = Some(received + MASTER_AUTH_LEASE);
    let geosite_error = if heartbeat.network.pmmandns_geosite_enabled && heartbeat.geosite.is_none()
    {
        Some("主控没有可用 geosite 资源，保留旧规则".into())
    } else {
        state
            .pmmandns
            .prepare_geosite(&config, heartbeat.geosite.as_ref())
            .err()
    };
    let mut authorization = state
        .authorization
        .lock()
        .expect("authorization gate poisoned");
    // A response delayed behind kernel cleanup must not resurrect an old lease.
    if received.elapsed() >= MASTER_AUTH_LEASE {
        return;
    }
    authorization.quarantined = false;
    let gateway_transition = heartbeat.gateway_transition.take();
    let gateway_error = apply_master_gateway_addresses(
        &mut config,
        &heartbeat.network,
        gateway_transition.as_ref(),
    )
    .err();
    if gateway_error.is_none() {
        let mut live = state.config.write().expect("node config poisoned");
        live.bootstrap_addresses.clear();
        live.ipv4_address.clone_from(&config.ipv4_address);
        live.ipv6_address.clone_from(&config.ipv6_address);
    }
    if let Some(error) = &geosite_error {
        eprintln!("geosite update failed; keeping previous policy: {error}");
    }
    let fatal_geosite_error =
        geosite_error.filter(|_| state.pmmandns.geosite.lock().unwrap().is_none());
    let sync_error =
        fatal_geosite_error.or(gateway_error.map(|error| format!("节点网关地址配置失败：{error}")));
    let sync_error = sync_error.or_else(|| {
        state
            .pmmandns
            .update(&config, &heartbeat.network, &heartbeat.active)
            .err()
            .map(|error| format!("pmmandns 配置失败：{error}"))
    });
    // Configuration errors must be visible even with no active clients; the
    // peer error report below is empty in that case.
    {
        let mut previous = state.pmmandns.last_sync_error.lock().unwrap();
        if *previous != sync_error {
            if let Some(error) = &sync_error {
                eprintln!("node network configuration failed: {error}");
            } else if previous.is_some() {
                println!("node network configuration recovered");
            }
            *previous = sync_error.clone();
        }
    }
    let relay_peers = std::mem::take(&mut heartbeat.relay_peers);
    let mut rejected = NodeHeartbeatRequest::default();
    if let Some(error) = &sync_error {
        // Do not install a peer and merely erase its acknowledgement. Withdraw
        // the old authorization, then retry from the next complete snapshot.
        rejected
            .errors
            .extend(heartbeat.active.drain(..).map(|peer| SyncError {
                device_id: peer.device_id,
                public_key: peer.public_key,
                config_version: peer.config_version,
                error: error.clone(),
            }));
        rejected
            .port_forward_errors
            .extend(
                heartbeat
                    .port_forwards
                    .drain(..)
                    .map(|forward| PortForwardSyncError {
                        forward_id: forward.forward_id,
                        config_version: forward.config_version,
                        error: "node gateway configuration failed".into(),
                    }),
            );
    }
    authorization.last_heartbeat = Some(received);
    authorization.report = reconcile(
        state,
        heartbeat,
        &mut authorization.pending_cleanup,
        received + MASTER_AUTH_LEASE,
    );
    if sync_error.is_some() {
        authorization.report.cleanup_ok = false;
        authorization.report.errors.extend(rejected.errors);
        authorization
            .report
            .port_forward_errors
            .extend(rejected.port_forward_errors);
    }
    let deadline = received + MASTER_AUTH_LEASE;
    if authorization.report.cleanup_ok && Instant::now() < deadline {
        config.command_deadline = Some(deadline);
        if let Err(e) = set_gateway_up(&config, true) {
            authorization.report.cleanup_ok = false;
            eprintln!("authorized node interface recovery failed: {e}");
        }
    }
    // Only grant relay service after successful, in-time reconciliation.
    // An already UP link must be actively fenced on *every* incomplete
    // cleanup, including when fresh heartbeats keep arriving indefinitely.
    if authorization.report.cleanup_ok && Instant::now() < deadline {
        if authorization.report.errors.is_empty()
            && authorization.report.port_forward_errors.is_empty()
        {
            authorization.report.applied_gateway_transition = gateway_transition.map(|t| t.id);
        }
        relay
            .write()
            .expect("relay registry poisoned")
            .update(relay_peers);
    } else {
        relay
            .write()
            .expect("relay registry poisoned")
            .update(Vec::new());
        let report = &mut authorization.report;
        report.cleanup_ok = false;
        report.released_forward_ids.clear();
        report
            .errors
            .extend(report.applied.drain(..).map(|peer| SyncError {
                device_id: peer.device_id,
                public_key: peer.public_key,
                config_version: peer.config_version,
                error: "node gateway quarantined".into(),
            }));
        report
            .port_forward_errors
            .extend(
                report
                    .applied_port_forwards
                    .drain(..)
                    .map(|forward| PortForwardSyncError {
                        forward_id: forward.forward_id,
                        config_version: forward.config_version,
                        error: "node gateway quarantined".into(),
                    }),
            );
        let config = state.config.read().expect("node config poisoned");
        quarantine(&config);
    }
    // A large stderr must not make the master's next heartbeat reject every
    // retry. The master enforces a 4096-byte ceiling on individual errors.
    for message in authorization.report.errors.iter_mut().map(|e| &mut e.error) {
        message.truncate(message.floor_char_boundary(4096));
    }
    for error in &mut authorization.report.port_forward_errors {
        error.error.truncate(error.error.floor_char_boundary(4096));
    }
    if !authorization.report.errors.is_empty() {
        let detail = authorization
            .report
            .errors
            .first()
            .map(|error| error.error.as_str())
            .unwrap_or("unknown synchronization error");
        eprintln!(
            "master authorization snapshot sync failed: {} pending_cleanup={} detail={detail}",
            authorization.report.errors.len(),
            authorization.pending_cleanup.len()
        );
    }
}

fn quarantine(config: &NodeConfig) -> bool {
    let down = set_gateway_up(config, false).is_ok();
    if !down {
        eprintln!("node interface quarantine failed");
    }
    // An ingress node can forward to a client attached to a *different*
    // node. Taking the local WireGuard link down does not fence that DNAT.
    stop_new_forwards(config);
    down
}

pub(super) fn expire_authorization(state: &NodeState, relay: &RwLock<RelayRegistry>, now: Instant) {
    let mut authorization = state
        .authorization
        .lock()
        .expect("authorization gate poisoned");
    if !authorization.expired(now) || authorization.quarantined {
        return;
    }
    withdraw_authorization(state, relay, &mut authorization, Vec::new());
}

/// Disable all traffic before acknowledging a disabled node. A restart has
/// no in-memory leases, so the kernel inventory is authoritative here too.
pub(super) fn cleanup_report(
    state: &NodeState,
    relay: &RwLock<RelayRegistry>,
    revoked_forward_ids: Vec<String>,
) -> Result<NodeHeartbeatRequest, String> {
    let mut authorization = state
        .authorization
        .lock()
        .expect("authorization gate poisoned");
    authorization.last_heartbeat = None;
    if !authorization.quarantined || !revoked_forward_ids.is_empty() {
        withdraw_authorization(state, relay, &mut authorization, revoked_forward_ids);
    }
    if !authorization.report.cleanup_ok {
        return Err("disabled node cleanup incomplete".into());
    }
    Ok(NodeHeartbeatRequest {
        cleanup_only: true,
        cleanup_ok: true,
        released_forward_ids: std::mem::take(&mut authorization.report.released_forward_ids),
        ..Default::default()
    })
}

fn withdraw_authorization(
    state: &NodeState,
    relay: &RwLock<RelayRegistry>,
    authorization: &mut AuthorizationState,
    revoked_forward_ids: Vec<String>,
) {
    // DNS is part of the node authorization boundary.  Do not leave the
    // resolver serving the internal interface after the master lease expires.
    state.pmmandns.stop();
    relay
        .write()
        .expect("relay registry poisoned")
        .update(Vec::new());
    let route_table = state
        .config
        .read()
        .expect("node config poisoned")
        .route_table
        .clone();
    // Stop traffic before potentially slow per-peer cleanup. This affects only
    // this node's dedicated interface, never host/default routes or other VPNs.
    let config = state.config.read().expect("node config poisoned");
    let down = quarantine(&config);
    drop(config);
    // Also scan the dedicated kernel interface: after a restart memory is empty,
    // but old WireGuard peers can remain. Keep failed removals for the next tick.
    authorization.report = reconcile(
        state,
        NodeHeartbeatResponse {
            gateway_transition: None,
            cleanup_only: true,
            relay_peers: Vec::new(),
            active: Vec::new(),
            route_table,
            network: NodeNetworkConfig::default(),
            release: None,
            geosite: None,
            port_forwards: Vec::new(),
            revoked_forward_ids,
            port_forward_snat_ipv4: None,
        },
        &mut authorization.pending_cleanup,
        // Expired cleanup is incremental: don't monopolize the gate with an
        // unbounded batch. Failed/pending removals are retried on the next tick.
        Instant::now() + KERNEL_COMMAND_TIMEOUT,
    );
    authorization.report.cleanup_ok &= down;
    authorization.quarantined = authorization.report.cleanup_ok;
    if !authorization.report.cleanup_ok {
        authorization.report.released_forward_ids.clear();
        eprintln!("authorization cleanup incomplete; retrying");
    }
}
