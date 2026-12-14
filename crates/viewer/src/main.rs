use anyhow::Result;
use clap::Parser;
use tracing_subscriber::EnvFilter;

use trajectory_store_viewer::config::CliArgs;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("trajectory_store_viewer=info,tower_http=info")),
        )
        .init();

    let args = CliArgs::parse();
    trajectory_store_viewer::serve(args).await
}
