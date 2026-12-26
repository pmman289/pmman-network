//! Opt-in integration tests. One random schema per case, exact loopback host
//! and database checks, and no fallback to PMMAN_DATABASE_URL.
use postgres::{Client, NoTls};
use uuid::Uuid;

pub(crate) struct TestDatabase {
    pub url: String,
    root: String,
    schema: String,
}

impl TestDatabase {
    pub fn new() -> Self {
        let root = std::env::var("PMMAN_MASTER_TEST_DATABASE_URL")
            .expect("set a dedicated master test database");
        let config: postgres::Config = root
            .parse()
            .expect("invalid master test database configuration");
        assert!(
            matches!(
                config.get_dbname(),
                Some("pmman_master_test" | "pmman_qa_master")
            ),
            "refusing non-test database"
        );
        assert!(
            matches!(config.get_hosts(),[postgres::config::Host::Tcp(host)] if matches!(host.as_str(),"localhost"|"127.0.0.1"|"::1")),
            "test database must be local"
        );
        let schema = format!("master_test_{}", Uuid::new_v4().simple());
        Client::connect(&root, NoTls)
            .expect("test database unavailable")
            .batch_execute(&format!("CREATE SCHEMA {schema}"))
            .expect("test schema unavailable");
        let sep = if root.contains('?') { '&' } else { '?' };
        let url = format!("{root}{sep}options=-csearch_path%3D{schema}");
        Self { url, root, schema }
    }
    pub fn client(&self) -> Client {
        Client::connect(&self.url, NoTls).expect("test connection unavailable")
    }
}
impl Drop for TestDatabase {
    fn drop(&mut self) {
        assert!(
            self.schema.starts_with("master_test_")
                && self
                    .schema
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        );
        if Client::connect(&self.root, NoTls)
            .and_then(|mut client| {
                client.batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema))
            })
            .is_err()
        {
            eprintln!("test schema cleanup failed");
        }
    }
}
