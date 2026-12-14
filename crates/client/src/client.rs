use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result};
use duckdb_objclient::{
    AsyncQuackClient, ConnectionMode, QuackClient, SchemaEvolveRequest, SchemaRollbackRequest,
};

use crate::config::{SessionOptions, TrajectoryStoreClientConfig, validate_ident};
use crate::ingest::{ImportTrajectoryRequest, ImportTrajectoryResult};

/// Extensions that have already been `FORCE INSTALL`ed during this process's lifetime.
static INSTALLED_EXTENSIONS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Client for ingesting agent trajectories into a `duckdb-objserver` instance
/// with `duckdb_agent_runs`, `duck_schema`, and `cache_httpfs` loaded.
#[derive(Clone)]
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
    session: SessionOptions,
}

impl TrajectoryStoreClient {
    /// Connect to `duckdb-objserver` using a unified [`TrajectoryStoreClientConfig`].
    ///
    /// When `config.pool.connection_mode` is [`ConnectionMode::Eager`], this also
    /// initializes the configured catalog and extensions immediately so missing
    /// extensions fail fast.
    pub async fn connect(config: TrajectoryStoreClientConfig) -> Result<Self> {
        config.validate()?;
        let eager = config.pool.connection_mode == ConnectionMode::Eager;
        let client = AsyncQuackClient::connect_with_pool(config.quack, config.pool)
            .await
            .context("failed to connect to duckdb-objserver")?;
        let store = Self {
            client,
            session: config.session,
        };
        if eager {
            store.init_extensions().await?;
        }
        Ok(store)
    }

    /// Wrap an existing [`AsyncQuackClient`] with default [`SessionOptions`].
    pub fn new(client: AsyncQuackClient) -> Self {
        Self {
            client,
            session: SessionOptions::default(),
        }
    }

    /// Wrap an existing [`AsyncQuackClient`] with explicit [`SessionOptions`].
    pub fn from_client(client: AsyncQuackClient, session: SessionOptions) -> Result<Self> {
        session.validate()?;
        Ok(Self { client, session })
    }

    /// Borrow the underlying [`AsyncQuackClient`].
    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Borrow the active [`SessionOptions`].
    pub fn session_options(&self) -> &SessionOptions {
        &self.session
    }

    /// Run `USE <catalog>` (if configured) and install (once per process) + load all
    /// configured extensions on a session.
    pub async fn init_extensions(&self) -> Result<()> {
        let session = self.session.clone();
        self.client
            .with_client(move |q| prepare_session(q, &session))
            .await
    }

    /// Import trajectories into DuckDB metadata (`agent_runs.jobs` / `agent_runs.trials`)
    /// and write ATIF Lance datasets to `trajectory_destination`.
    ///
    /// Runs inside a pinned DuckDB transaction so `duckdb_agent_runs` rolls back metadata
    /// and cleans up partial Lance datasets if ingestion fails.
    pub async fn import_trajectory(
        &self,
        request: &ImportTrajectoryRequest,
    ) -> Result<ImportTrajectoryResult> {
        let call_sql = request.to_sql()?;
        let failure_cleanup = request.failure_cleanup.or(self.session.failure_cleanup);
        let session = self.session.clone();

        self.client
            .with_client(move |q| {
                prepare_session(q, &session)?;
                if let Some(enabled) = failure_cleanup {
                    q.execute(&format!("SET agent_runs_failure_cleanup = {enabled};"))
                        .context("failed to configure agent_runs_failure_cleanup")?;
                }
                q.with_transaction(|tx| {
                    let row: Option<ImportTrajectoryResult> = tx
                        .query_optional(&call_sql)
                        .context("failed to execute CALL ingest_agent_run")?;
                    row.ok_or_else(|| {
                        anyhow::anyhow!("CALL ingest_agent_run returned no summary row")
                    })
                })
            })
            .await
    }

    /// Apply a versioned schema evolution using the `duck_schema` extension.
    pub async fn schema_evolve(&self, req: SchemaEvolveRequest) -> Result<Vec<serde_json::Value>> {
        let session = self.session.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &session)?;
                q.schema_evolve(&req)
            })
            .await
    }

    /// Roll back one or more schema versions using the `duck_schema` extension.
    pub async fn schema_rollback(
        &self,
        req: SchemaRollbackRequest,
    ) -> Result<Vec<serde_json::Value>> {
        let session = self.session.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &session)?;
                q.schema_rollback(&req)
            })
            .await
    }

    /// Run a lightweight connectivity check against `duckdb-objserver`.
    pub async fn ping(&self) -> Result<()> {
        self.client.ping().await
    }

    /// Close the underlying connection pool gracefully.
    pub async fn close(&self) -> Result<()> {
        self.client.close().await
    }
}

fn prepare_session(client: &mut QuackClient, session: &SessionOptions) -> Result<()> {
    if let Some(catalog) = &session.catalog {
        validate_ident(catalog, "catalog")?;
        client
            .execute(&format!("USE \"{catalog}\";"))
            .with_context(|| format!("failed to select catalog `{catalog}`"))?;
    }

    for ext in &session.extensions {
        let should_install = ext.install
            && !INSTALLED_EXTENSIONS
                .lock()
                .map(|set| set.contains(&ext.name))
                .unwrap_or(false);

        if should_install {
            client
                .execute(&ext.install_sql()?)
                .with_context(|| format!("failed to install DuckDB extension `{}`", ext.name))?;
            if let Ok(mut set) = INSTALLED_EXTENSIONS.lock() {
                set.insert(ext.name.clone());
            }
        }

        client
            .execute(&ext.load_sql()?)
            .with_context(|| format!("failed to load DuckDB extension `{}`", ext.name))?;
    }

    Ok(())
}
