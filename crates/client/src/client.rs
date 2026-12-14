use anyhow::{Context, Result};
use duckdb_objclient::{AsyncQuackClient, SchemaEvolveRequest, SchemaRollbackRequest};

use crate::config::TrajectoryStoreClientConfig;
use crate::ingest::{ImportTrajectoryRequest, ImportTrajectoryResult};

/// Client for ingesting agent trajectories into a `duckdb-objserver` instance
/// with `duckdb_agent_runs`, `duck_schema`, and `cache_httpfs` loaded.
#[derive(Clone)]
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
    default_failure_cleanup: Option<bool>,
}

impl TrajectoryStoreClient {
    /// Connect to `duckdb-objserver` using a unified [`TrajectoryStoreClientConfig`].
    ///
    /// Configures `duckdb-objclient`'s connection pool so each physical session automatically
    /// runs `USE <catalog>` (when set), installs/loads configured extensions, and applies any
    /// default `agent_runs_failure_cleanup` setting once on connect (and again on reconnect).
    pub async fn connect(config: TrajectoryStoreClientConfig) -> Result<Self> {
        config.validate()?;
        let mut pool = config.pool;
        if let Some(enabled) = config.failure_cleanup {
            let prev_hook = pool.on_connect.clone();
            pool = pool.with_on_connect(move |q| {
                if let Some(hook) = &prev_hook {
                    hook(q)?;
                }
                q.execute(&format!("SET agent_runs_failure_cleanup = {enabled};"))
                    .context("failed to configure agent_runs_failure_cleanup")
            });
        }

        let client = AsyncQuackClient::connect_with_pool(config.quack, pool)
            .await
            .context("failed to connect to duckdb-objserver")?;
        Ok(Self {
            client,
            default_failure_cleanup: config.failure_cleanup,
        })
    }

    /// Wrap an existing [`AsyncQuackClient`].
    pub fn new(client: AsyncQuackClient) -> Self {
        Self {
            client,
            default_failure_cleanup: None,
        }
    }

    /// Borrow the underlying [`AsyncQuackClient`].
    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Run `CALL migrate_agent_runs_schema();` against the active catalog to initialize or
    /// upgrade the `agent_runs` schema on attached catalogs (requires `agent_runs >= 0.2.2`).
    pub async fn migrate_schema(&self) -> Result<()> {
        self.client
            .execute("CALL migrate_agent_runs_schema();")
            .await
            .context("failed to execute CALL migrate_agent_runs_schema()")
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
        let per_call_cleanup = request.failure_cleanup;
        let default_cleanup = self.default_failure_cleanup;

        self.client
            .with_client(move |q| {
                if let Some(enabled) = per_call_cleanup {
                    q.execute(&format!("SET agent_runs_failure_cleanup = {enabled};"))
                        .context("failed to configure agent_runs_failure_cleanup")?;
                }
                let result = q.with_transaction(|tx| {
                    let row: Option<ImportTrajectoryResult> = tx
                        .query_optional(&call_sql)
                        .context("failed to execute CALL ingest_agent_run")?;
                    row.ok_or_else(|| {
                        anyhow::anyhow!("CALL ingest_agent_run returned no summary row")
                    })
                });
                if per_call_cleanup.is_some() {
                    let restore = default_cleanup.unwrap_or(true);
                    let _ = q.execute(&format!("SET agent_runs_failure_cleanup = {restore};"));
                }
                result
            })
            .await
    }

    /// Apply a versioned schema evolution using the `duck_schema` extension.
    pub async fn schema_evolve(&self, req: SchemaEvolveRequest) -> Result<Vec<serde_json::Value>> {
        self.client.schema_evolve(req).await
    }

    /// Roll back one or more schema versions using the `duck_schema` extension.
    pub async fn schema_rollback(
        &self,
        req: SchemaRollbackRequest,
    ) -> Result<Vec<serde_json::Value>> {
        self.client.schema_rollback(req).await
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
