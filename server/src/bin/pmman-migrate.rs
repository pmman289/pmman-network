//! One-shot migration from the pre-PostgreSQL JSON/SQLite stores.
//!
//! This binary is built only with `--features legacy-migration`. The running
//! master has no rusqlite dependency and never opens the legacy database.

#[allow(dead_code)]
#[path = "../db.rs"]
mod db;
#[allow(dead_code)]
#[path = "../port_forward.rs"]
mod port_forward;

#[path = "../account_record.rs"]
mod account_record;
use chrono::{DateTime, Utc};
use port_forward::{
    allocation_from_row, load_entry, load_policy, validate_entry, validate_policy,
    validate_protocols, validate_state, AllocationRecord, EntryRecord, PolicyRecord, PortRange,
};
use rusqlite::{Connection, OpenFlags};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn read_document(path: &PathBuf) -> Result<Option<String>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取 {} 失败：{error}", path.display())),
    };
    if path.file_name().is_some_and(|v| v == "user-registry.json") {
        let users = serde_json::from_slice(&bytes).map_err(|_| "旧账户记录格式错误")?;
        account_record::validate_accounts(&users)?;
    }
    let mut incoming: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("{} 格式错误：{error}", path.display()))?;
    if !incoming.is_object() {
        return Err("旧数据文档必须是对象".into());
    }
    if path.file_name().is_some_and(|v| v == "node-registry.json") {
        protect_node_credentials(&mut incoming)?;
    }
    serde_json::to_string(&incoming)
        .map(Some)
        .map_err(|error| format!("{} 编码失败：{error}", path.display()))
}

fn protect_node_credentials(nodes: &mut Value) -> Result<(), String> {
    for (id, node) in nodes.as_object_mut().ok_or("旧节点记录必须是对象")? {
        if node.get("node_id").and_then(Value::as_str) != Some(id.as_str()) {
            return Err("旧节点 ID 与记录索引不一致".into());
        }
        let token = node
            .get("node_token")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or("旧节点记录缺少绑定凭据")?;
        if !db::hashed_node_token(token) {
            node["node_token"] = Value::String(db::node_token_hash(token));
        }
    }
    Ok(())
}

fn put_document_tx(
    tx: &mut postgres::Transaction<'_>,
    key: &str,
    payload: &str,
) -> Result<(), String> {
    let incoming: Value = serde_json::from_str(payload)
        .map_err(|error| format!("迁移文档 {key} 格式错误：{error}"))?;
    if let Some(row) = tx
        .query_opt(
            "SELECT payload FROM pmman_documents WHERE document_key=$1",
            &[&key],
        )
        .map_err(|error| format!("读取 PostgreSQL 文档 {key} 失败：{error}"))?
    {
        let existing: String = row.get(0);
        let mut current: Value = serde_json::from_str(&existing)
            .map_err(|error| format!("PostgreSQL 文档 {key} 格式错误：{error}"))?;
        if key == "nodes" {
            protect_node_credentials(&mut current)?;
        }
        if current != incoming {
            return Err(format!("PostgreSQL 文档 {key} 已存在且内容不同，拒绝覆盖"));
        }
        return Ok(());
    }
    tx.execute(
        "INSERT INTO pmman_documents(document_key,payload,revision,updated_at)
         VALUES($1,$2,1,CURRENT_TIMESTAMP)",
        &[&key, &payload],
    )
    .map_err(|error| format!("写入 PostgreSQL 文档 {key} 失败：{error}"))?;
    Ok(())
}

fn parse_time(value: String) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(&value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|error| format!("时间格式错误：{error}"))
}

fn sqlite_message(error: String) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        error,
    )))
}

fn parse_json_column<T: DeserializeOwned>(value: String, column: &str) -> rusqlite::Result<T> {
    serde_json::from_str(&value)
        .map_err(|error| sqlite_message(format!("旧端口转发字段 {column} 格式错误：{error}")))
}

type LegacyEvent = (Option<String>, String, Option<String>, DateTime<Utc>);
#[derive(Default)]
struct LegacyPortForwardData {
    entries: Vec<EntryRecord>,
    policies: Vec<(String, PolicyRecord)>,
    allocations: Vec<AllocationRecord>,
    events: Vec<LegacyEvent>,
}

fn read_port_forwards(path: &PathBuf) -> Result<LegacyPortForwardData, String> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LegacyPortForwardData::default())
        }
        _ => return Err("旧端口数据库路径不可读取".into()),
    }
    let sqlite = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("打开旧端口数据库失败：{error}"))?;
    sqlite
        .execute_batch("BEGIN")
        .map_err(|_| "读取旧数据库快照失败")?;
    let has_table = |name: &str| -> Result<bool, String> {
        sqlite
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [name],
                |row| row.get::<_, i64>(0),
            )
            .map(|value| value != 0)
            .map_err(|error| error.to_string())
    };
    if !has_table("forward_entries")? {
        if has_table("user_forward_policies")?
            || has_table("port_forward_allocations")?
            || has_table("port_forward_events")?
        {
            return Err("旧端口数据库缺少入口表，拒绝部分导入".into());
        }
        return Ok(LegacyPortForwardData::default());
    }

    let mut entries = sqlite.prepare("SELECT entry_id,node_id,name,public_address,hostname,family,protocols,enabled FROM forward_entries ORDER BY entry_id").map_err(|e|e.to_string())?;
    let rows = entries.query_map([], |row| {
        let id: String = row.get(0)?;
        let ranges = sqlite.prepare("SELECT start_port,end_port FROM forward_entry_ranges WHERE entry_id=?1 ORDER BY start_port").and_then(|mut s| s.query_map([&id], |r| Ok(PortRange { start: r.get::<_,u16>(0)?, end: r.get::<_,u16>(1)? })).and_then(|it| it.collect::<Result<Vec<_>,_>>()))?;
        let reserved_ports = sqlite.prepare("SELECT port FROM forward_entry_reserved_ports WHERE entry_id=?1 ORDER BY port").and_then(|mut s| s.query_map([&id], |r| r.get::<_,u16>(0)).and_then(|it| it.collect::<Result<Vec<_>,_>>()))?;
        Ok(EntryRecord { entry_id:id, node_id:row.get(1)?, name:row.get(2)?, public_address:row.get(3)?, hostname:row.get(4)?, family:row.get(5)?, protocols:serde_json::from_str(&row.get::<_,String>(6)?).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?, ranges, reserved_ports, enabled:row.get(7)? })
    }).map_err(|e|e.to_string())?;
    let entries = rows
        .map(|row| row.map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;

    let mut policies = Vec::new();
    if has_table("user_forward_policies")? {
        let mut policy_statement = sqlite.prepare("SELECT user_id,enabled,max_active_forwards,allowed_entry_ids,allowed_protocols,allowed_target_ports,allowed_families FROM user_forward_policies").map_err(|e|e.to_string())?;
        let rows = policy_statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    PolicyRecord {
                        enabled: row.get(1)?,
                        max_active_forwards: row.get::<_, u32>(2)?,
                        allowed_entry_ids: parse_json_column(
                            row.get::<_, String>(3)?,
                            "allowed_entry_ids",
                        )?,
                        allowed_protocols: parse_json_column(
                            row.get::<_, String>(4)?,
                            "allowed_protocols",
                        )?,
                        allowed_target_ports: row
                            .get::<_, Option<String>>(5)?
                            .map(|value| parse_json_column(value, "allowed_target_ports"))
                            .transpose()?,
                        allowed_families: parse_json_column(
                            row.get::<_, String>(6)?,
                            "allowed_families",
                        )?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        policies = rows
            .map(|row| row.map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
    }

    let mut allocations = Vec::new();
    if has_table("port_forward_allocations")? {
        let mut allocation_statement = sqlite.prepare("SELECT forward_id,user_id,username,device_id,entry_id,node_id,protocols,public_port,target_address,target_port,state,config_version,created_at,updated_at,expires_at,error_message FROM port_forward_allocations").map_err(|e|e.to_string())?;
        let rows = allocation_statement
            .query_map([], |row| {
                Ok(AllocationRecord {
                    forward_id: row.get(0)?,
                    user_id: row.get(1)?,
                    username: row.get(2)?,
                    device_id: Uuid::parse_str(&row.get::<_, String>(3)?)
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    entry_id: row.get(4)?,
                    node_id: row.get(5)?,
                    protocols: serde_json::from_str(&row.get::<_, String>(6)?)
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    public_port: row.get(7)?,
                    target_address: row.get(8)?,
                    target_port: row.get(9)?,
                    state: row.get(10)?,
                    config_version: row.get(11)?,
                    created_at: parse_time(row.get(12)?).map_err(sqlite_message)?,
                    updated_at: parse_time(row.get(13)?).map_err(sqlite_message)?,
                    expires_at: row
                        .get::<_, Option<String>>(14)?
                        .map(parse_time)
                        .transpose()
                        .map_err(sqlite_message)?,
                    error_message: row.get(15)?,
                })
            })
            .map_err(|e| e.to_string())?;
        allocations = rows
            .map(|row| row.map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
    }
    let mut events = Vec::new();
    if has_table("port_forward_events")? {
        let mut event_statement = sqlite
            .prepare("SELECT forward_id,event_type,detail,created_at FROM port_forward_events ORDER BY event_id")
            .map_err(|e| e.to_string())?;
        let rows = event_statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    parse_time(row.get::<_, String>(3)?).map_err(sqlite_message)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        events = rows
            .map(|row| row.map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(LegacyPortForwardData {
        entries,
        policies,
        allocations,
        events,
    })
}

fn import_legacy_transaction(
    tx: &mut postgres::Transaction<'_>,
    entries: &[EntryRecord],
    policies: &[(String, PolicyRecord)],
    allocations: &[AllocationRecord],
    events: &[LegacyEvent],
) -> Result<(), String> {
    for entry in entries {
        validate_entry(entry)?;
        if let Some(existing) = load_entry(tx, &entry.entry_id)? {
            let mut incoming = entry.clone();
            incoming.ranges.sort_by_key(|r| r.start);
            incoming.reserved_ports.sort_unstable();
            if existing != incoming {
                return Err("已有端口入口与迁移源不一致，拒绝覆盖".into());
            }
            continue;
        }
        let protocols = serde_json::to_string(&entry.protocols).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO forward_entries(entry_id,node_id,name,public_address,hostname,family,protocols,enabled,updated_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,CURRENT_TIMESTAMP)",
            &[
                &entry.entry_id,
                &entry.node_id,
                &entry.name,
                &entry.public_address,
                &entry.hostname,
                &entry.family,
                &protocols,
                &entry.enabled,
            ],
        )
        .map_err(|e| format!("导入端口入口失败：{e}"))?;
        for range in &entry.ranges {
            tx.execute(
                "INSERT INTO forward_entry_ranges(entry_id,start_port,end_port) VALUES($1,$2,$3)",
                &[&entry.entry_id, &(range.start as i32), &(range.end as i32)],
            )
            .map_err(|e| format!("导入端口范围失败：{e}"))?;
        }
        for port in &entry.reserved_ports {
            tx.execute(
                "INSERT INTO forward_entry_reserved_ports(entry_id,port) VALUES($1,$2)",
                &[&entry.entry_id, &(*port as i32)],
            )
            .map_err(|e| format!("导入保留端口失败：{e}"))?;
        }
    }

    for (user_id, policy) in policies {
        validate_policy(policy)?;
        if tx
            .query_opt(
                "SELECT 1 FROM user_forward_policies WHERE user_id=$1",
                &[user_id],
            )
            .map_err(|_| "读取已有端口策略失败")?
            .is_some()
        {
            if &load_policy(tx, user_id)? != policy {
                return Err("已有端口策略与迁移源不一致，拒绝覆盖".into());
            }
            continue;
        }
        let entries_json = serde_json::to_string(&policy.allowed_entry_ids)
            .map_err(|e| format!("编码允许入口失败：{e}"))?;
        let protocols = serde_json::to_string(&policy.allowed_protocols)
            .map_err(|e| format!("编码允许协议失败：{e}"))?;
        let ports = policy
            .allowed_target_ports
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| format!("编码允许目标端口失败：{e}"))?;
        let families = serde_json::to_string(&policy.allowed_families)
            .map_err(|e| format!("编码允许地址族失败：{e}"))?;
        tx.execute(
            "INSERT INTO user_forward_policies(user_id,enabled,max_active_forwards,allowed_entry_ids,allowed_protocols,allowed_target_ports,allowed_families,updated_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,CURRENT_TIMESTAMP)",
            &[
                user_id,
                &policy.enabled,
                &(policy.max_active_forwards as i32),
                &entries_json,
                &protocols,
                &ports,
                &families,
            ],
        )
        .map_err(|e| format!("导入端口转发策略失败：{e}"))?;
    }

    for record in allocations {
        validate_state(&record.state)?;
        if record.config_version == 0 || i64::try_from(record.config_version).is_err() {
            return Err("旧端口转发版本越界".into());
        }
        if let Some(row) = tx
            .query_opt(
                "SELECT * FROM port_forward_allocations WHERE forward_id=$1",
                &[&record.forward_id],
            )
            .map_err(|_| "读取已有端口租约失败")?
        {
            let existing = allocation_from_row(&row)?;
            let mut incoming = record.clone();
            for time in [&mut incoming.created_at, &mut incoming.updated_at]
                .into_iter()
                .chain(incoming.expires_at.iter_mut())
            {
                *time = DateTime::from_timestamp_micros(time.timestamp_micros())
                    .ok_or("租约时间无效")?;
            }
            if incoming != existing {
                return Err("已有端口租约与迁移源不一致，拒绝覆盖".into());
            }
            continue;
        }
        validate_protocols(&record.protocols)?;
        if record.public_port == 0 || record.target_port == 0 {
            return Err("导入端口转发记录包含无效端口".into());
        }
        let protocols = serde_json::to_string(&record.protocols).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO port_forward_allocations(forward_id,user_id,username,device_id,entry_id,node_id,protocols,public_port,target_address,target_port,state,config_version,created_at,updated_at,expires_at,error_message)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)",
            &[
                &record.forward_id,
                &record.user_id,
                &record.username,
                &record.device_id,
                &record.entry_id,
                &record.node_id,
                &protocols,
                &(record.public_port as i32),
                &record.target_address,
                &(record.target_port as i32),
                &record.state,
                &(record.config_version as i64),
                &record.created_at,
                &record.updated_at,
                &record.expires_at,
                &record.error_message,
            ],
        )
        .map_err(|e| format!("导入端口租约失败：{e}"))?;
    }

    // Multiple legacy event rows can legitimately share an identical payload
    // and timestamp. Preserve their multiplicity without duplicating a replay.
    let mut occurrences = std::collections::HashMap::new();
    for (forward_id, event_type, detail, created_at) in events {
        let count = occurrences
            .entry((
                forward_id,
                event_type,
                detail,
                created_at.timestamp_micros(),
            ))
            .or_insert(0i64);
        *count += 1;
        tx.execute(
            "INSERT INTO port_forward_events(forward_id,event_type,detail,created_at)
             SELECT $1,$2,$3,$4
             WHERE (
                 SELECT COUNT(*) FROM port_forward_events
                 WHERE forward_id IS NOT DISTINCT FROM $1
                   AND event_type=$2 AND detail IS NOT DISTINCT FROM $3 AND created_at=$4
             ) < $5",
            &[forward_id, event_type, detail, created_at, &*count],
        )
        .map_err(|e| format!("导入端口事件失败：{e}"))?;
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (database_url,root)=match args.as_slice(){
        [root] => (env::var("PMMAN_DATABASE_URL").map_err(|_|"未配置 PMMAN_DATABASE_URL")?,PathBuf::from(root)),
        [url,root] => (url.clone(),PathBuf::from(root)),
        _ => return Err("用法：pmman-migrate [postgres-url] <legacy-root>，建议通过 PMMAN_DATABASE_URL 指定数据库".into()),
    };
    migrate(&database_url, &root)?;
    println!("legacy_migration=passed");
    Ok(())
}

fn migrate(database_url: &str, root: &Path) -> Result<(), String> {
    if !root.is_dir() {
        return Err(format!("旧数据目录不存在：{}", root.display()));
    }
    let documents = [
        ("users", read_document(&root.join("user-registry.json"))?),
        ("nodes", read_document(&root.join("node-registry.json"))?),
        (
            "devices",
            read_document(&root.join("device-registry.json"))?,
        ),
        (
            "network_settings",
            read_document(&root.join("network-settings.json"))?,
        ),
    ];
    let legacy = read_port_forwards(&root.join("port-forward.db"))?;
    let database = db::PgStore::connect(database_url)?;
    database.on_transaction(move|tx| {
        tx.batch_execute("SELECT pg_advisory_xact_lock(hashtextextended('pmman-legacy-import',0));
            LOCK TABLE pmman_documents,forward_entries,forward_entry_ranges,forward_entry_reserved_ports,
              user_forward_policies,port_forward_allocations,port_forward_events IN SHARE ROW EXCLUSIVE MODE")
            .map_err(|_|"锁定迁移目标失败")?;
        for (key, payload) in &documents {
            if let Some(payload) = payload {
                put_document_tx(tx, key, payload)?;
            }
        }
        import_legacy_transaction(
            tx,
            &legacy.entries,
            &legacy.policies,
            &legacy.allocations,
            &legacy.events,
        )?;
        tx.execute(
            "INSERT INTO pmman_audit_events(event_type,detail)
             VALUES ('legacy-import.completed','JSON and legacy port-forward data imported')",
            &[],
        )
        .map_err(|error| format!("写入迁移审计事件失败：{error}"))?;
        Ok(())
    })
}

#[cfg(test)]
#[path = "../test_database.rs"]
mod test_database;

#[cfg(test)]
mod migration_tests {
    use super::*;
    use serde_json::json;
    use test_database::TestDatabase;

    #[test]
    fn invalid_registry_is_rejected_before_opening_a_database() {
        let dir = env::temp_dir().join(format!("pmman-account-import-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("user-registry.json");
        let admin = json!({"user_id":"admin","username":"admin","role":"admin","enabled":true,
            "password_hash":"f".repeat(64),"allow_ipv4_global":true,"allow_ipv6_global":true,
            "allow_ipv4_split":true,"allow_ipv6_split":true,"created_at":"2026-10-01T00:00:00Z"});
        let mut disabled = admin.clone();
        disabled["enabled"] = json!(false);
        let mut alias = admin.clone();
        alias["username"] = json!("duplicate");
        for invalid in [
            json!({}),
            json!({"other":admin}),
            json!({"admin":disabled}),
            json!({"admin":admin,"duplicate":alias}),
        ] {
            fs::write(&path, invalid.to_string()).unwrap();
            assert!(read_document(&path).is_err());
        }
        fs::write(&path, json!({"admin":admin}).to_string()).unwrap();
        assert!(read_document(&path).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "dedicated PostgreSQL"]
    fn legacy_sqlite_is_read_only_and_repeated_imports_are_consistent() {
        let db = TestDatabase::new();
        let dir = env::temp_dir().join(format!("pmman-legacy-import-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let token = Uuid::new_v4().to_string();
        let nodes = json!({"node":{"node_id":"node","node_token":token}});
        fs::write(dir.join("node-registry.json"), nodes.to_string()).unwrap();
        let source = dir.join("port-forward.db");
        {
            let sqlite = Connection::open(&source).unwrap();
            sqlite.execute_batch(r#"
                CREATE TABLE forward_entries(entry_id TEXT,node_id TEXT,name TEXT,public_address TEXT,hostname TEXT,
                    family TEXT,protocols TEXT,enabled INTEGER);
                INSERT INTO forward_entries VALUES('entry','node','sample','203.0.113.10',NULL,'ipv4','["tcp"]',1);
                CREATE TABLE forward_entry_ranges(entry_id TEXT,start_port INTEGER,end_port INTEGER);
                INSERT INTO forward_entry_ranges VALUES('entry',22000,22002);
                CREATE TABLE forward_entry_reserved_ports(entry_id TEXT,port INTEGER);
                INSERT INTO forward_entry_reserved_ports VALUES('entry',22000);
                CREATE TABLE user_forward_policies(user_id TEXT,enabled INTEGER,max_active_forwards INTEGER,
                    allowed_entry_ids TEXT,allowed_protocols TEXT,allowed_target_ports TEXT,allowed_families TEXT);
                INSERT INTO user_forward_policies VALUES('user',1,2,'["entry"]','["tcp"]','[443]','["ipv4"]');
                CREATE TABLE port_forward_allocations(forward_id TEXT,user_id TEXT,username TEXT,device_id TEXT,
                    entry_id TEXT,node_id TEXT,protocols TEXT,public_port INTEGER,target_address TEXT,target_port INTEGER,
                    state TEXT,config_version INTEGER,created_at TEXT,updated_at TEXT,expires_at TEXT,error_message TEXT);
                INSERT INTO port_forward_allocations VALUES('allocation','user','user','11111111-1111-4111-8111-111111111111',
                    'entry','node','["tcp"]',22001,'10.88.0.8',443,'released',2,
                    '2026-10-10T10:00:00.123456789Z','2026-10-10T11:00:00Z',NULL,NULL);
                CREATE TABLE port_forward_events(event_id INTEGER PRIMARY KEY,forward_id TEXT,event_type TEXT,detail TEXT,created_at TEXT);
                INSERT INTO port_forward_events VALUES(1,'allocation','reconcile',NULL,'2026-10-10T11:00:00Z');
                INSERT INTO port_forward_events VALUES(2,'allocation','reconcile',NULL,'2026-10-10T11:00:00Z');
            "#).unwrap();
        }
        let original = fs::read(&source).unwrap();
        migrate(&db.url, &dir).unwrap();
        migrate(&db.url, &dir).unwrap();
        let mut client = db.client();
        let record: String = client
            .query_one(
                "SELECT payload FROM pmman_documents WHERE document_key='nodes'",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(!record.contains(&token));
        assert!(record.contains("sha256:"));
        assert_eq!(
            client
                .query_one("SELECT count(*) FROM port_forward_events", &[])
                .unwrap()
                .get::<_, i64>(0),
            2
        );
        assert_eq!(
            client
                .query_one("SELECT count(*) FROM port_forward_allocations", &[])
                .unwrap()
                .get::<_, i64>(0),
            1
        );
        // A late conflict must roll back all earlier writes in this attempt.
        let user = json!({"admin":{"user_id":"admin","username":"admin","role":"admin","enabled":true,
            "password_hash":"f".repeat(64),"allow_ipv4_global":true,"allow_ipv6_global":true,
            "allow_ipv4_split":true,"allow_ipv6_split":true,"created_at":"2026-10-01T00:00:00Z"}});
        fs::write(dir.join("user-registry.json"), user.to_string()).unwrap();
        client
            .batch_execute("UPDATE port_forward_allocations SET target_port=444")
            .unwrap();
        assert!(migrate(&db.url, &dir).is_err());
        assert!(client
            .query_opt(
                "SELECT 1 FROM pmman_documents WHERE document_key='users'",
                &[]
            )
            .unwrap()
            .is_none());
        client
            .batch_execute(
                "UPDATE port_forward_allocations SET target_port=443;
            UPDATE user_forward_policies SET max_active_forwards=1",
            )
            .unwrap();
        assert!(migrate(&db.url, &dir).is_err());
        client
            .batch_execute(
                "UPDATE user_forward_policies SET max_active_forwards=2;
            UPDATE forward_entries SET name='changed'",
            )
            .unwrap();
        assert!(migrate(&db.url, &dir).is_err());
        assert_eq!(
            client
                .query_one("SELECT name FROM forward_entries", &[])
                .unwrap()
                .get::<_, String>(0),
            "changed"
        );
        assert!(fs::read(&source).unwrap() == original);
        fs::remove_dir_all(dir).unwrap();
    }
}
