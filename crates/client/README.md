# trajectory-store-client

Rust client library for importing agent trajectories into a [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver) database using [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs) (`agent_runs.jobs` / `agent_runs.trials`) while writing per-trial ATIF Lance datasets to object storage or the local filesystem.

## Usage

```rust,no_run
use trajectory_store_client::{
    ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
    TrajectoryStoreClientConfig,
};

# async fn example(quack_cfg: ClientConfig) -> anyhow::Result<()> {
let config = TrajectoryStoreClientConfig::new(quack_cfg)
    .with_pool(QuackPoolConfig::default().with_max_size(4))
    .with_catalog("objdb");

let client = TrajectoryStoreClient::connect(config).await?;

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

By default, `TrajectoryStoreClientConfig::new(...)` runs `FORCE INSTALL` and `LOAD` for:

- `agent_runs` (`community`) — provides `CALL ingest_agent_run(...)` and manages `agent_runs.jobs` / `agent_runs.trials` migrations.
- `duck_schema` (`community`) — enables `schema_evolve` / `schema_rollback` for additional user-defined tables.
- `cache_httpfs` (`community`) — cached remote object storage access (`s3://`, `gs://`, `https://`, etc.).

Additional extensions can be appended with `TrajectoryStoreClientConfig::with_extension`, and `with_extension_install_mode(ExtensionInstallMode::LoadOnly)` disables `FORCE INSTALL` for offline environments.
