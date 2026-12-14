use anyhow::Result;
use clap::Parser;
use trajectory_store_server::{ServerCliArgs, init_tracing, run};

#[tokio::main]
async fn main() -> Result<()> {
    let args = ServerCliArgs::parse();
    init_tracing(&args.run.observability);
    run(args.run).await
}
