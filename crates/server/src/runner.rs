use anyhow::{Context, Result};
use duckdb_objserver::ManagedObjServer;
use tokio::sync::watch;

use crate::config::{EmbeddedRunPlan, ServerCliArgs, ServerCommand};

/// Run `trajectory-store-server` according to the selected subcommand.
pub async fn run(args: ServerCliArgs) -> Result<()> {
    match args.command {
        ServerCommand::Viewer(viewer_args) => trajectory_store_viewer::serve(*viewer_args).await,
        ServerCommand::Local(local_args) => {
            let data_dir = local_args.resolved_data_dir();
            let display_dir = std::env::current_dir()
                .map(|cwd| cwd.join(&data_dir))
                .unwrap_or_else(|_| data_dir.clone());
            tracing::info!(
                data_dir = %display_dir.display(),
                quack_listen_uri = %local_args.quack_listen_uri,
                quack_token = %local_args.quack_token,
                viewer_url = %format!("http://{}", local_args.listen),
                "starting trajectory-store-server in local mode"
            );
            let plan = local_args.into_run_plan(args.observability)?;
            run_embedded(plan).await
        }
        ServerCommand::Objstore(objstore_args) => {
            let plan = objstore_args.into_run_plan(args.observability)?;
            run_embedded(plan).await
        }
    }
}

async fn run_embedded(plan: EmbeddedRunPlan) -> Result<()> {
    let mut objserver = ManagedObjServer::start(plan.objserver_config)
        .await
        .context("failed to start embedded duckdb-objserver")?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut viewer_handle = plan.viewer_args.map(|viewer_args| {
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            trajectory_store_viewer::serve_with_shutdown(viewer_args, async move {
                let _ = rx.changed().await;
            })
            .await
        })
    });

    let shutdown = wait_for_shutdown_signal();
    tokio::pin!(shutdown);

    let run_result: Result<()> = tokio::select! {
        sig = &mut shutdown => {
            match sig {
                Ok(name) => {
                    tracing::info!(signal = name, "received shutdown signal");
                    Ok(())
                }
                Err(err) => Err(err),
            }
        }
        viewer_res = join_viewer(viewer_handle.as_mut()) => {
            viewer_handle = None;
            match viewer_res {
                Ok(Ok(())) => {
                    tracing::info!("trajectory-store-viewer exited");
                    Ok(())
                }
                Ok(Err(err)) => Err(err.context("trajectory-store-viewer failed")),
                Err(err) => Err(anyhow::anyhow!("trajectory-store-viewer task panicked: {err}")),
            }
        }
        obj_res = objserver.wait_exit() => obj_res,
    };

    // 1. Stop the web viewer first so in-flight HTTP queries finish before DuckDB shuts down.
    let _ = shutdown_tx.send(true);
    let _ = shutdown_rx.borrow();
    if let Some(handle) = viewer_handle {
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "trajectory-store-viewer shutdown error"),
            Err(err) => tracing::warn!(error = %err, "trajectory-store-viewer task join error"),
        }
    }

    // 2. Gracefully shut down embedded duckdb-objserver (stop_quack -> CHECKPOINT -> DETACH -> exit).
    let shutdown_res = objserver.shutdown().await;

    run_result?;
    shutdown_res
}

async fn join_viewer(
    handle: Option<&mut tokio::task::JoinHandle<Result<()>>>,
) -> std::result::Result<Result<()>, tokio::task::JoinError> {
    match handle {
        Some(h) => h.await,
        None => std::future::pending().await,
    }
}

#[cfg(unix)]
async fn wait_for_shutdown_signal() -> Result<&'static str> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut sigterm =
        signal(SignalKind::terminate()).context("failed to register SIGTERM handler")?;

    tokio::select! {
        res = tokio::signal::ctrl_c() => {
            res.context("failed to listen for SIGINT")?;
            Ok("SIGINT")
        }
        _ = sigterm.recv() => {
            Ok("SIGTERM")
        }
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() -> Result<&'static str> {
    tokio::signal::ctrl_c()
        .await
        .context("failed to listen for Ctrl-C")?;
    Ok("SIGINT")
}
