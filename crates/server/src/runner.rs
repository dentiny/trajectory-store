use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use duckdb_objserver::admin;
use duckdb_objserver::runner::ObjServer;
use tokio::net::TcpListener;
use tokio::sync::watch;
use trajectory_store_client::{
    QuackPoolConfig, TrajectoryStoreClient, TrajectoryStoreClientConfig,
};

use crate::config::{EmbeddedRunPlan, ServerCliArgs, ServerCommand};

const PROCESS_POLL_INTERVAL: Duration = Duration::from_secs(1);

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
    let obj_cfg = plan.objserver_config;
    let admin_addr = obj_cfg.admin_listen_addr;
    let checkpoint_interval = obj_cfg.checkpoint_interval;

    let server = tokio::task::spawn_blocking(move || ObjServer::start(&obj_cfg))
        .await
        .context("duckdb-objserver startup task panicked")??;
    let shared = Arc::new(Mutex::new(Some(server)));

    let admin_handle = if let Some(addr) = admin_addr {
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("failed to bind admin HTTP listener on {addr}"))?;
        tracing::info!(%addr, "duckdb-objserver admin HTTP listening (/healthz, /metrics)");
        Some(tokio::spawn(admin::serve(listener, Arc::clone(&shared))))
    } else {
        None
    };

    let viewer_args = plan.viewer_args;

    if !plan.skip_init_extensions {
        init_store_extensions(&viewer_args).await?;
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut viewer_handle = if !plan.no_viewer {
        let mut rx = shutdown_rx.clone();
        Some(tokio::spawn(async move {
            trajectory_store_viewer::serve_with_shutdown(viewer_args, async move {
                let _ = rx.changed().await;
            })
            .await
        }))
    } else {
        None
    };

    let mut poll = tokio::time::interval(PROCESS_POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    poll.tick().await;

    let mut checkpoint_timer = checkpoint_interval.map(|d| {
        let mut t = tokio::time::interval(d);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        t
    });
    if let Some(timer) = checkpoint_timer.as_mut() {
        timer.tick().await;
    }

    let shutdown = wait_for_shutdown_signal();
    tokio::pin!(shutdown);

    let run_result: Result<()> = loop {
        tokio::select! {
            sig = &mut shutdown => {
                match sig {
                    Ok(name) => tracing::info!(signal = name, "received shutdown signal"),
                    Err(err) => break Err(err),
                }
                break Ok(());
            }
            viewer_res = join_viewer(viewer_handle.as_mut()) => {
                viewer_handle = None;
                match viewer_res {
                    Ok(Ok(())) => {
                        tracing::info!("trajectory-store-viewer exited");
                        break Ok(());
                    }
                    Ok(Err(err)) => break Err(err.context("trajectory-store-viewer failed")),
                    Err(err) => break Err(anyhow::anyhow!("trajectory-store-viewer task panicked: {err}")),
                }
            }
            _ = poll.tick() => {
                let exited = {
                    let mut guard = shared.lock().expect("server mutex poisoned");
                    match guard.as_mut() {
                        Some(srv) => srv.try_wait()?,
                        None => None,
                    }
                };
                if let Some(status) = exited {
                    break Err(anyhow::anyhow!(
                        "embedded duckdb-objserver process exited unexpectedly with status {status}"
                    ));
                }
            }
            _ = next_checkpoint_tick(checkpoint_timer.as_mut()) => {
                let shared_for_cp = Arc::clone(&shared);
                let cp_res = tokio::task::spawn_blocking(move || {
                    let mut guard = shared_for_cp.lock().expect("server mutex poisoned");
                    match guard.as_mut() {
                        Some(srv) => srv.checkpoint(),
                        None => Ok(()),
                    }
                })
                .await
                .context("periodic checkpoint task panicked")?;
                if let Err(err) = cp_res {
                    tracing::warn!(error = %err, "periodic checkpoint failed");
                } else {
                    tracing::info!("periodic checkpoint completed");
                }
            }
        }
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

    // 2. Stop admin HTTP listener.
    if let Some(handle) = admin_handle {
        handle.abort();
    }

    // 3. Gracefully shut down duckdb-objserver (quack_stop -> CHECKPOINT -> DETACH -> exit).
    let shutdown_res = tokio::task::spawn_blocking(move || {
        let server = shared.lock().expect("server mutex poisoned").take();
        if let Some(srv) = server {
            srv.shutdown()
        } else {
            Ok(())
        }
    })
    .await
    .context("duckdb-objserver shutdown task panicked")?;

    run_result?;
    shutdown_res
}

async fn init_store_extensions(
    viewer_args: &trajectory_store_viewer::config::CliArgs,
) -> Result<()> {
    let quack_cfg = viewer_args.duckdb_client.build_client_config()?;
    let mut store_cfg = TrajectoryStoreClientConfig::new(quack_cfg)
        .with_pool(QuackPoolConfig::default().with_max_size(1));
    if viewer_args.catalog.catalog.is_empty() {
        store_cfg = store_cfg.without_catalog();
    } else {
        store_cfg = store_cfg.with_catalog(viewer_args.catalog.catalog.clone());
    }

    tracing::info!(
        catalog = %viewer_args.catalog.catalog,
        "initializing agent_runs, duck_schema, and cache_httpfs on embedded duckdb-objserver"
    );
    let client = TrajectoryStoreClient::connect(store_cfg)
        .await
        .context("failed to initialize extensions on embedded duckdb-objserver")?;
    client.close().await?;
    Ok(())
}

async fn join_viewer(
    handle: Option<&mut tokio::task::JoinHandle<Result<()>>>,
) -> std::result::Result<Result<()>, tokio::task::JoinError> {
    match handle {
        Some(h) => h.await,
        None => std::future::pending().await,
    }
}

async fn next_checkpoint_tick(timer: Option<&mut tokio::time::Interval>) {
    match timer {
        Some(t) => {
            t.tick().await;
        }
        None => std::future::pending::<()>().await,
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
