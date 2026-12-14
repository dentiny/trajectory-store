mod config;
mod runner;

use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::config::CliArgs;

#[tokio::main]
async fn main() -> Result<()> {
    let args = CliArgs::parse();

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            let level = format!("{:?}", args.log_level).to_ascii_lowercase();
            EnvFilter::new(format!(
                "trajectory_store_cli={level},trajectory_store_client={level},duckdb_objclient={level}"
            ))
        }))
        .init();

    runner::run(args).await
}
