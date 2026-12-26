//! Single-master PostgreSQL storage. All tables are upgraded under one
//! transaction-scoped advisory lock before any HTTP handler can run.
use postgres::{Client, Config, NoTls, Transaction};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering::AcqRel, Ordering::Acquire},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct NodeAccessEntryRecord {
    pub entry_id: String,
    pub node_id: String,
    pub name: String,
    pub region: Option<String>,
    pub wireguard_endpoint: String,
    pub probe_endpoint: String,
    #[serde(default = "default_probe_mode")]
    pub probe_mode: String,
    pub enabled: bool,
    pub sort_order: i32,
    pub is_default: bool,
}

fn default_probe_mode() -> String {
    "udp".to_owned()
}

pub(crate) fn node_token_hash(token: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(token.as_bytes()))
}
pub(crate) fn hashed_node_token(stored: &str) -> bool {
    stored
        .strip_prefix("sha256:")
        .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub const SCHEMA_VERSION: i64 = 7;
const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("migrations/001_documents.sql")),
    (2, include_str!("migrations/002_forwarding.sql")),
    (3, include_str!("migrations/003_invitations.sql")),
    (4, include_str!("migrations/004_registration_history.sql")),
    (5, include_str!("migrations/005_address_pools.sql")),
    (6, include_str!("migrations/006_node_access.sql")),
    (7, include_str!("migrations/007_integrity.sql")),
];

type Job = Box<dyn FnOnce(&mut Option<Client>) + Send>;
const QUEUE_WAIT: Duration = Duration::from_secs(3);

/// A synchronous postgres::Client drives its own Tokio runtime. Each worker
/// owns at most one socket and never enters the HTTP runtime. The bounded
/// queue provides backpressure before a transaction starts. A queued job can
/// expire, but an accepted transaction always returns its actual outcome.
#[derive(Clone)]
struct Workers(mpsc::SyncSender<Job>);

impl Workers {
    fn new(size: usize) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel::<Job>(size * 8);
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..size {
            let queue = rx.clone();
            std::thread::Builder::new()
                .name(format!("pmman-db-{n}"))
                .spawn(move || {
                    let mut client = None;
                    loop {
                        let job = queue.lock().expect("database queue poisoned").recv();
                        let Ok(job) = job else { break };
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            job(&mut client)
                        }))
                        .is_err()
                        {
                            // Never reuse a client after an unwound transaction.
                            client = None;
                        }
                    }
                })
                .map_err(|_| "无法启动数据库工作线程")?;
        }
        Ok(Self(tx))
    }

    fn run<T, F>(&self, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut Option<Client>) -> Result<T, String> + Send + 'static,
    {
        self.run_with_timeout(QUEUE_WAIT, operation)
    }

    fn run_with_timeout<T, F>(&self, deadline: Duration, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut Option<Client>) -> Result<T, String> + Send + 'static,
    {
        const QUEUED: u8 = 0;
        const STARTED: u8 = 1;
        const CANCELLED: u8 = 2;
        let (reply, result) = mpsc::sync_channel(1);
        let phase = Arc::new(AtomicU8::new(QUEUED));
        let worker = phase.clone();
        self.0
            .try_send(Box::new(move |client| {
                if worker
                    .compare_exchange(QUEUED, STARTED, AcqRel, Acquire)
                    .is_err()
                {
                    return;
                }
                drop(reply.send(operation(client)));
            }))
            .map_err(|_| "数据库暂时繁忙，请稍后重试")?;
        let wait = || {
            let lost = "PostgreSQL 工作线程异常退出";
            match result.recv_timeout(deadline) {
                Ok(outcome) => outcome,
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(lost.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if phase
                        .compare_exchange(QUEUED, CANCELLED, AcqRel, Acquire)
                        .is_ok()
                    {
                        return Err("数据库队列等待超时".into());
                    }
                    // The worker owns the operation. Wait for the actual
                    // result, since its transaction may already be committing.
                    result.recv().map_err(|_| lost.to_owned())?
                }
            }
        };
        if tokio::runtime::Handle::try_current()
            .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
        {
            tokio::task::block_in_place(wait)
        } else {
            wait()
        }
    }
}

#[derive(Clone)]
pub struct PgStore {
    config: Arc<Config>,
    workers: Workers,
}

fn open_client(config: &Config) -> Result<Client, String> {
    let mut client = config.connect(NoTls).map_err(|_| "连接 PostgreSQL 失败")?;
    client.batch_execute(
        "SET statement_timeout='10s'; SET lock_timeout='3s'; SET idle_in_transaction_session_timeout='15s';"
    ).map_err(|_| "设置 PostgreSQL 超时失败")?;
    Ok(client)
}

impl PgStore {
    pub fn connect(url: &str) -> Result<Self, String> {
        if url.trim().is_empty() {
            return Err("PMMAN_DATABASE_URL 不能为空".into());
        }
        let mut config: Config = url.parse().map_err(|_| "PostgreSQL 连接配置无效")?;
        config
            .connect_timeout(Duration::from_secs(3))
            .keepalives_idle(Duration::from_secs(10))
            .keepalives_interval(Duration::from_secs(3))
            .keepalives_retries(3)
            .tcp_user_timeout(Duration::from_secs(10))
            .application_name("pmman-control-plane");
        let size = match std::env::var("PMMAN_DATABASE_WORKERS") {
            Ok(value) => value
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=32).contains(n))
                .ok_or("PMMAN_DATABASE_WORKERS 必须在 1 到 32 之间")?,
            Err(_) => 4,
        };
        let store = Self {
            config: Arc::new(config),
            workers: Workers::new(size)?,
        };
        store.migrate()?;
        Ok(store)
    }

    pub(crate) fn on_thread<T, F>(&self, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut Client) -> Result<T, String> + Send + 'static,
    {
        let config = self.config.clone();
        self.workers.run(move |slot| {
            // A short preflight detects a restarted database *before* running
            // business logic. Never replay an ambiguous write or COMMIT.
            if slot
                .as_mut()
                .is_none_or(|c| c.is_closed() || c.simple_query("").is_err())
            {
                *slot = Some(open_client(&config)?);
            }
            let client = slot.as_mut().expect("database connection initialized");
            let value = operation(client);
            if client.is_closed() {
                *slot = None;
            }
            value
        })
    }

    pub fn migrate(&self) -> Result<(), String> {
        self.on_transaction(|tx| {
            tx.batch_execute(
                "SET LOCAL statement_timeout='120s';
                 SET LOCAL lock_timeout='10s';
                 SELECT pg_advisory_xact_lock(hashtextextended('pmman-schema',0));
                 CREATE TABLE IF NOT EXISTS schema_migrations (
                     version BIGINT PRIMARY KEY,
                     applied_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );",
            )
            .map_err(|_| "锁定 PostgreSQL 迁移版本失败")?;
            let versions: Vec<i64> = tx
                .query(
                    "SELECT version FROM schema_migrations ORDER BY version",
                    &[],
                )
                .map_err(|_| "读取 PostgreSQL 迁移版本失败")?
                .iter()
                .map(|row| row.get(0))
                .collect();
            if versions
                .iter()
                .any(|version| !(1..=SCHEMA_VERSION).contains(version))
            {
                return Err("数据库包含当前主控不支持的迁移版本，拒绝降级或修改".into());
            }
            for &(version, sql) in MIGRATIONS {
                if versions.contains(&version) {
                    continue;
                }
                tx.batch_execute(sql).map_err(|e| {
                    let code = e.code().map_or("unknown", |code| code.code());
                    format!("PostgreSQL 迁移 {version} 失败，已回滚（SQLSTATE {code}）")
                })?;
                tx.execute(
                    "INSERT INTO schema_migrations(version) VALUES($1)",
                    &[&version],
                )
                .map_err(|_| "写入 PostgreSQL 迁移版本失败")?;
            }
            Ok(())
        })
    }

    pub fn list_node_access_entries(&self) -> Result<Vec<NodeAccessEntryRecord>, String> {
        self.on_thread(|client| {
            client.query(
                "SELECT entry_id,node_id,name,region,wireguard_endpoint,probe_endpoint,probe_mode,enabled,sort_order,is_default
                 FROM node_access_entries ORDER BY node_id,sort_order,entry_id",
                &[],
            ).map(|rows| rows.into_iter().map(|row| NodeAccessEntryRecord {
                entry_id: row.get(0), node_id: row.get(1), name: row.get(2), region: row.get(3),
                wireguard_endpoint: row.get(4), probe_endpoint: row.get(5), probe_mode: row.get(6), enabled: row.get(7),
                sort_order: row.get(8), is_default: row.get(9),
            }).collect()).map_err(|error| format!("读取接入入口失败：{error}"))
        })
    }

    /// Atomically reconcile the persisted client entry directory. Clearing
    /// only displaced defaults avoids unique-index races during a switch.
    pub fn replace_node_access_entries(
        tx: &mut Transaction<'_>,
        records: &[NodeAccessEntryRecord],
    ) -> Result<(), String> {
        let keep: Vec<_> = records.iter().map(|e| e.entry_id.as_str()).collect();
        let defaults: Vec<_> = records
            .iter()
            .filter(|e| e.is_default)
            .map(|e| e.entry_id.as_str())
            .collect();
        tx.execute(
            "DELETE FROM node_access_entries WHERE NOT(entry_id=ANY($1))",
            &[&keep],
        )
        .map_err(|_| "删除接入入口失败")?;
        tx.execute("UPDATE node_access_entries SET is_default=FALSE,updated_at=CURRENT_TIMESTAMP WHERE is_default AND NOT(entry_id=ANY($1))", &[&defaults])
            .map_err(|_| "更新默认入口失败")?;
        let data = serde_json::to_string(records).map_err(|_| "编码接入入口失败")?;
        tx.execute(
            "INSERT INTO node_access_entries AS e(entry_id,node_id,name,region,wireguard_endpoint,probe_endpoint,probe_mode,enabled,sort_order,is_default)
             SELECT * FROM jsonb_to_recordset($1::text::jsonb)
                AS src(entry_id text,node_id text,name text,region text,wireguard_endpoint text,probe_endpoint text,probe_mode text,enabled boolean,sort_order int,is_default boolean)
             ON CONFLICT(entry_id) DO UPDATE SET
               node_id=EXCLUDED.node_id,name=EXCLUDED.name,region=EXCLUDED.region,
               wireguard_endpoint=EXCLUDED.wireguard_endpoint,probe_endpoint=EXCLUDED.probe_endpoint,
               probe_mode=EXCLUDED.probe_mode,enabled=EXCLUDED.enabled,
               sort_order=EXCLUDED.sort_order,is_default=EXCLUDED.is_default,updated_at=CURRENT_TIMESTAMP
             WHERE (e.node_id,e.name,e.region,e.wireguard_endpoint,e.probe_endpoint,e.probe_mode,e.enabled,e.sort_order,e.is_default)
                 IS DISTINCT FROM (EXCLUDED.node_id,EXCLUDED.name,EXCLUDED.region,EXCLUDED.wireguard_endpoint,EXCLUDED.probe_endpoint,EXCLUDED.probe_mode,EXCLUDED.enabled,EXCLUDED.sort_order,EXCLUDED.is_default)",
            &[&data],
        ).map_err(|_| "保存接入入口失败")?;
        Ok(())
    }

    /// Publish a related set of durable changes atomically. Callers publish
    /// their in-memory generation only after this returns successfully.
    pub(crate) fn on_transaction<T, F>(&self, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut postgres::Transaction<'_>) -> Result<T, String> + Send + 'static,
    {
        self.on_thread(move |client| {
            let mut tx = client.transaction().map_err(|_| "开启数据库事务失败")?;
            let result = operation(&mut tx)?;
            tx.commit().map_err(|_| "提交数据库事务失败")?;
            Ok(result)
        })
    }

    pub fn get_document(&self, key: &str) -> Result<Option<String>, String> {
        let key = key.to_owned();
        self.on_thread(move |client| {
            client
                .query_opt(
                    "SELECT payload FROM pmman_documents WHERE document_key = $1",
                    &[&key],
                )
                .map(|row| row.map(|row| row.get::<_, String>(0)))
                .map_err(|error| format!("读取 PostgreSQL 数据失败：{error}"))
        })
    }

    pub(crate) fn put_document_in(
        tx: &mut Transaction<'_>,
        key: &str,
        payload: &str,
    ) -> Result<(), String> {
        tx.execute(
            "INSERT INTO pmman_documents(document_key,payload) VALUES ($1,$2)
             ON CONFLICT(document_key) DO UPDATE SET payload=EXCLUDED.payload,
             revision=pmman_documents.revision+1,updated_at=CURRENT_TIMESTAMP",
            &[&key, &payload],
        )
        .map_err(|_| "保存主控数据失败")?;
        let event = match key {
            "users" => "users.snapshot.updated",
            "nodes" => "nodes.snapshot.updated",
            "network_settings" => "network-settings.updated",
            _ => return Ok(()),
        };
        tx.execute(
            "INSERT INTO pmman_audit_events(event_type,resource_type) VALUES($1,$2)",
            &[&event, &key],
        )
        .map_err(|_| "写入主控审计记录失败")?;
        Ok(())
    }

    pub fn put_document(&self, key: &str, payload: &str) -> Result<(), String> {
        let key = key.to_owned();
        let payload = payload.to_owned();
        self.on_transaction(move |tx| Self::put_document_in(tx, &key, &payload))
    }

    pub fn delete_document(&self, key: &str) -> Result<(), String> {
        let key = key.to_owned();
        self.on_thread(move |client| {
            client
                .execute(
                    "DELETE FROM pmman_documents WHERE document_key = $1",
                    &[&key],
                )
                .map_err(|error| format!("删除 PostgreSQL 数据失败：{error}"))?;
            Ok(())
        })
    }

    pub fn ping(&self) -> Result<(), String> {
        self.on_thread(|client| {
            client
                .simple_query("SELECT 1")
                .map_err(|error| format!("PostgreSQL 健康检查失败：{error}"))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Workers;

    fn run_database_operation<T: Send + 'static>(
        operation: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        Workers::new(1)?.run(move |_| operation())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sync_driver_is_isolated_from_http_runtime() {
        assert_eq!(
            run_database_operation(|| {
                assert!(tokio::runtime::Handle::try_current().is_err());
                Ok(42)
            })
            .unwrap(),
            42
        );
        assert!(run_database_operation::<()>(|| Err("database unavailable".into())).is_err());
    }

    #[tokio::test]
    async fn current_thread_runtime_can_use_sync_store() {
        assert!(run_database_operation(|| {
            assert!(tokio::runtime::Handle::try_current().is_err());
            Ok(())
        })
        .is_ok());
    }

    #[test]
    fn a_queue_deadline_cancels_only_work_that_has_not_started() {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                mpsc, Arc,
            },
            time::Duration,
        };
        let pool = Workers::new(1).unwrap();
        let busy = pool.clone();
        let (started, active) = mpsc::channel();
        let (go, finish) = mpsc::channel();
        let t = std::thread::spawn(move || {
            busy.run_with_timeout(Duration::from_millis(200), move |_| {
                started.send(()).unwrap();
                finish.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(7)
            })
        });
        active.recv_timeout(Duration::from_secs(2)).unwrap();
        let executed = Arc::new(AtomicBool::new(false));
        let check = executed.clone();
        let queued = pool.run_with_timeout(Duration::from_millis(250), move |_| {
            check.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(queued.unwrap_err().contains("等待超时"));
        go.send(()).unwrap();
        assert_eq!(t.join().unwrap().unwrap(), 7);
        pool.run(|_| Ok(())).unwrap();
        assert!(!executed.load(Ordering::SeqCst));
    }
}
