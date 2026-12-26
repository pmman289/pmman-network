//! Revocation is one durable transition. Callers hold the affected registry
//! write locks in devices -> users -> nodes order, call commit, and only
//! publish the replacement snapshots after it succeeds.
use super::*;

pub(super) struct Revocation<'a> {
    pub devices: &'a HashMap<Uuid, Device>,
    pub users: Option<&'a HashMap<String, UserAccount>>,
    pub nodes: Option<&'a HashMap<String, Node>>,
    pub disabled_node: Option<&'a str>,
    pub disconnected: Vec<Uuid>,
}

impl<'a> Revocation<'a> {
    pub fn new(devices: &'a HashMap<Uuid, Device>, disconnected: Vec<Uuid>) -> Self {
        Self {
            devices,
            users: None,
            nodes: None,
            disabled_node: None,
            disconnected,
        }
    }

    pub fn commit(self, state: &AppState) -> Result<(), String> {
        if let Some(database) = &state.database {
            let devices = serde_json::to_string(self.devices).map_err(|_| "设备记录编码失败")?;
            let users = self
                .users
                .map(serde_json::to_string)
                .transpose()
                .map_err(|_| "账户记录编码失败")?;
            let nodes = self
                .nodes
                .map(serde_json::to_string)
                .transpose()
                .map_err(|_| "节点记录编码失败")?;
            let disabled = self.disabled_node.map(str::to_owned);
            let ids = self.disconnected;
            return database.on_transaction(move|tx|{
                if let Some(users)=users{db::PgStore::put_document_in(tx,"users",&users)?;}
                if let Some(nodes)=nodes{db::PgStore::put_document_in(tx,"nodes",&nodes)?;}
                if !ids.is_empty(){
                    db::PgStore::put_document_in(tx,"devices",&devices)?;
                }
                if let Some(node)=disabled {
                    tx.execute(
                        "UPDATE port_forward_allocations SET state='releasing',updated_at=CURRENT_TIMESTAMP,
                         expires_at=NULL,error_message='节点已停用'
                         WHERE node_id=$1 AND state NOT IN ('releasing','released','expired')",&[&node]
                    ).map_err(|_|"撤销停用节点转发失败")?;
                }
                if !ids.is_empty(){
                    let expires=Utc::now()+Duration::seconds(port_forward::GRACE_SECONDS);
                    tx.execute("UPDATE port_forward_allocations SET state='error',updated_at=CURRENT_TIMESTAMP,
                        expires_at=$2,error_message='客户端已断开，等待重连恢复'
                        WHERE device_id=ANY($1) AND state IN ('pending','applying','active')",&[&ids,&expires])
                        .map_err(|_|"暂停离线设备转发失败")?;
                }
                Ok(())
            });
        }
        // The legacy file-backed registry is retained for compatibility tests.
        if let Some(users) = self.users {
            persist_users(state, users)?;
        }
        if let Some(nodes) = self.nodes {
            persist_nodes(state, nodes)?;
        }
        if let Some(node) = self.disabled_node {
            state.port_forward_store.disable_node(node)?;
        }
        for id in self.disconnected {
            state.port_forward_store.disconnect_device(id)?;
        }
        Ok(())
    }
}

/// Always re-read the generation under the device writer lock. A client may
/// have reconnected after the durable revocation but before this callback.
pub(super) fn cleanup_gateway(state: &AppState, ids: &[Uuid]) -> StatusCode {
    if ids.is_empty() {
        return StatusCode::NO_CONTENT;
    }
    let mut devices = state.devices.write().expect("device registry poisoned");
    match reconcile_gateway(state, &mut devices, Some(ids)) {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::BAD_GATEWAY,
    }
}

pub(super) fn reconcile_gateway(
    state: &AppState,
    devices: &mut HashMap<Uuid, Device>,
    ids: Option<&[Uuid]>,
) -> Result<(), String> {
    reconcile_gateway_with(state, devices, ids, |interface, key| {
        remove_gateway_peer(&state.gateway, interface, key)
    })
}

/// Run only during bootstrap or under the device writer lock. The persisted
/// revoked generation doubles as the retry record. A successful kernel
/// removal never releases a live account's lease or erases its key history.
pub(super) fn reconcile_gateway_with(
    state: &AppState,
    devices: &mut HashMap<Uuid, Device>,
    ids: Option<&[Uuid]>,
    mut remove: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut pending = devices
        .values()
        .filter(|device| {
            device.gateway_cleanup_pending(&state.gateway)
                && ids.is_none_or(|ids| ids.contains(&device.device_id))
        })
        .peekable();
    if pending.peek().is_none() {
        return Ok(());
    }
    let active: HashSet<_> = devices
        .values()
        .filter(|device| device.local_gateway() && device.status == "active")
        .map(|device| device.public_key.as_str())
        .collect();
    let mut attempts = HashMap::new();
    let mut confirmed = Vec::new();
    let mut failed = false;
    for device in pending {
        let Some(interface) = state.gateway.interface.as_deref() else {
            failed = true;
            continue;
        };
        if matches!(&device.legacy_peer, Some(LegacyPeer::Installed(old)) if old != interface) {
            failed = true;
            continue;
        }
        // The kernel identifies a peer by (interface, key), not device UUID.
        // Reuse by a live generation supersedes every older withdrawal of it.
        let key = device.public_key.as_str();
        if active.contains(key)
            || *attempts
                .entry(key)
                .or_insert_with(|| remove(interface, key).is_ok())
        {
            confirmed.push(device.device_id);
        } else {
            failed = true;
        }
    }
    if !confirmed.is_empty() {
        let mut next = devices.clone();
        for id in confirmed {
            next.get_mut(&id).expect("device disappeared").legacy_peer = Some(LegacyPeer::Removed);
        }
        persist_devices(state, &next)?;
        *devices = next;
    }
    if failed {
        return Err("旧网关撤权待重试，请核对原接口与网关状态".into());
    }
    Ok(())
}

/// A legacy forwarding rule may outlive its entire device document. While
/// waiting for its entrance node to acknowledge removal, quarantine the
/// target independently of the ordinary address-lease ledger.
pub(super) type OrphanTargets = HashMap<String, (String, IpAddr)>;

pub(super) fn confirm_orphans(state: &AppState, node: &str, released: &[String]) {
    if released.is_empty() {
        return;
    }
    let mut targets = state
        .orphan_targets
        .write()
        .expect("orphan targets poisoned");
    for id in released {
        if targets.get(id).is_some_and(|(owner, _)| owner == node) {
            targets.remove(id);
        }
    }
}

/// No peer remains authorized across a master restart. Matched device
/// leases get a reconnect grace period. Unowned targets must wait for a
/// release ACK and can never reappear in the desired snapshot.
pub(super) fn recover(
    database: &db::PgStore,
    state: &AppState,
    devices: &HashMap<Uuid, Device>,
    persist: bool,
) -> Result<(), String> {
    let users = state.users.read().expect("user registry poisoned");
    let owners=devices.values().filter(|d|d.status!="released" &&
        users.get(&d.username).is_some_and(|user|user.enabled && user.user_id==d.user_id))
        .map(|d|serde_json::json!({"device_id":d.device_id,"user_id":d.user_id,"ipv4":d.ipv4,"ipv6":d.ipv6})).collect::<Vec<_>>();
    drop(users);
    let owners = serde_json::to_string(&owners).map_err(|_| "设备归属编码失败")?;
    let documents = persist
        .then(|| serde_json::to_string(devices))
        .transpose()
        .map_err(|_| "设备记录编码失败")?;
    let releasing = database.on_transaction(move |tx| {
        if let Some(payload) = documents {
            db::PgStore::put_document_in(tx, "devices", &payload)?;
        }
        tx.execute(
            "WITH owners AS MATERIALIZED (
                SELECT * FROM jsonb_to_recordset($1::text::jsonb)
                    AS owner(device_id uuid,user_id text,ipv4 text,ipv6 text)
             )
             UPDATE port_forward_allocations a SET state='releasing',updated_at=CURRENT_TIMESTAMP,
                expires_at=NULL,error_message='设备或地址归属已失效'
             WHERE a.state IN ('pending','applying','active','error')
                AND NOT EXISTS (SELECT 1 FROM owners o WHERE o.device_id=a.device_id
                    AND o.user_id=a.user_id AND a.target_address IN (o.ipv4,o.ipv6))",
            &[&owners],
        )
        .map_err(|_| "撤销失去设备归属的转发失败")?;
        let expires = Utc::now() + Duration::seconds(port_forward::GRACE_SECONDS);
        tx.execute(
            "UPDATE port_forward_allocations SET state='error',updated_at=CURRENT_TIMESTAMP,
                expires_at=$1,error_message='客户端已断开，等待重连恢复'
             WHERE state IN ('pending','applying','active')",
            &[&expires],
        )
        .map_err(|_| "暂停待重新连接的转发失败")?;
        tx.query(
            "SELECT forward_id,node_id,device_id,user_id,target_address
            FROM port_forward_allocations WHERE state='releasing'",
            &[],
        )
        .map_err(|_| "读取待清理转发地址失败".into())
    })?;
    let mut targets = HashMap::new();
    for row in releasing {
        let device_id: Uuid = row.get(2);
        let target: IpAddr = row
            .get::<_, &str>(4)
            .parse()
            .map_err(|_| "旧转发目标地址无效")?;
        if devices.get(&device_id).is_some_and(|d| {
            d.status != "released"
                && d.user_id == row.get::<_, &str>(3)
                && (d.ipv4.parse().ok() == Some(target) || d.ipv6.parse().ok() == Some(target))
        }) {
            continue;
        }
        targets.insert(row.get(0), (row.get(1), target));
    }
    *state
        .orphan_targets
        .write()
        .expect("orphan targets poisoned") = targets;
    Ok(())
}
