# trajectory-store-client

Minimal Rust client library for importing agent trajectories into [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver) via [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs) (metadata in DuckDB, per-trial ATIF Lance datasets in object storage or the local filesystem).

## Usage

```rust,no_run
use trajectory_store_client::{
    ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
};

# async fn example(quack_cfg: ClientConfig) -> anyhow::Result<()> {
let client = TrajectoryStoreClient::connect(quack_cfg, QuackPoolConfig::default())
    .await?
    .with_catalog(Some("objdb"));

let imported = client
    .import_trajectory(
        &ImportTrajectoryRequest::new("/data/jobs/my-job")
            .with_destination("/data/datasets/my-job"),
    )
    .await?;

println!(
    "ingested job {} ({}) with {} trials",
    imported.job_id, imported.job_name, imported.trials_ingested
);
# Ok(())
# }
```
