use anyhow::{Context, Result, bail};
use serde::Serialize;
use trajectory_store_client::{ImportTrajectoryResult, TrajectoryStoreClient};

use crate::config::{CliArgs, CliCommand, CliLogLevel, ConnectionArgs, ImportArgs};

/// Run `trajectory-store-cli` according to the selected subcommand.
pub async fn run(args: CliArgs) -> Result<()> {
    match args.command {
        CliCommand::Import(import_args) => run_import(import_args, args.log_level).await,
        CliCommand::MigrateSchema(conn_args) => run_migrate_schema(conn_args, args.log_level).await,
        CliCommand::Ping(conn_args) => run_ping(conn_args, args.log_level).await,
    }
}

async fn connect_client(
    conn: &ConnectionArgs,
    log_level: CliLogLevel,
) -> Result<TrajectoryStoreClient> {
    let config = conn.build_client_config(log_level)?;
    tracing::info!(
        endpoint = %conn.quack_endpoint,
        catalog = %conn.catalog,
        "connecting to duckdb-objserver"
    );
    TrajectoryStoreClient::connect(config)
        .await
        .with_context(|| format!("failed to connect to duckdb-objserver at {}", conn.quack_endpoint))
}

#[derive(Debug, Serialize)]
struct BatchItemOutcome {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<ImportTrajectoryResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn run_import(args: ImportArgs, log_level: CliLogLevel) -> Result<()> {
    let requests = args.build_requests()?;
    let client = connect_client(&args.connection, log_level).await?;

    let mut succeeded = Vec::new();
    let mut outcomes = Vec::with_capacity(requests.len());
    let mut failures = 0usize;

    for req in &requests {
        tracing::info!(
            source = %req.source,
            destination = ?req.trajectory_destination,
            format = %req.format,
            "importing trajectory source"
        );
        match client.import_trajectory(req).await {
            Ok(res) => {
                if !args.json {
                    println!(
                        "Imported {} -> job_id={} job_name={} trials_ingested={}",
                        req.source, res.job_id, res.job_name, res.trials_ingested
                    );
                }
                succeeded.push(res.clone());
                outcomes.push(BatchItemOutcome {
                    source: req.source.clone(),
                    result: Some(res),
                    error: None,
                });
            }
            Err(err) => {
                failures += 1;
                if !args.continue_on_error {
                    let _ = client.close().await;
                    return Err(err.context(format!("failed to import '{}'", req.source)));
                }
                eprintln!("Error importing {}: {err:#}", req.source);
                outcomes.push(BatchItemOutcome {
                    source: req.source.clone(),
                    result: None,
                    error: Some(format!("{err:#}")),
                });
            }
        }
    }

    client.close().await?;

    if args.json {
        if requests.len() == 1 && failures == 0 {
            println!("{}", serde_json::to_string_pretty(&succeeded[0])?);
        } else if failures == 0 {
            println!("{}", serde_json::to_string_pretty(&succeeded)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&outcomes)?);
        }
    }

    if failures > 0 {
        bail!("{failures} of {} trajectory import(s) failed", requests.len());
    }

    Ok(())
}

async fn run_migrate_schema(conn: ConnectionArgs, log_level: CliLogLevel) -> Result<()> {
    let client = connect_client(&conn, log_level).await?;
    let res = client.migrate_schema().await;
    let close_res = client.close().await;
    res?;
    close_res?;
    println!("Migrated agent_runs schema successfully.");
    Ok(())
}

async fn run_ping(conn: ConnectionArgs, log_level: CliLogLevel) -> Result<()> {
    let client = connect_client(&conn, log_level).await?;
    let res = client.ping().await;
    let close_res = client.close().await;
    res?;
    close_res?;
    println!("OK ({})", conn.quack_endpoint);
    Ok(())
}
