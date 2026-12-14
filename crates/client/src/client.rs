use anyhow::{Context, Result};
use duckdb_objclient::{
    AsyncQuackClient, ClientConfig, ConnectionMode, QuackClient, QuackPoolConfig,
    SchemaEvolveRequest, SchemaRollbackRequest,
};

use crate::config::{ExtensionSpec, TrajectoryStoreClientConfig, validate_ident};
use crate::ingest::{ImportTrajectoryRequest, ImportTrajectoryResult};

/// Client for ingesting agent trajectories into a `duckdb-objserver` instance
/// with `duckdb_agent_runs` (and optionally `duck_schema`) loaded.
#[derive(Clone)]
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
    config: TrajectoryStoreClientConfig,
}

impl TrajectoryStoreClient {
    /// Connect to `duckdb-objserver` and return a configured [`TrajectoryStoreClient`].
    ///
    /// When `pool_config.connection_mode` is [`ConnectionMode::Eager`], this also
    /// initializes the configured catalog and extensions immediately so missing
    /// extensions fail fast.
    pub async fn connect(
        quack_config: ClientConfig,
        pool_config: QuackPoolConfig,
        store_config: TrajectoryStoreClientConfig,
    ) -> Result<Self> {
        store_config.validate()?;
        let eager = pool_config.connection_mode == ConnectionMode::Eager;
        let client = AsyncQuackClient::connect_with_pool(quack_config, pool_config)
            .await
            .context("failed to connect to duckdb-objserver")?;
        let store = Self {
            client,
            config: store_config,
        };
        if eager {
            store.init_extensions().await?;
        }
        Ok(store)
    }

    /// Wrap an existing [`AsyncQuackClient`] with default [`TrajectoryStoreClientConfig`].
    pub fn new(client: AsyncQuackClient) -> Self {
        Self {
            client,
            config: TrajectoryStoreClientConfig::default(),
        }
    }

    /// Wrap an existing [`AsyncQuackClient`] with explicit [`TrajectoryStoreClientConfig`].
    pub fn from_client(
        client: AsyncQuackClient,
        config: TrajectoryStoreClientConfig,
    ) -> Result<Self> {
        config.validate()?;
        Ok(Self { client, config })
    }

    /// Borrow the underlying [`AsyncQuackClient`].
    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Borrow the active [`TrajectoryStoreClientConfig`].
    pub fn config(&self) -> &TrajectoryStoreClientConfig {
        &self.config
    }

    /// Run `USE <catalog>` (if configured) and load all configured extensions on a session.
    pub async fn init_extensions(&self) -> Result<()> {
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| prepare_session(q, &cfg, false))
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
        let needs_httpfs = request.uses_s3();
        let failure_cleanup = request.failure_cleanup.or(self.config.failure_cleanup);
        let cfg = self.config.clone();

        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, needs_httpfs)?;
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
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, false)?;
                q.schema_evolve(&req)
            })
            .await
    }

    /// Roll back one or more schema versions using the `duck_schema` extension.
    pub async fn schema_rollback(
        &self,
        req: SchemaRollbackRequest,
    ) -> Result<Vec<serde_json::Value>> {
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, false)?;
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

fn prepare_session(
    client: &mut QuackClient,
    config: &TrajectoryStoreClientConfig,
    ensure_httpfs: bool,
) -> Result<()> {
    if let Some(catalog) = &config.catalog {
        validate_ident(catalog, "catalog")?;
        client
            .execute(&format!("USE \"{catalog}\";"))
            .with_context(|| format!("failed to select catalog `{catalog}`"))?;
    }

    let mut has_httpfs = false;
    for ext in &config.extensions {
        if ext.name.eq_ignore_ascii_case("httpfs") {
            has_httpfs = true;
        }
        let sql = ext.to_sql()?;
        client
            .execute(&sql)
            .with_context(|| format!("failed to load DuckDB extension `{}`", ext.name))?;
    }

    if ensure_httpfs && !has_httpfs {
        let httpfs_sql = ExtensionSpec::core("httpfs").to_sql()?;
        client
            .execute(&httpfs_sql)
            .context("failed to load DuckDB extension `httpfs` for S3 trajectory URI")?;
    }

    Ok(())
}
