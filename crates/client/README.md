# trajectory-store-client

Rust client library for importing agent trajectories into a [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver) database using [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs) (`agent_runs.jobs` / `agent_runs.trials`) while writing per-trial ATIF Lance datasets to object storage or the local filesystem.

## Usage

```rust,no_run
use trajectory_store_client::{
    ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
    TrajectoryStoreClientConfig,
};

# async fn example(quack_cfg: ClientConfig) -> anyhow::Result<()> {
let store_cfg = TrajectoryStoreClientConfig::default()
    .with_catalog("objdb")
    .with_install_extensions(false);

let client = TrajectoryStoreClient::connect(
    quack_cfg,
    QuackPoolConfig::default(),
    store_cfg,
)
.await?;

let result = client
    .import_trajectory(
        &ImportTrajectoryRequest::new("/data/jobs/my-job")
            .with_destination("/data/datasets/my-job"),
    )
    .await?;

println!(
    "ingested job {} ({}) with {} trials",
    result.job_id, result.job_name, result.trials_ingested
);
# Ok(())
# }
```

## Extensions

By default, `TrajectoryStoreClientConfig::default()` loads:

- `agent_runs` (from DuckDB `community`) — provides `CALL ingest_agent_run(...)` and manages `agent_runs.jobs` / `agent_runs.trials` migrations.
- `duck_schema` (from DuckDB `community`) — enables `schema_evolve` / `schema_rollback` for additional user-defined tables.
- `httpfs` (core) — automatically loaded when `source` or `trajectory_destination` uses an `s3://` URI.

Additional extensions can be appended with `TrajectoryStoreClientConfig::with_extension`.
