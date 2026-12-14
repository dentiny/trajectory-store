mod config;
mod runner;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::config::ServerCliArgs;

#[tokio::main]
async fn main() -> Result<()> {
    let args = ServerCliArgs::parse();

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            let level = format!("{:?}", args.observability.log_level).to_ascii_lowercase();
            EnvFilter::new(format!(
                "trajectory_store_server={level},trajectory_store_viewer={level},duckdb_objserver={level},tower_http=info"
            ))
        }))
        .init();

    runner::run(args).await
}
