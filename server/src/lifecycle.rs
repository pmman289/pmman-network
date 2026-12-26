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

/// A gateway command cannot participate in the PostgreSQL transaction.
/// Publish the durable denial first, then report any local cleanup failure.
pub(super) fn cleanup_gateway(state: &AppState, keys: Vec<String>) -> StatusCode {
    let mut result = StatusCode::NO_CONTENT;
    if let Some(interface) = &state.gateway.interface {
        for key in keys {
            if remove_gateway_peer(&state.gateway, interface, &key).is_err() {
                result = StatusCode::BAD_GATEWAY;
            }
        }
    }
    result
}
