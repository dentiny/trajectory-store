//! Rust client library for importing agent trajectories into DuckDB
//! (`duckdb_agent_runs`) and writing ATIF Lance datasets to object storage or
//! the local filesystem.

use anyhow::{Result, bail};
use duckdb_objclient::AsyncQuackClient;
use serde::{Deserialize, Serialize};

/// Parameters for importing a job directory or prefix via `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryRequest {
    /// Local directory path or S3 prefix containing a Harbor job directory.
    pub source: String,

    /// Destination directory or S3 prefix where per-trial `.lance` datasets are written.
    pub trajectory_destination: Option<String>,

    /// Source trajectory format (defaults to `"harbor"` in `duckdb_agent_runs`).
    pub format: Option<String>,
}

/// Summary returned by `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryResult {
    pub job_id: String,
    pub job_name: String,
    pub trials_ingested: u64,
}

/// Client for ingesting agent trajectories into a `duckdb-objserver` instance
/// with the `duckdb_agent_runs` extension loaded.
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
}

impl TrajectoryStoreClient {
    /// Wrap an existing connected [`AsyncQuackClient`].
    pub fn new(client: AsyncQuackClient) -> Self {
        Self { client }
    }

    /// Borrow the underlying [`AsyncQuackClient`].
    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Import trajectories into DuckDB metadata (`agent_runs.jobs` / `agent_runs.trials`)
    /// and write ATIF Lance datasets to `trajectory_destination`.
    pub async fn import_trajectory(
        &self,
        _request: &ImportTrajectoryRequest,
    ) -> Result<ImportTrajectoryResult> {
        bail!("TrajectoryStoreClient::import_trajectory is not yet implemented")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_json() {
        let req = ImportTrajectoryRequest {
            source: "/data/jobs/my-job".to_string(),
            trajectory_destination: Some("/data/datasets/my-job".to_string()),
            format: Some("harbor".to_string()),
        };
        let encoded = serde_json::to_string(&req).expect("serialize request");
        let decoded: ImportTrajectoryRequest =
            serde_json::from_str(&encoded).expect("deserialize request");
        assert_eq!(req, decoded);
    }
}
