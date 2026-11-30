//! Postgres for the end-to-end tests: a schema of its own on the test database and a login role
//! with a password, both dropped at the end.
//!
//! Tests that need it skip loudly without `STIGMER_TEST_DATABASE_URL` and fail when `CI` is set,
//! as the store's own Postgres tests do. They must live in a module named `with_postgres`: CI's
//! check job, which has no database, skips tests by that name and its postgres job runs only
//! them, so [`PgDb::create`] fails a test that runs anywhere else.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use stigmer_store_postgres::testing::{database_url, TestSchema};
use stigmer_store_postgres::PgStore;
use tokio_postgres::config::Host;

/// The variable stigmerd reads the database URL from.
pub const URL_VAR: &str = "STIGMER_DATABASE_URL";

/// A current-thread runtime for the few async calls a test makes itself.
pub fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(future)
}

/// A schema of its own on the test database and a login role with a password that owns what it
/// creates there; both are dropped at the end.
pub struct PgDb {
    role: String,
    /// The role's password: a test greps for it in everything the replicas show.
    pub password: String,
    host: String,
    port: u16,
    dbname: String,
    // Dropped after the role (fields drop after `Drop::drop`).
    schema: TestSchema,
}

impl PgDb {
    /// The database for `test`, or `None` (after a loud skip line) without a test database.
    pub fn create(test: &str) -> Option<PgDb> {
        require_with_postgres_module(test);
        let base = database_url(test).unwrap_or_else(|message| panic!("{message}"))?;
        let config: tokio_postgres::Config = base.parse().expect("test database URL");
        let host = match config.get_hosts().first() {
            Some(Host::Tcp(name)) => name.clone(),
            other => panic!("the test database must be reached over TCP, not {other:?}"),
        };
        let port = config.get_ports().first().copied().unwrap_or(5432);
        let dbname = config.get_dbname().expect("test database name").to_owned();
        block_on(async {
            let schema = TestSchema::create(&base).await.expect("test schema");
            let suffix = unique();
            let role = format!("stigmer_e2e_{suffix}");
            let password = format!("E2e-{suffix}-pw");
            let client = schema.client().await.expect("client");
            client
                .batch_execute(&format!(
                    "CREATE ROLE {role} LOGIN PASSWORD '{password}';
                     GRANT ALL ON SCHEMA \"{}\" TO {role};",
                    schema.name()
                ))
                .await
                .expect("create role");
            Some(PgDb {
                role,
                password,
                host,
                port,
                dbname,
                schema,
            })
        })
    }

    /// The login role the replicas connect as.
    pub fn role(&self) -> &str {
        &self.role
    }

    /// The URL of this schema, logging in as the role with its password.
    pub fn url(&self) -> String {
        format!(
            "postgres://{}:{}@{}:{}/{}?options=-c%20search_path%3D{}",
            self.role,
            self.password,
            self.host,
            self.port,
            self.dbname,
            self.schema.name()
        )
    }

    /// The single `bigint` that `sql` returns, read on this schema.
    pub fn query_i64(&self, sql: &str) -> i64 {
        block_on(async {
            let client = self.schema.client().await.expect("client");
            client.query_one(sql, &[]).await.expect("query").get(0)
        })
    }

    /// A store of the test's own on this schema, as the test database's user, for checks the
    /// HTTP API does not offer (such as verifying the hash chain).
    pub async fn store(&self) -> PgStore {
        PgStore::connect(self.schema.url(), self.schema.options())
            .await
            .expect("connect a checking store")
    }
}

impl Drop for PgDb {
    fn drop(&mut self) {
        let role = self.role.clone();
        let schema_url = self.schema.url().to_owned();
        // On a thread of its own: drop may run inside a runtime or while a test panics.
        let dropped = std::thread::spawn(move || {
            block_on(async {
                let (client, connection) =
                    tokio_postgres::connect(&schema_url, tokio_postgres::NoTls).await?;
                tokio::spawn(connection);
                client
                    .batch_execute(&format!("DROP OWNED BY {role} CASCADE; DROP ROLE {role};"))
                    .await
            })
        })
        .join();
        if !matches!(dropped, Ok(Ok(()))) {
            let _ = writeln!(
                std::io::stderr().lock(),
                "warning: could not drop test role {}",
                self.role
            );
        }
    }
}

/// Fails the calling test unless it runs inside a module named `with_postgres`. libtest runs
/// each test on a thread named after its path, so this holds with or without a database.
fn require_with_postgres_module(test: &str) {
    let name = std::thread::current().name().unwrap_or_default().to_owned();
    assert!(
        name.contains("with_postgres::"),
        "{test}: a test that needs Postgres must live in a module named with_postgres \
         (this one runs as {name:?}); see CONTRIBUTING.md"
    );
}

/// `<pid>_<nanos>_<n>`: unique across test processes and calls (the counter keeps calls apart
/// when the clock is coarser than the calls are close, as on macOS).
fn unique() -> String {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let n = CALLS.fetch_add(1, Ordering::Relaxed);
    format!("{}_{nanos}_{n}", std::process::id())
}
