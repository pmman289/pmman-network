use crate::db::PgStore;
use chrono::{DateTime, Duration, Utc};
use postgres::{GenericClient, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use pmman_protocol::{
    AppliedPortForward, NodePortForward, PortForwardProtocol, PortForwardSyncError,
};

pub const GRACE_SECONDS: i64 = 300;
/// Changes to entries and policies share the same lock as the transactional
/// quota check and port reservation. No HTTP/registry lock is acquired by a
/// PostgreSQL worker. The unique indexes are the final collision guard.
fn lock_catalog(tx: &mut postgres::Transaction<'_>) -> Result<(), String> {
    tx.batch_execute("SELECT pg_advisory_xact_lock(hashtextextended('pmman-port-forward',0))")
        .map_err(|_| "锁定端口转发目录失败".into())
}

#[derive(Clone)]
pub struct PortForwardStore {
    backend: Backend,
}

#[derive(Clone)]
enum Backend {
    Postgres(PgStore),
    #[cfg(test)]
    Memory(Arc<Mutex<MemoryState>>),
}

#[cfg(test)]
#[derive(Default)]
struct MemoryState {
    entries: HashMap<String, EntryRecord>,
    policies: HashMap<String, PolicyRecord>,
    allocations: HashMap<String, AllocationRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntryRecord {
    pub entry_id: String,
    pub node_id: String,
    pub name: String,
    pub public_address: String,
    pub hostname: Option<String>,
    pub family: String,
    pub protocols: Vec<PortForwardProtocol>,
    pub ranges: Vec<PortRange>,
    pub reserved_ports: Vec<u16>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyRecord {
    pub enabled: bool,
    pub max_active_forwards: u32,
    pub allowed_entry_ids: Vec<String>,
    pub allowed_protocols: Vec<PortForwardProtocol>,
    pub allowed_target_ports: Option<Vec<u16>>,
    pub allowed_families: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllocationRecord {
    pub forward_id: String,
    pub user_id: String,
    pub username: String,
    pub device_id: Uuid,
    pub entry_id: String,
    pub node_id: String,
    pub protocols: Vec<PortForwardProtocol>,
    pub public_port: u16,
    pub target_address: String,
    pub target_port: u16,
    pub state: String,
    pub config_version: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub error_message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryPrecondition {
    Absent,
    Present,
    Any,
}

impl EntryPrecondition {
    fn permits(self, exists: bool, archived: bool) -> bool {
        match self {
            Self::Absent => !exists,
            Self::Present => exists && !archived,
            Self::Any => true,
        }
    }
}

impl PortForwardStore {
    pub fn from_database(database: &PgStore) -> Self {
        Self {
            backend: Backend::Postgres(database.clone()),
        }
    }

    #[cfg(test)]
    pub fn open(url: &str) -> Result<Self, String> {
        Ok(Self::from_database(&PgStore::connect(url)?))
    }

    #[cfg(test)]
    pub fn memory() -> Result<Self, String> {
        Ok(Self {
            backend: Backend::Memory(Arc::new(Mutex::new(MemoryState::default()))),
        })
    }

    #[cfg(test)]
    pub fn entry(&self, entry_id: &str) -> Result<Option<EntryRecord>, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let entry_id = entry_id.to_owned();
                database.on_thread(move |client| load_entry(client, &entry_id))
            }
            #[cfg(test)]
            Backend::Memory(state) => Ok(state
                .lock()
                .map_err(|_| "端口转发内存锁损坏".to_string())?
                .entries
                .get(entry_id)
                .cloned()),
        }
    }

    pub fn entries(&self) -> Result<Vec<EntryRecord>, String> {
        match &self.backend {
            Backend::Postgres(database) => database.on_thread(|client| {
                client
                    .query(
                        &format!("{ENTRY_SQL} WHERE archived_at IS NULL ORDER BY entry_id"),
                        &[],
                    )
                    .map_err(|_| "读取端口入口失败")?
                    .iter()
                    .map(entry_from_row)
                    .collect()
            }),
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut values = state
                    .lock()
                    .map_err(|_| "端口转发内存锁损坏".to_string())?
                    .entries
                    .values()
                    .cloned()
                    .collect::<Vec<_>>();
                values.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
                Ok(values)
            }
        }
    }

    #[cfg(test)]
    pub fn save_entry(&self, entry: &EntryRecord) -> Result<(), String> {
        self.save_entry_if(entry, EntryPrecondition::Any)
            .map(|_| ())
    }

    /// A false result indicates a failed HTTP precondition. Check it under
    /// the same catalog lock as the upsert to serialize concurrent creators.
    pub fn save_entry_if(
        &self,
        entry: &EntryRecord,
        condition: EntryPrecondition,
    ) -> Result<bool, String> {
        validate_entry(entry)?;
        match &self.backend {
            Backend::Postgres(database) => {
                let entry = entry.clone();
                database.on_thread(move |client| {
                    let mut tx = client.transaction().map_err(|e| e.to_string())?;
                    lock_catalog(&mut tx)?;
                    let existing = tx.query_opt("SELECT node_id,public_address,family,enabled,archived_at IS NOT NULL FROM forward_entries WHERE entry_id=$1 FOR UPDATE", &[&entry.entry_id]).map_err(|e| e.to_string())?;
                    if !condition.permits(existing.is_some(),existing.as_ref().is_some_and(|row|row.get::<_,bool>(4))){
                        return Ok(false)
                    }
                    if entry.enabled{
                        let rows=tx.query(&format!("{ENTRY_SQL} WHERE archived_at IS NULL AND enabled AND e.node_id=$1 AND e.family=$2 AND e.entry_id<>$3"),&[&entry.node_id,&entry.family,&entry.entry_id]).map_err(|_|"查询同节点端口冲突失败")?;
                        for row in &rows{check_listener_overlap(&entry,&entry_from_row(row)?)?;}
                    }
                    if let Some(row) = existing {
                        if row.get::<_,bool>(4){return Err("该入口 ID 已归档，请使用新的 ID".into());}
                        let active = tx.query("SELECT public_port,protocols FROM port_forward_allocations WHERE entry_id=$1 AND state NOT IN ('released','expired')", &[&entry.entry_id]).map_err(|e| e.to_string())?;
                        if !active.is_empty() {
                            let changed = row.get::<_, String>(0) != entry.node_id
                                || row.get::<_, String>(1) != entry.public_address
                                || row.get::<_, String>(2) != entry.family
                                || !row.get::<_, bool>(3)
                                || !entry.enabled;
                            if changed {
                                return Err("入口仍有活动转发，不能停用或修改节点、公网地址和地址族；请先释放转发".into());
                            }
                            for item in active {
                                let port: u16 = item.get::<_, i32>(0) as u16;
                                let protocols: Vec<PortForwardProtocol> =
                                    serde_json::from_str(item.get::<_, String>(1).as_str())
                                        .map_err(|e| e.to_string())?;
                                if !port_in_entry(&entry, port)
                                    || !protocols_supported(&protocols, &entry.protocols)
                                {
                                    return Err(
                                    "新的端口范围或协议不能覆盖已有活动转发，请先释放受影响的转发"
                                        .into(),
                                );
                                }
                            }
                        }
                    }
                    let protocols =
                        serde_json::to_string(&entry.protocols).map_err(|e| e.to_string())?;
                    tx.execute("INSERT INTO forward_entries(entry_id,node_id,name,public_address,hostname,family,protocols,enabled,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,CURRENT_TIMESTAMP) ON CONFLICT(entry_id) DO UPDATE SET node_id=EXCLUDED.node_id,name=EXCLUDED.name,public_address=EXCLUDED.public_address,hostname=EXCLUDED.hostname,family=EXCLUDED.family,protocols=EXCLUDED.protocols,enabled=EXCLUDED.enabled,updated_at=CURRENT_TIMESTAMP", &[&entry.entry_id,&entry.node_id,&entry.name,&entry.public_address,&entry.hostname,&entry.family,&protocols,&entry.enabled]).map_err(|e| e.to_string())?;
                    tx.execute(
                        "DELETE FROM forward_entry_ranges WHERE entry_id=$1",
                        &[&entry.entry_id],
                    )
                    .map_err(|e| e.to_string())?;
                    let starts:Vec<_>=entry.ranges.iter().map(|r|i32::from(r.start)).collect();
                    let ends:Vec<_>=entry.ranges.iter().map(|r|i32::from(r.end)).collect();
                    tx.execute("INSERT INTO forward_entry_ranges(entry_id,start_port,end_port)
                        SELECT $1, * FROM unnest($2::int[],$3::int[])",&[&entry.entry_id,&starts,&ends])
                        .map_err(|_|"保存入口端口范围失败")?;
                    tx.execute("DELETE FROM forward_entry_reserved_ports WHERE entry_id=$1",&[&entry.entry_id])
                        .map_err(|_|"更新入口保留端口失败")?;
                    let reserved:Vec<_>=entry.reserved_ports.iter().copied().map(i32::from).collect();
                    tx.execute("INSERT INTO forward_entry_reserved_ports(entry_id,port)
                        SELECT $1,unnest($2::int[])",&[&entry.entry_id,&reserved])
                        .map_err(|_|"保存入口保留端口失败")?;
                    tx.commit().map_err(|e| e.to_string())?;
                    Ok(true)
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut state = state.lock().map_err(|_| "端口转发内存锁损坏".to_string())?;
                if !condition.permits(state.entries.contains_key(&entry.entry_id), false) {
                    return Ok(false);
                }
                for other in state.entries.values() {
                    check_listener_overlap(entry, other)?;
                }
                if let Some(old) = state.entries.get(&entry.entry_id) {
                    let active = state
                        .allocations
                        .values()
                        .filter(|a| a.entry_id == entry.entry_id && is_live(&a.state))
                        .collect::<Vec<_>>();
                    if !active.is_empty()
                        && (!entry.enabled
                            || old.node_id != entry.node_id
                            || old.public_address != entry.public_address
                            || old.family != entry.family)
                    {
                        return Err(
                            "入口仍有活动转发，不能停用或修改节点、公网地址和地址族；请先释放转发"
                                .into(),
                        );
                    }
                    if active.iter().any(|a| {
                        !port_in_entry(entry, a.public_port)
                            || !protocols_supported(&a.protocols, &entry.protocols)
                    }) {
                        return Err(
                            "新的端口范围或协议不能覆盖已有活动转发，请先释放受影响的转发".into(),
                        );
                    }
                }
                state.entries.insert(entry.entry_id.clone(), entry.clone());
                Ok(true)
            }
        }
    }

    pub fn delete_entry(&self, entry_id: &str) -> Result<(), String> {
        let conflict = "入口仍有活动或保留中的端口转发，不能删除";
        match &self.backend {
            Backend::Postgres(database) => {
                let id = entry_id.to_owned();
                database.on_transaction(move |tx| {
                    lock_catalog(tx)?;
                    if tx
                        .query_one(
                            "SELECT EXISTS(SELECT 1 FROM port_forward_allocations
                        WHERE entry_id=$1 AND state NOT IN ('released','expired'))",
                            &[&id],
                        )
                        .map_err(|_| "读取端口占用失败")?
                        .get::<_, bool>(0)
                    {
                        return Err(conflict.into());
                    }
                    tx.execute(
                        "UPDATE forward_entries SET archived_at=CURRENT_TIMESTAMP,enabled=FALSE,
                        updated_at=CURRENT_TIMESTAMP WHERE entry_id=$1 AND archived_at IS NULL",
                        &[&id],
                    )
                    .map_err(|_| "归档端口入口失败")?;
                    Ok(())
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut state = state.lock().map_err(|_| "端口转发内存锁损坏")?;
                if state
                    .allocations
                    .values()
                    .any(|a| a.entry_id == entry_id && is_live(&a.state))
                {
                    return Err(conflict.into());
                }
                state.entries.remove(entry_id);
                Ok(())
            }
        }
    }

    pub fn policies(&self) -> Result<HashMap<String, PolicyRecord>, String> {
        match &self.backend {
            Backend::Postgres(database) => database.on_thread(|client| {
                client
                    .query(
                        "SELECT enabled,max_active_forwards,allowed_entry_ids,allowed_protocols,
                    allowed_target_ports,allowed_families,user_id FROM user_forward_policies",
                        &[],
                    )
                    .map_err(|_| "读取端口授权失败")?
                    .iter()
                    .map(|row| Ok((row.get(6), policy_from_row(row)?)))
                    .collect()
            }),
            #[cfg(test)]
            Backend::Memory(state) => Ok(state
                .lock()
                .map_err(|_| "端口转发内存锁损坏")?
                .policies
                .clone()),
        }
    }

    pub fn counts(&self) -> Result<HashMap<String, u32>, String> {
        match &self.backend {
            Backend::Postgres(database) => database.on_thread(|client| {
                client
                    .query(
                        "SELECT entry_id,COUNT(*) FROM port_forward_allocations
                    WHERE state NOT IN ('released','expired') GROUP BY entry_id",
                        &[],
                    )
                    .map_err(|_| "读取端口占用失败")?
                    .iter()
                    .map(|row| {
                        Ok((
                            row.get(0),
                            u32::try_from(row.get::<_, i64>(1)).map_err(|_| "端口数量越界")?,
                        ))
                    })
                    .collect()
            }),
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut counts = HashMap::new();
                for a in state
                    .lock()
                    .map_err(|_| "端口转发内存锁损坏")?
                    .allocations
                    .values()
                    .filter(|a| is_live(&a.state))
                {
                    *counts.entry(a.entry_id.clone()).or_default() += 1;
                }
                Ok(counts)
            }
        }
    }

    pub fn policy(&self, user_id: &str) -> Result<PolicyRecord, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let user_id = user_id.to_owned();
                database.on_thread(move |client| load_policy(client, &user_id))
            }
            #[cfg(test)]
            Backend::Memory(state) => Ok(state
                .lock()
                .map_err(|_| "端口转发内存锁损坏".to_string())?
                .policies
                .get(user_id)
                .cloned()
                .unwrap_or_default()),
        }
    }

    pub fn save_policy(&self, user_id: &str, policy: &PolicyRecord) -> Result<(), String> {
        validate_policy(policy)?;
        match &self.backend {
            Backend::Postgres(database) => {
                let user = user_id.to_owned();
                let policy = policy.clone();
                database.on_transaction(move|tx|{
                    lock_catalog(tx)?;
                    let supported:HashMap<String,String>=tx.query(
                        "SELECT entry_id,family FROM forward_entries WHERE entry_id=ANY($1) AND archived_at IS NULL",
                        &[&policy.allowed_entry_ids]
                    ).map_err(|_|"读取授权入口失败")?.iter().map(|row|(row.get(0),row.get(1))).collect();
                    if policy.allowed_entry_ids.iter().any(|id|!supported.contains_key(id)){
                        return Err("授权入口包含不存在的入口".into());
                    }
                    let entries=serde_json::to_string(&policy.allowed_entry_ids).map_err(|_|"编码允许入口失败")?;
                    let protocols=serde_json::to_string(&policy.allowed_protocols).map_err(|_|"编码允许协议失败")?;
                    let ports=policy.allowed_target_ports.as_ref().map(serde_json::to_string).transpose().map_err(|_|"编码允许目标端口失败")?;
                    let families=serde_json::to_string(&policy.allowed_families).map_err(|_|"编码允许地址族失败")?;
                    tx.execute("INSERT INTO user_forward_policies(user_id,enabled,max_active_forwards,
                        allowed_entry_ids,allowed_protocols,allowed_target_ports,allowed_families,updated_at)
                        VALUES($1,$2,$3,$4,$5,$6,$7,CURRENT_TIMESTAMP)
                        ON CONFLICT(user_id) DO UPDATE SET enabled=EXCLUDED.enabled,max_active_forwards=EXCLUDED.max_active_forwards,
                        allowed_entry_ids=EXCLUDED.allowed_entry_ids,allowed_protocols=EXCLUDED.allowed_protocols,
                        allowed_target_ports=EXCLUDED.allowed_target_ports,allowed_families=EXCLUDED.allowed_families,
                        updated_at=CURRENT_TIMESTAMP",&[&user,&policy.enabled,&(policy.max_active_forwards as i32),&entries,&protocols,&ports,&families])
                        .map_err(|_|"保存端口转发策略失败")?;
                    let rows=tx.query("SELECT * FROM port_forward_allocations
                        WHERE user_id=$1 AND state IN ('pending','applying','active','error')
                        ORDER BY created_at DESC,forward_id FOR UPDATE",&[&user]).map_err(|_|"锁定用户转发失败")?;
                    let allocations=rows.iter().map(allocation_from_row).collect::<Result<Vec<_>,_>>()?;
                    let revoke=revoked_by_policy(&policy,&supported,allocations);
                    if !revoke.is_empty(){
                        tx.execute("UPDATE port_forward_allocations SET state='releasing',updated_at=CURRENT_TIMESTAMP,
                            expires_at=NULL,error_message='端口转发授权已变更' WHERE forward_id=ANY($1)",&[&revoke])
                            .map_err(|_|"撤销不再授权的转发失败")?;
                    }
                    tx.execute("INSERT INTO pmman_audit_events(event_type,resource_type,resource_id)
                        VALUES('forward-policy.updated','user',$1)",&[&user]).map_err(|_|"记录转发授权审计失败")?;
                    Ok(())
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut state = state.lock().map_err(|_| "端口转发内存锁损坏")?;
                let supported = state
                    .entries
                    .iter()
                    .map(|(id, e)| (id.clone(), e.family.clone()))
                    .collect();
                let mut allocations: Vec<_> = state
                    .allocations
                    .values()
                    .filter(|a| a.user_id == user_id && is_live(&a.state) && a.state != "releasing")
                    .cloned()
                    .collect();
                allocations
                    .sort_by_key(|a| (std::cmp::Reverse(a.created_at), a.forward_id.clone()));
                for id in revoked_by_policy(policy, &supported, allocations) {
                    let a = state
                        .allocations
                        .get_mut(&id)
                        .expect("allocation disappeared");
                    a.state = "releasing".into();
                    a.expires_at = None;
                }
                state.policies.insert(user_id.into(), policy.clone());
                Ok(())
            }
        }
    }

    pub fn active_count(&self, user_id: &str) -> Result<u32, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let user = user_id.to_owned();
                database.on_thread(move |client| {
                    let count: i64 = client
                        .query_one(
                            "SELECT COUNT(*) FROM port_forward_allocations
                        WHERE user_id=$1 AND state NOT IN ('released','expired')",
                            &[&user],
                        )
                        .map_err(|_| "读取用户端口占用失败")?
                        .get(0);
                    count.try_into().map_err(|_| "用户端口占用数量越界".into())
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => Ok(state
                .lock()
                .map_err(|_| "端口转发内存锁损坏")?
                .allocations
                .values()
                .filter(|a| a.user_id == user_id && is_live(&a.state))
                .count() as u32),
        }
    }

    pub fn allocate(
        &self,
        user_id: &str,
        username: &str,
        device_id: Uuid,
        entry: &EntryRecord,
        protocols: &[PortForwardProtocol],
        target: std::net::SocketAddr,
    ) -> Result<AllocationRecord, String> {
        validate_protocols(protocols)?;
        if target.is_ipv4() != (entry.family == "ipv4")
            || target.port() == 0
            || target.ip().is_multicast()
            || target.ip().is_unspecified()
        {
            return Err("转发设备地址族或端口无效".into());
        }
        let target_port = target.port();
        let now = Utc::now();
        let mut record = AllocationRecord {
            forward_id: format!("pf_{}", Uuid::new_v4().simple()),
            user_id: user_id.into(),
            username: username.into(),
            device_id,
            entry_id: entry.entry_id.clone(),
            node_id: entry.node_id.clone(),
            protocols: protocols.to_vec(),
            public_port: 0,
            target_address: target.ip().to_string(),
            target_port,
            state: "pending".into(),
            config_version: 1,
            created_at: now,
            updated_at: now,
            expires_at: None,
            error_message: None,
        };
        let expected = entry.clone();
        match &self.backend{
            Backend::Postgres(database)=>database.on_transaction(move|tx|{
                lock_catalog(tx)?;
                let current=load_entry(tx,&expected.entry_id)?.ok_or("入口不存在")?;
                let policy=load_policy(tx,&record.user_id)?;
                let rows=tx.query("SELECT entry_id,user_id,node_id,device_id,target_port,public_port
                    FROM port_forward_allocations WHERE state NOT IN ('released','expired')
                    AND (entry_id=$1 OR user_id=$2 OR (node_id=$3 AND device_id=$4 AND target_port=$5))",
                    &[&record.entry_id,&record.user_id,&record.node_id,&record.device_id,&i32::from(target_port)])
                    .map_err(|_|"读取活动端口转发失败")?;
                let mut used=Occupancy::default();
                for row in rows{
                    used.observe(&record,row.get(0),row.get(1),(row.get(2),row.get(3),row.get::<_,i32>(4) as u16),row.get::<_,i32>(5) as u16);
                }
                record.public_port=choose_port(&expected,&current,&policy,&record,used)?;
                let protocols=serde_json::to_string(&record.protocols).map_err(|_|"编码转发协议失败")?;
                tx.execute("INSERT INTO port_forward_allocations(forward_id,user_id,username,device_id,entry_id,node_id,
                    protocols,public_port,target_address,target_port,state,config_version,created_at,updated_at)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'pending',1,$11,$11)",
                    &[&record.forward_id,&record.user_id,&record.username,&record.device_id,&record.entry_id,
                    &record.node_id,&protocols,&i32::from(record.public_port),&record.target_address,&i32::from(record.target_port),&now])
                    .map_err(|_|"锁定转发端口失败")?;
                tx.execute("INSERT INTO port_forward_events(forward_id,event_type,created_at) VALUES($1,'created',$2)",
                    &[&record.forward_id,&now]).map_err(|_|"记录转发创建事件失败")?;
                Ok(record)
            }),
            #[cfg(test)]
            Backend::Memory(state)=>{
                let mut state=state.lock().map_err(|_|"端口转发内存锁损坏")?;
                let policy=state.policies.get(user_id).cloned().unwrap_or_default();
                let current=state.entries.get(&expected.entry_id).ok_or("入口不存在")?;
                let mut used=Occupancy::default();
                for a in state.allocations.values().filter(|a|is_live(&a.state)){
                    used.observe(&record,&a.entry_id,&a.user_id,(&a.node_id,a.device_id,a.target_port),a.public_port);
                }
                record.public_port=choose_port(&expected,current,&policy,&record,used)?;
                state.allocations.insert(record.forward_id.clone(),record.clone());
                Ok(record)
            }
        }
    }

    pub fn allocations(&self, user_id: Option<&str>) -> Result<Vec<AllocationRecord>, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let user_id = user_id.map(str::to_owned);
                database.on_thread(move |client| {
                    let rows = if let Some(user) = user_id.as_deref() {
                        client.query(ALLOCATION_SQL_USER, &[&user])
                    } else {
                        client.query(ALLOCATION_SQL, &[])
                    }
                    .map_err(|e| e.to_string())?;
                    rows.iter().map(allocation_from_row).collect()
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut v = state
                    .lock()
                    .map_err(|_| "端口转发内存锁损坏".to_string())?
                    .allocations
                    .values()
                    .filter(|a| user_id.is_none_or(|u| a.user_id == u))
                    .cloned()
                    .collect::<Vec<_>>();
                v.sort_by_key(|item| std::cmp::Reverse(item.created_at));
                Ok(v)
            }
        }
    }

    pub fn set_state(
        &self,
        forward_id: &str,
        requested: &str,
        error: Option<&str>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<(), String> {
        validate_state(requested)?;
        let state = if requested == "released" {
            "releasing"
        } else {
            requested
        }
        .to_owned();
        match &self.backend {
            Backend::Postgres(database) => {
                let forward_id = forward_id.to_owned();
                let error = error.map(str::to_owned);
                database.on_thread(move |client| {
                    let predicate = match state.as_str() {
                        "active" | "error" => "state IN ('pending','applying','active')",
                        "applying" => "state IN ('pending','applying','error')",
                        "pending" => "state = 'pending'",
                        "releasing" => "state NOT IN ('released','expired','releasing')",
                        "expired" => "state IN ('error','releasing')",
                        _ => "FALSE",
                    };
                    let n=client.execute(&format!("UPDATE port_forward_allocations SET state=$1,updated_at=$2,expires_at=$3,error_message=$4 WHERE forward_id=$5 AND {predicate}"),&[&state,&Utc::now(),&expires_at,&error,&forward_id]).map_err(|e|e.to_string())?;
                    if n > 0 {
                        return Ok(());
                    };
                    let current = client
                        .query_opt(
                            "SELECT state FROM port_forward_allocations WHERE forward_id=$1",
                            &[&forward_id],
                        )
                        .map_err(|e| e.to_string())?
                        .map(|r| r.get::<_, String>(0));
                    match current.as_deref() {
                        Some("releasing" | "released" | "expired") if state == "releasing" => {
                            Ok(())
                        }
                        Some(v) => Err(format!("端口转发状态不能从 {v} 转换为 {state}")),
                        None => Err("端口转发不存在".into()),
                    }
                })
            }
            #[cfg(test)]
            Backend::Memory(memory) => {
                let mut memory = memory
                    .lock()
                    .map_err(|_| "端口转发内存锁损坏".to_string())?;
                let a = memory
                    .allocations
                    .get_mut(forward_id)
                    .ok_or("端口转发不存在")?;
                if matches!(a.state.as_str(), "releasing" | "released" | "expired")
                    && state == "releasing"
                {
                    return Ok(());
                }
                if !transition_allowed(&a.state, &state) {
                    return Err(format!("端口转发状态不能从 {} 转换为 {state}", a.state));
                }
                a.state = state;
                a.updated_at = Utc::now();
                a.expires_at = expires_at;
                a.error_message = error.map(str::to_string);
                Ok(())
            }
        }
    }

    pub fn allocation(&self, id: &str) -> Result<Option<AllocationRecord>, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let id = id.to_owned();
                database.on_thread(move |client| {
                    client
                        .query_opt(
                            "SELECT * FROM port_forward_allocations WHERE forward_id=$1",
                            &[&id],
                        )
                        .map_err(|_| "读取端口转发失败")?
                        .as_ref()
                        .map(allocation_from_row)
                        .transpose()
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => Ok(state
                .lock()
                .map_err(|_| "端口转发内存锁损坏")?
                .allocations
                .get(id)
                .cloned()),
        }
    }

    /// The join also reads archived entries for historical allocation rows.
    pub fn history(
        &self,
        user_id: Option<&str>,
    ) -> Result<Vec<(AllocationRecord, String, Option<String>)>, String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let user = user_id.map(str::to_owned);
                database.on_thread(move|client|{
                    let rows=client.query("SELECT a.*,e.public_address,e.hostname FROM port_forward_allocations a
                        JOIN forward_entries e ON e.entry_id=a.entry_id WHERE ($1::text IS NULL OR a.user_id=$1)
                        ORDER BY a.created_at DESC,a.forward_id",&[&user]).map_err(|_|"读取转发历史失败")?;
                    rows.iter().map(|row|Ok((allocation_from_row(row)?,row.get("public_address"),row.get("hostname")))).collect()
                })
            }
            #[cfg(test)]
            Backend::Memory(_) => self
                .allocations(user_id)?
                .into_iter()
                .map(|a| {
                    let entry = self.entry(&a.entry_id)?.ok_or("转发入口不存在")?;
                    Ok((a, entry.public_address, entry.hostname))
                })
                .collect(),
        }
    }

    /// Validate the reporting node and exact configuration generation in SQL.
    /// A late success cannot revive a disconnected, released or replaced rule.
    pub fn reconcile(
        &self,
        node: &str,
        released: &[String],
        applied: &[AppliedPortForward],
        errors: &[PortForwardSyncError],
    ) -> Result<(), String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let node = node.to_owned();
                let released = released.to_vec();
                let applied = serde_json::to_string(applied).map_err(|_| "编码转发确认失败")?;
                let errors = serde_json::to_string(errors).map_err(|_| "编码转发错误失败")?;
                database.on_transaction(move|tx|{
                    if !released.is_empty(){
                        tx.execute("UPDATE port_forward_allocations SET state='released',updated_at=CURRENT_TIMESTAMP,expires_at=NULL
                            WHERE node_id=$1 AND forward_id=ANY($2) AND state='releasing'",&[&node,&released])
                            .map_err(|_|"确认转发释放失败")?;
                    }
                    if applied!="[]"{
                        tx.execute("UPDATE port_forward_allocations a SET state='active',updated_at=CURRENT_TIMESTAMP,
                            expires_at=NULL,error_message=NULL
                            FROM jsonb_to_recordset($2::text::jsonb) AS report(forward_id text,config_version bigint)
                            WHERE a.node_id=$1 AND a.forward_id=report.forward_id AND a.config_version=report.config_version
                              AND a.state IN ('pending','applying')",&[&node,&applied]).map_err(|_|"确认转发安装失败")?;
                    }
                    if errors!="[]"{
                        tx.execute("UPDATE port_forward_allocations a SET state='releasing',updated_at=CURRENT_TIMESTAMP,
                            expires_at=NULL,error_message=report.error
                            FROM jsonb_to_recordset($2::text::jsonb) AS report(forward_id text,config_version bigint,error text)
                            WHERE a.node_id=$1 AND a.forward_id=report.forward_id AND a.config_version=report.config_version
                              AND a.state IN ('pending','applying','active')",&[&node,&errors]).map_err(|_|"保存转发安装错误失败")?;
                    }
                    tx.execute("UPDATE port_forward_allocations SET state='releasing',updated_at=CURRENT_TIMESTAMP,
                        expires_at=NULL WHERE (state='error' AND expires_at<=CURRENT_TIMESTAMP)
                        OR (state IN ('pending','applying') AND updated_at < CURRENT_TIMESTAMP-INTERVAL '30 seconds')",&[])
                        .map_err(|_|"回收过期端口失败")?;
                    Ok(())
                })
            }
            #[cfg(test)]
            Backend::Memory(state) => {
                let mut state = state.lock().map_err(|_| "端口转发内存锁损坏")?;
                for a in state.allocations.values_mut() {
                    if a.node_id == node {
                        if a.state == "releasing" && released.contains(&a.forward_id) {
                            a.state = "released".into();
                        }
                        if matches!(a.state.as_str(), "pending" | "applying" | "active") {
                            if let Some(e) = errors.iter().find(|e| {
                                e.forward_id == a.forward_id && e.config_version == a.config_version
                            }) {
                                a.state = "releasing".into();
                                a.error_message = Some(e.error.clone());
                            } else if applied.iter().any(|e| {
                                e.forward_id == a.forward_id && e.config_version == a.config_version
                            }) {
                                a.state = "active".into();
                            }
                        }
                    }
                    if a.state == "error" && a.expires_at.is_some_and(|t| t <= Utc::now()) {
                        a.state = "releasing".into();
                    }
                }
                Ok(())
            }
        }
    }

    pub fn desired(&self, node: &str) -> Result<(Vec<NodePortForward>, Vec<String>), String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let node = node.to_owned();
                database.on_thread(move|client|{
                    let rows=client.query("SELECT a.forward_id,a.config_version,a.protocols,e.public_address,a.public_port,
                        a.target_address,a.target_port,a.state FROM port_forward_allocations a
                        JOIN forward_entries e ON e.entry_id=a.entry_id WHERE a.node_id=$1
                        AND a.state IN ('pending','applying','active','releasing') ORDER BY a.forward_id",&[&node])
                        .map_err(|_|"读取节点期望转发失败")?;
                    let mut desired=Vec::new();
                    let mut revoked=Vec::new();
                    for row in rows{
                        if row.get::<_,&str>(7)=="releasing"{revoked.push(row.get(0));continue;}
                        desired.push(NodePortForward{
                            forward_id:row.get(0),config_version:row.get::<_,i64>(1) as u64,
                            protocols:serde_json::from_str(row.get(2)).map_err(|_|"转发协议无效")?,
                            listen_address:row.get(3),listen_port:row.get::<_,i32>(4) as u16,
                            target_address:row.get(5),target_port:row.get::<_,i32>(6) as u16,
                        });
                    }
                    Ok((desired,revoked))
                })
            }
            #[cfg(test)]
            Backend::Memory(_) => {
                let mut desired = Vec::new();
                let mut revoked = Vec::new();
                for a in self
                    .allocations(None)?
                    .into_iter()
                    .filter(|a| a.node_id == node)
                {
                    if a.state == "releasing" {
                        revoked.push(a.forward_id);
                        continue;
                    }
                    if !matches!(a.state.as_str(), "pending" | "applying" | "active") {
                        continue;
                    }
                    let e = self.entry(&a.entry_id)?.ok_or("转发入口不存在")?;
                    desired.push(NodePortForward {
                        forward_id: a.forward_id,
                        config_version: a.config_version,
                        protocols: a.protocols,
                        listen_address: e.public_address,
                        listen_port: a.public_port,
                        target_address: a.target_address,
                        target_port: a.target_port,
                    });
                }
                Ok((desired, revoked))
            }
        }
    }

    pub fn disconnect_device(&self, id: Uuid) -> Result<(), String> {
        let expires = Utc::now() + Duration::seconds(GRACE_SECONDS);
        for a in self.allocations(None)?.into_iter().filter(|a| {
            a.device_id == id && matches!(a.state.as_str(), "pending" | "applying" | "active")
        }) {
            self.set_state(
                &a.forward_id,
                "error",
                Some("客户端已断开，等待重连恢复"),
                Some(expires),
            )?;
        }
        Ok(())
    }
    pub fn restore_device(&self, id: Uuid, ipv4: &str, ipv6: &str) -> Result<(), String> {
        let now = Utc::now();
        for a in self.allocations(None)?.into_iter().filter(|a| {
            a.device_id == id
                && a.state == "error"
                && a.expires_at.is_some_and(|t| t > now)
                && (a.target_address == ipv4 || a.target_address == ipv6)
        }) {
            self.set_state(&a.forward_id, "applying", None, None)?;
        }
        Ok(())
    }
    pub fn disable_node(&self, node_id: &str) -> Result<(), String> {
        for a in self
            .allocations(None)?
            .into_iter()
            .filter(|a| a.node_id == node_id && is_live(&a.state))
        {
            self.set_state(&a.forward_id, "released", Some("节点已停用"), None)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn confirm_release(&self, id: &str) -> Result<(), String> {
        match &self.backend {
            Backend::Postgres(database) => {
                let id = id.to_owned();
                database.on_thread(move |client| {
                    client.execute("UPDATE port_forward_allocations SET state='released',updated_at=$1,expires_at=NULL WHERE forward_id=$2 AND state='releasing'",&[&Utc::now(),&id]).map_err(|e|e.to_string())?;
                    Ok(())
                })
            }
            #[cfg(test)]
            Backend::Memory(s) => {
                let mut s = s.lock().map_err(|_| "端口转发内存锁损坏".to_string())?;
                if let Some(a) = s.allocations.get_mut(id) {
                    if a.state == "releasing" {
                        a.state = "released".into();
                        a.updated_at = Utc::now();
                    }
                }
                Ok(())
            }
        }
    }
}

const ALLOCATION_SQL: &str = "SELECT forward_id,user_id,username,device_id,entry_id,node_id,protocols,public_port,target_address,target_port,state,config_version,created_at,updated_at,expires_at,error_message FROM port_forward_allocations ORDER BY created_at DESC";
const ALLOCATION_SQL_USER: &str = "SELECT forward_id,user_id,username,device_id,entry_id,node_id,protocols,public_port,target_address,target_port,state,config_version,created_at,updated_at,expires_at,error_message FROM port_forward_allocations WHERE user_id=$1 ORDER BY created_at DESC";

pub(crate) fn allocation_from_row(row: &Row) -> Result<AllocationRecord, String> {
    Ok(AllocationRecord {
        forward_id: row.get(0),
        user_id: row.get(1),
        username: row.get(2),
        device_id: row.get(3),
        entry_id: row.get(4),
        node_id: row.get(5),
        protocols: serde_json::from_str(row.get::<_, String>(6).as_str())
            .map_err(|e| e.to_string())?,
        public_port: row.get::<_, i32>(7) as u16,
        target_address: row.get(8),
        target_port: row.get::<_, i32>(9) as u16,
        state: row.get(10),
        config_version: row.get::<_, i64>(11) as u64,
        created_at: row.get(12),
        updated_at: row.get(13),
        expires_at: row.get(14),
        error_message: row.get(15),
    })
}

const ENTRY_SQL:&str="SELECT e.entry_id,e.node_id,e.name,e.public_address,e.hostname,e.family,e.protocols,e.enabled,
    ARRAY(SELECT start_port FROM forward_entry_ranges r WHERE r.entry_id=e.entry_id ORDER BY start_port,end_port),
    ARRAY(SELECT end_port FROM forward_entry_ranges r WHERE r.entry_id=e.entry_id ORDER BY start_port,end_port),
    ARRAY(SELECT port FROM forward_entry_reserved_ports p WHERE p.entry_id=e.entry_id ORDER BY port)
    FROM forward_entries e";

fn entry_from_row(row: &Row) -> Result<EntryRecord, String> {
    let starts: Vec<i32> = row.get(8);
    let ends: Vec<i32> = row.get(9);
    Ok(EntryRecord {
        entry_id: row.get(0),
        node_id: row.get(1),
        name: row.get(2),
        public_address: row.get(3),
        hostname: row.get(4),
        family: row.get(5),
        protocols: serde_json::from_str(row.get(6)).map_err(|_| "入口协议格式错误")?,
        enabled: row.get(7),
        ranges: starts
            .into_iter()
            .zip(ends)
            .map(|(start, end)| PortRange {
                start: start as u16,
                end: end as u16,
            })
            .collect(),
        reserved_ports: row
            .get::<_, Vec<i32>>(10)
            .into_iter()
            .map(|p| p as u16)
            .collect(),
    })
}
pub(crate) fn load_entry<C: GenericClient>(
    client: &mut C,
    id: &str,
) -> Result<Option<EntryRecord>, String> {
    client
        .query_opt(
            &format!("{ENTRY_SQL} WHERE e.entry_id=$1 AND archived_at IS NULL"),
            &[&id],
        )
        .map_err(|_| "读取端口入口失败")?
        .as_ref()
        .map(entry_from_row)
        .transpose()
}
pub(crate) fn load_policy<C: GenericClient>(
    client: &mut C,
    user_id: &str,
) -> Result<PolicyRecord, String> {
    let Some(row)=client.query_opt("SELECT enabled,max_active_forwards,allowed_entry_ids,allowed_protocols,allowed_target_ports,allowed_families FROM user_forward_policies WHERE user_id=$1",&[&user_id]).map_err(|e|e.to_string())? else{return Ok(PolicyRecord::default())};
    policy_from_row(&row)
}
fn policy_from_row(row: &Row) -> Result<PolicyRecord, String> {
    Ok(PolicyRecord {
        enabled: row.get(0),
        max_active_forwards: row.get::<_, i32>(1) as u32,
        allowed_entry_ids: serde_json::from_str(row.get::<_, String>(2).as_str())
            .map_err(|e| e.to_string())?,
        allowed_protocols: serde_json::from_str(row.get::<_, String>(3).as_str())
            .map_err(|e| e.to_string())?,
        allowed_target_ports: row
            .get::<_, Option<String>>(4)
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| e.to_string())?,
        allowed_families: serde_json::from_str(row.get::<_, String>(5).as_str())
            .map_err(|e| e.to_string())?,
    })
}
fn allowed(policy: &PolicyRecord, family: &str, a: &AllocationRecord) -> bool {
    policy.enabled
        && policy.allowed_entry_ids.contains(&a.entry_id)
        && policy.allowed_families.iter().any(|f| f == family)
        && protocols_supported(&a.protocols, &policy.allowed_protocols)
        && policy
            .allowed_target_ports
            .as_ref()
            .is_none_or(|p| p.contains(&a.target_port))
}

fn revoked_by_policy(
    policy: &PolicyRecord,
    entries: &HashMap<String, String>,
    allocations: Vec<AllocationRecord>,
) -> Vec<String> {
    let mut remaining = policy.max_active_forwards;
    allocations
        .into_iter()
        .filter_map(|a| {
            if remaining > 0
                && entries
                    .get(&a.entry_id)
                    .is_some_and(|f| allowed(policy, f, &a))
            {
                remaining -= 1;
                None
            } else {
                Some(a.forward_id)
            }
        })
        .collect()
}

#[derive(Default)]
struct Occupancy {
    user_count: u32,
    duplicate: bool,
    ports: HashSet<u16>,
}
impl Occupancy {
    fn observe(
        &mut self,
        requested: &AllocationRecord,
        entry: &str,
        user: &str,
        (node, device, target): (&str, Uuid, u16),
        port: u16,
    ) {
        if user == requested.user_id {
            self.user_count += 1;
        }
        if entry == requested.entry_id {
            self.ports.insert(port);
        }
        self.duplicate |= requested.node_id == node
            && requested.device_id == device
            && requested.target_port == target;
    }
}

fn choose_port(
    expected: &EntryRecord,
    current: &EntryRecord,
    policy: &PolicyRecord,
    requested: &AllocationRecord,
    mut used: Occupancy,
) -> Result<u16, String> {
    if !current.enabled
        || current.node_id != expected.node_id
        || current.public_address != expected.public_address
        || current.family != expected.family
        || !protocols_supported(&requested.protocols, &current.protocols)
        || requested.target_port == 0
    {
        return Err("入口配置已变更，请刷新后重试".into());
    }
    if !allowed(policy, &current.family, requested) {
        return Err("端口转发请求未获授权".into());
    }
    if used.user_count >= policy.max_active_forwards {
        return Err("已达到端口转发最大并发数（含保留和释放中租约）".into());
    }
    if used.duplicate {
        return Err("该节点已经存在转发到此设备目标端口的规则".into());
    }
    used.ports.extend(current.reserved_ports.iter().copied());
    let candidates = current.ranges.iter().flat_map(|r| r.start..=r.end);
    let size = candidates.clone().count();
    if size == 0 {
        return Err("入口端口池已耗尽".into());
    }
    let start = (Uuid::new_v4().as_u128() % size as u128) as usize;
    candidates
        .clone()
        .skip(start)
        .chain(candidates.take(start))
        .find(|p| !used.ports.contains(p))
        .ok_or_else(|| "入口端口池已耗尽".into())
}

pub(crate) fn validate_policy(policy: &PolicyRecord) -> Result<(), String> {
    if policy.max_active_forwards > 1024 {
        return Err("最大并发转发数不能超过 1024".into());
    }
    if policy.enabled && (policy.allowed_protocols.is_empty() || policy.allowed_families.is_empty())
    {
        return Err("至少需要允许一个协议和地址族".into());
    }
    if policy
        .allowed_families
        .iter()
        .any(|f| !matches!(f.as_str(), "ipv4" | "ipv6"))
    {
        return Err("地址族只能是 ipv4 或 ipv6".into());
    }
    if !policy.allowed_protocols.is_empty() {
        validate_protocols(&policy.allowed_protocols)?;
    }
    if policy
        .allowed_entry_ids
        .iter()
        .collect::<HashSet<_>>()
        .len()
        != policy.allowed_entry_ids.len()
        || policy.allowed_families.iter().collect::<HashSet<_>>().len()
            != policy.allowed_families.len()
    {
        return Err("授权入口或地址族重复".into());
    }
    if policy
        .allowed_target_ports
        .as_ref()
        .is_some_and(|p| p.contains(&0))
    {
        return Err("目标端口必须在 1 到 65535 之间".into());
    }
    Ok(())
}
fn protocols_supported(
    requested: &[PortForwardProtocol],
    supported: &[PortForwardProtocol],
) -> bool {
    !requested.is_empty() && requested.iter().all(|p| supported.contains(p))
}
fn port_in_entry(entry: &EntryRecord, port: u16) -> bool {
    entry
        .ranges
        .iter()
        .any(|r| r.start <= port && port <= r.end)
        && !entry.reserved_ports.contains(&port)
}
/// Different public IPs may share numbers. One physical socket cannot
/// represent two leases even if it was entered under two catalog IDs.
fn check_listener_overlap(entry: &EntryRecord, other: &EntryRecord) -> Result<(), String> {
    if !entry.enabled
        || !other.enabled
        || entry.entry_id == other.entry_id
        || entry.node_id != other.node_id
        || !entry.protocols.iter().any(|p| other.protocols.contains(p))
        || entry.public_address.parse::<std::net::IpAddr>().ok()
            != other.public_address.parse::<std::net::IpAddr>().ok()
    {
        return Ok(());
    }
    let mut left = entry.ranges.clone();
    let mut right = other.ranges.clone();
    left.sort_by_key(|r| r.start);
    right.sort_by_key(|r| r.start);
    let blocked: HashSet<_> = entry
        .reserved_ports
        .iter()
        .chain(&other.reserved_ports)
        .copied()
        .collect();
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        let a = &left[i];
        let b = &right[j];
        let shared = a.start.max(b.start)..=a.end.min(b.end);
        if let Some(port) = shared.into_iter().find(|p| !blocked.contains(p)) {
            return Err(format!(
                "同一节点的入口 {} 已占用该公网地址上相同协议的端口 {port}",
                other.entry_id
            ));
        }
        if a.end < b.end {
            i += 1
        } else {
            j += 1
        }
    }
    Ok(())
}

pub(crate) fn validate_entry(entry: &EntryRecord) -> Result<(), String> {
    if entry.entry_id.trim().is_empty()
        || matches!(entry.entry_id.as_str(), "." | "..")
        || entry.entry_id.len() > 128
        || entry
            .entry_id
            .bytes()
            .any(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'-' | b'.'))
        || entry.name.trim().is_empty()
        || entry.name.len() > 128
        || entry.name.chars().any(char::is_control)
        || entry.hostname.as_deref().is_some_and(|v| {
            v.len() > 253
                || !v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        })
        || entry.node_id.trim().is_empty()
        || entry.public_address.trim().is_empty()
    {
        return Err("入口 ID、节点和公网地址不能为空".into());
    }
    if !matches!(entry.family.as_str(), "ipv4" | "ipv6") {
        return Err("入口地址族必须是 ipv4 或 ipv6".into());
    }
    if entry.ranges.is_empty() {
        return Err("入口至少需要一个端口范围".into());
    }
    let mut ranges = entry.ranges.clone();
    ranges.sort_by_key(|r| r.start);
    for r in &ranges {
        if r.start == 0 || r.start > r.end {
            return Err("入口端口范围无效".into());
        }
    }
    for pair in ranges.windows(2) {
        if pair[1].start <= pair[0].end {
            return Err("入口端口范围存在重叠".into());
        }
    }
    let mut reserved = HashSet::new();
    for port in &entry.reserved_ports {
        if !ranges.iter().any(|r| r.start <= *port && *port <= r.end) {
            return Err(format!("保留端口 {port} 不在入口端口范围内"));
        }
        if !reserved.insert(*port) {
            return Err(format!("保留端口 {port} 重复"));
        }
    }
    validate_protocols(&entry.protocols)
}
pub(crate) fn validate_protocols(protocols: &[PortForwardProtocol]) -> Result<(), String> {
    if protocols.is_empty()
        || protocols.len() > 2
        || (protocols.len() == 2 && protocols[0] == protocols[1])
    {
        return Err("必须选择 TCP、UDP 或 TCP+UDP".into());
    }
    Ok(())
}

pub(crate) fn validate_state(state: &str) -> Result<(), String> {
    if matches!(
        state,
        "pending" | "applying" | "active" | "error" | "released" | "releasing" | "expired"
    ) {
        Ok(())
    } else {
        Err(format!("端口转发状态无效：{state}"))
    }
}
fn is_live(state: &str) -> bool {
    matches!(
        state,
        "pending" | "applying" | "active" | "error" | "releasing"
    )
}

#[cfg(test)]
fn transition_allowed(from: &str, to: &str) -> bool {
    match to {
        "active" | "error" => matches!(from, "pending" | "applying" | "active"),
        "applying" => matches!(from, "pending" | "applying" | "error"),
        "pending" => from == "pending",
        "releasing" => !matches!(from, "released" | "expired" | "releasing"),
        "expired" => matches!(from, "error" | "releasing"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> EntryRecord {
        EntryRecord {
            entry_id: id.into(),
            node_id: "node-a".into(),
            name: id.into(),
            public_address: if id == "entry-b" {
                "203.0.113.11"
            } else {
                "203.0.113.10"
            }
            .into(),
            hostname: None,
            family: "ipv4".into(),
            protocols: vec![PortForwardProtocol::Tcp, PortForwardProtocol::Udp],
            ranges: vec![PortRange {
                start: 20000,
                end: 20000,
            }],
            reserved_ports: vec![],
            enabled: true,
        }
    }

    #[test]
    fn one_node_cannot_duplicate_device_target_port_across_entries() {
        let store = PortForwardStore::memory().unwrap();
        store.save_entry(&entry("entry-a")).unwrap();
        store.save_entry(&entry("entry-b")).unwrap();
        store
            .save_policy(
                "user-a",
                &PolicyRecord {
                    enabled: true,
                    max_active_forwards: 5,
                    allowed_entry_ids: vec!["entry-a".into(), "entry-b".into()],
                    allowed_protocols: vec![PortForwardProtocol::Tcp, PortForwardProtocol::Udp],
                    allowed_target_ports: None,
                    allowed_families: vec!["ipv4".into()],
                },
            )
            .unwrap();
        let device = Uuid::new_v4();
        store
            .allocate(
                "user-a",
                "alice",
                device,
                &entry("entry-a"),
                &[PortForwardProtocol::Tcp],
                "10.88.0.20:22".parse().unwrap(),
            )
            .unwrap();
        let error = store
            .allocate(
                "user-a",
                "alice",
                device,
                &entry("entry-b"),
                &[PortForwardProtocol::Udp],
                "10.88.0.20:22".parse().unwrap(),
            )
            .unwrap_err();
        assert!(error.contains("已经存在"));
    }
}
