//! Rust client library for importing agent trajectories into DuckDB
//! (`duckdb_agent_runs`) and writing ATIF Lance datasets to object storage or
//! the local filesystem.
//!
//! # Example
//!
//! ```no_run
//! use trajectory_store_client::{
//!     ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
//!     TrajectoryStoreClientConfig,
//! };
//!
//! # async fn run(quack_cfg: ClientConfig) -> anyhow::Result<()> {
//! let client = TrajectoryStoreClient::connect(
//!     quack_cfg,
//!     QuackPoolConfig::default(),
//!     TrajectoryStoreClientConfig::default().with_catalog("objdb"),
//! )
//! .await?;
//!
//! let imported = client
//!     .import_trajectory(
//!         &ImportTrajectoryRequest::new("/data/jobs/my-job")
//!             .with_destination("/data/datasets/my-job"),
//!     )
//!     .await?;
//!
//! println!("{} trials ingested for {}", imported.trials_ingested, imported.job_id);
//! # Ok(())
//! # }
//! ```

pub mod client;
pub mod config;
pub mod ingest;

pub use client::TrajectoryStoreClient;
pub use config::{ExtensionSpec, TrajectoryStoreClientConfig};
pub use duckdb_objclient::{
    AsyncQuackClient, ClientConfig, ConnectionMode, QuackPoolConfig, SchemaEvolveRequest,
    SchemaRollbackRequest,
};
pub use ingest::{ImportTrajectoryRequest, ImportTrajectoryResult};
