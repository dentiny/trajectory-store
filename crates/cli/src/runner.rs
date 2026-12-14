use anyhow::{Context, Result, bail};
use duckdb_objclient::config::LogLevel;
use serde::Serialize;
use trajectory_store_client::{ImportTrajectoryResult, TrajectoryStoreClient};

use crate::config::{CliArgs, CliCommand, ConnectionArgs, ImportArgs};

/// Run `trajectory-store-cli` according to the selected subcommand.
pub async fn run(args: CliArgs) -> Result<()> {
    match args.command {
        CliCommand::Import(import_args) => run_import(import_args, args.log_level).await,
        CliCommand::MigrateSchema(conn) => {
            let client = connect(&conn, args.log_level).await?;
            let res = client.migrate_schema().await;
            let close = client.close().await;
            res.and(close)?;
            println!("Migrated agent_runs schema successfully.");
            Ok(())
        }
        CliCommand::Ping(conn) => {
            let client = connect(&conn, args.log_level).await?;
            let res = client.ping().await;
            let close = client.close().await;
            res.and(close)?;
            println!("OK ({})", conn.quack.quack_endpoint);
            Ok(())
        }
    }
}

async fn connect(conn: &ConnectionArgs, log_level: LogLevel) -> Result<TrajectoryStoreClient> {
    let config = conn.build_client_config(log_level)?;
    tracing::info!(
        endpoint = %conn.quack.quack_endpoint,
        catalog = %conn.catalog,
        "connecting to duckdb-objserver"
    );
    TrajectoryStoreClient::connect(config)
        .await
        .with_context(|| format!("failed to connect to {}", conn.quack.quack_endpoint))
}

#[derive(Serialize)]
struct BatchOutcome {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<ImportTrajectoryResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn run_import(args: ImportArgs, log_level: LogLevel) -> Result<()> {
    let requests = args.build_requests()?;
    let client = connect(&args.connection, log_level).await?;
    let mut outcomes = Vec::with_capacity(requests.len());

    for req in &requests {
        tracing::info!(source = %req.source, destination = ?req.trajectory_destination, "importing trajectory");
        match client.import_trajectory(req).await {
            Ok(res) => {
                if !args.json {
                    println!(
                        "Imported {} -> job_id={} job_name={} trials_ingested={}",
                        req.source, res.job_id, res.job_name, res.trials_ingested
                    );
                }
                outcomes.push(BatchOutcome { source: req.source.clone(), result: Some(res), error: None });
            }
            Err(err) if !args.continue_on_error => {
                let _ = client.close().await;
                return Err(err.context(format!("failed to import '{}'", req.source)));
            }
            Err(err) => {
                eprintln!("Error importing {}: {err:#}", req.source);
                outcomes.push(BatchOutcome {
                    source: req.source.clone(),
                    result: None,
                    error: Some(format!("{err:#}")),
                });
            }
        }
    }

    client.close().await?;

    let failures = outcomes.iter().filter(|o| o.error.is_some()).count();
    if args.json {
        let out = if failures > 0 {
            serde_json::to_string_pretty(&outcomes)?
        } else if outcomes.len() == 1 {
            serde_json::to_string_pretty(outcomes[0].result.as_ref().unwrap())?
        } else {
            let results: Vec<_> = outcomes.iter().filter_map(|o| o.result.as_ref()).collect();
            serde_json::to_string_pretty(&results)?
        };
        println!("{out}");
    }

    if failures > 0 {
        bail!("{failures} of {} trajectory import(s) failed", requests.len());
    }
    Ok(())
}
