//! Minimal Rust client for importing agent trajectories into `duckdb-objserver`
//! via `duckdb_agent_runs` (metadata in DuckDB, ATIF Lance datasets in object
//! storage or local filesystem).

use anyhow::{Context, Result, bail};
use duckdb_objclient::QuackClient;
use serde::{Deserialize, Serialize};

pub use duckdb_objclient::{
    AsyncQuackClient, ClientConfig, ConnectionMode, QuackPoolConfig, SchemaEvolveRequest,
    SchemaRollbackRequest,
};

const EXTENSIONS: &[&str] = &["agent_runs", "duck_schema"];

/// Parameters for `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryRequest {
    pub source: String,
    pub trajectory_destination: Option<String>,
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_cleanup: Option<bool>,
}

impl ImportTrajectoryRequest {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            trajectory_destination: None,
            format: None,
            failure_cleanup: None,
        }
    }

    pub fn with_destination(mut self, destination: impl Into<String>) -> Self {
        self.trajectory_destination = Some(destination.into());
        self
    }

    pub fn with_format(mut self, format: impl Into<String>) -> Self {
        self.format = Some(format.into());
        self
    }

    pub fn to_sql(&self) -> Result<String> {
        let mut args = vec![sql_str(&self.source, "source")?];
        if let Some(dest) = &self.trajectory_destination {
            args.push(format!(
                "trajectory_destination := {}",
                sql_str(dest, "trajectory_destination")?
            ));
        }
        if let Some(format) = &self.format {
            args.push(format!("format := {}", sql_str(format, "format")?));
        }
        Ok(format!("CALL ingest_agent_run({});", args.join(", ")))
    }

    fn uses_s3(&self) -> bool {
        is_s3(&self.source) || self.trajectory_destination.as_deref().is_some_and(is_s3)
    }
}

/// Summary row returned by `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryResult {
    pub job_id: String,
    pub job_name: String,
    pub trials_ingested: u64,
}

/// Client wrapping [`AsyncQuackClient`] to import trajectories with `duckdb_agent_runs`.
#[derive(Clone)]
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
    catalog: Option<String>,
    install_extensions: bool,
}

impl TrajectoryStoreClient {
    pub async fn connect(quack_config: ClientConfig, pool_config: QuackPoolConfig) -> Result<Self> {
        let install_extensions = quack_config.install_extensions;
        let client = AsyncQuackClient::connect_with_pool(quack_config, pool_config)
            .await
            .context("failed to connect to duckdb-objserver")?;
        Ok(Self {
            client,
            catalog: Some("objdb".to_owned()),
            install_extensions,
        })
    }

    pub fn new(client: AsyncQuackClient) -> Self {
        Self {
            client,
            catalog: Some("objdb".to_owned()),
            install_extensions: false,
        }
    }

    pub fn with_catalog(mut self, catalog: Option<impl Into<String>>) -> Self {
        self.catalog = catalog.map(Into::into);
        self
    }

    pub fn with_install_extensions(mut self, install: bool) -> Self {
        self.install_extensions = install;
        self
    }

    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Import trajectories into DuckDB metadata (`agent_runs.jobs` / `agent_runs.trials`)
    /// and write per-trial ATIF Lance datasets to `trajectory_destination`.
    pub async fn import_trajectory(
        &self,
        request: &ImportTrajectoryRequest,
    ) -> Result<ImportTrajectoryResult> {
        let call_sql = request.to_sql()?;
        let catalog = self.catalog.clone();
        let install = self.install_extensions;
        let needs_httpfs = request.uses_s3();
        let failure_cleanup = request.failure_cleanup;

        self.client
            .with_client(move |q| {
                prepare_session(q, catalog.as_deref(), install, needs_httpfs)?;
                if let Some(enabled) = failure_cleanup {
                    q.execute(&format!("SET agent_runs_failure_cleanup = {enabled};"))?;
                }
                q.with_transaction(|tx| {
                    tx.query_optional(&call_sql)?
                        .ok_or_else(|| anyhow::anyhow!("CALL ingest_agent_run returned no row"))
                })
            })
            .await
    }
}

fn prepare_session(
    q: &mut QuackClient,
    catalog: Option<&str>,
    install: bool,
    needs_httpfs: bool,
) -> Result<()> {
    if let Some(cat) = catalog {
        if cat.is_empty() || !cat.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            bail!("invalid catalog identifier: {cat:?}");
        }
        q.execute(&format!("USE \"{cat}\";"))?;
    }
    for ext in EXTENSIONS {
        if install {
            q.execute(&format!("FORCE INSTALL {ext} FROM community;"))?;
        }
        q.execute(&format!("LOAD {ext};"))?;
    }
    if needs_httpfs {
        q.execute("LOAD httpfs;")?;
    }
    Ok(())
}

fn is_s3(s: &str) -> bool {
    s.starts_with("s3://") || s.starts_with("S3://")
}

fn sql_str(value: &str, field: &str) -> Result<String> {
    if value.is_empty() || value.chars().any(char::is_control) {
        bail!("{field} must be non-empty and free of control characters");
    }
    Ok(format!("'{}'", value.replace('\'', "''")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_ingest_sql() {
        let req = ImportTrajectoryRequest::new("/data/jobs/o'reilly")
            .with_destination("s3://bucket/datasets/o'reilly")
            .with_format("harbor");
        assert!(req.uses_s3());
        assert_eq!(
            req.to_sql().unwrap(),
            "CALL ingest_agent_run('/data/jobs/o''reilly', trajectory_destination := 's3://bucket/datasets/o''reilly', format := 'harbor');"
        );
        assert_eq!(
            ImportTrajectoryRequest::new("/data/jobs/a").to_sql().unwrap(),
            "CALL ingest_agent_run('/data/jobs/a');"
        );
    }

    #[test]
    fn rejects_invalid_args() {
        assert!(ImportTrajectoryRequest::new("").to_sql().is_err());
        assert!(ImportTrajectoryRequest::new("/tmp/a\nb").to_sql().is_err());
    }
}
