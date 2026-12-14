pub mod catalog;
pub mod config;
pub mod demo;
#[cfg(feature = "embed-frontend")]
mod embedded;
pub mod lance_reader;
pub mod models;
pub mod routes;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use duckdb_objclient::{AsyncQuackClient, ConnectionMode, QuackPoolConfig};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::catalog::{CatalogBackend, QuackCatalog};
use crate::config::CliArgs;
use crate::demo::DemoCatalog;
use crate::models::AppInfo;
use crate::routes::{AppState, api_router};

/// Build the Axum router for the trajectory viewer API and optional static frontend.
pub fn build_router(state: Arc<AppState>, static_dir: Option<PathBuf>) -> Router {
    let mut app = Router::new()
        .nest("/api", api_router(state))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http());

    let static_dir = static_dir.or_else(discover_static_dir);
    if let Some(dir) = static_dir {
        let index_file = dir.join("index.html");
        tracing::info!(dir = %dir.display(), "serving frontend static assets from disk");
        app = app.fallback_service(
            ServeDir::new(&dir).not_found_service(ServeFile::new(index_file)),
        );
    } else {
        #[cfg(feature = "embed-frontend")]
        {
            tracing::info!("serving embedded frontend static assets");
            app = app.fallback(embedded::serve_embedded);
        }
        #[cfg(not(feature = "embed-frontend"))]
        {
            tracing::info!(
                "no built frontend directory found; API-only mode (use Vite dev server or build with --features embed-frontend)"
            );
        }
    }

    app
}

/// Connect to the configured catalog backend and run the viewer HTTP server until Ctrl+C.
pub async fn serve(args: CliArgs) -> Result<()> {
    serve_with_shutdown(args, shutdown_signal()).await
}

/// Connect to the configured catalog backend and run the viewer HTTP server until
/// `shutdown` completes.
pub async fn serve_with_shutdown<F>(args: CliArgs, shutdown: F) -> Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    args.catalog.validate()?;

    let (catalog, info): (Arc<dyn CatalogBackend>, AppInfo) = if args.server.demo {
        tracing::info!("starting trajectory-store-viewer in --demo mode");
        (
            Arc::new(DemoCatalog::new()),
            AppInfo {
                mode: "demo",
                catalog: args.catalog.catalog.clone(),
                schema: args.catalog.schema.clone(),
                endpoint: None,
            },
        )
    } else {
        let client_cfg = args.duckdb_client.build_client_config()?;
        let pool_cfg = QuackPoolConfig::default()
            .with_max_size(args.duckdb_client.quack_pool_size.max(1))
            .with_connection_mode(ConnectionMode::Eager);
        tracing::info!(
            endpoint = ?args.duckdb_client.quack_endpoint,
            catalog = %args.catalog.catalog,
            schema = %args.catalog.schema,
            "connecting to duckdb-objserver via duckdb-objclient"
        );
        let client = AsyncQuackClient::connect_with_pool(client_cfg, pool_cfg)
            .await
            .context("failed to connect to duckdb-objserver")?;
        let jobs_table = args.catalog.table_ref("jobs");
        let trials_table = args.catalog.table_ref("trials");
        (
            Arc::new(QuackCatalog::new(client, jobs_table, trials_table)),
            AppInfo {
                mode: "quack",
                catalog: args.catalog.catalog.clone(),
                schema: args.catalog.schema.clone(),
                endpoint: args.duckdb_client.quack_endpoint.clone(),
            },
        )
    };

    let state = Arc::new(AppState { info, catalog });
    let app = build_router(state, args.server.static_dir);

    let listener = tokio::net::TcpListener::bind(&args.server.listen)
        .await
        .with_context(|| format!("failed to bind to {}", args.server.listen))?;
    tracing::info!(
        "trajectory-store-viewer listening on http://{}",
        args.server.listen
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// Relative path from this crate (`crates/viewer`) to the built Vite frontend directory.
pub const FRONTEND_DIST_REL: &str = "../../frontend/dist";

/// Discover a built `frontend/dist` directory from the workspace layout or current directory.
pub fn discover_static_dir() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("frontend/dist"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join(FRONTEND_DIST_REL),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("index.html").is_file())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down trajectory-store-viewer");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_project_path_matches_repo_layout() {
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join(FRONTEND_DIST_REL);
        let frontend_dir = dist.parent().expect("frontend/dist has parent dir");
        assert!(
            frontend_dir.join("package.json").is_file(),
            "expected frontend/package.json at {}; update FRONTEND_DIST_REL and embedded.rs if the repo layout changed",
            frontend_dir.display()
        );
    }
}
