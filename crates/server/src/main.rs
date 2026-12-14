use anyhow::{Result, bail};
use clap::Parser;
use tracing_subscriber::EnvFilter;

use trajectory_store_viewer::config::{CatalogArgs, CliArgs as ViewerCliArgs, DuckdbClientArgs, ServerArgs};

#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajectory-store-server",
    version,
    about = "Unified trajectory-store server (optionally manages duckdb-objserver alongside the web viewer)"
)]
struct ServerCliArgs {
    /// Optionally spawn and manage a local `duckdb-objserver` instance alongside the viewer.
    #[arg(long, default_value_t = false)]
    with_duckdb_server: bool,

    #[command(flatten)]
    server: ServerArgs,

    #[command(flatten)]
    catalog: CatalogArgs,

    #[command(flatten)]
    duckdb_client: DuckdbClientArgs,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                EnvFilter::new(
                    "trajectory_store_server=info,trajectory_store_viewer=info,tower_http=info",
                )
            }),
        )
        .init();

    let args = ServerCliArgs::parse();

    if args.with_duckdb_server {
        bail!(
            "--with-duckdb-server is not yet implemented; start duckdb-objserver separately and pass --quack-endpoint"
        );
    }

    let viewer_args = ViewerCliArgs {
        server: args.server,
        catalog: args.catalog,
        duckdb_client: args.duckdb_client,
    };

    trajectory_store_viewer::serve(viewer_args).await
}
