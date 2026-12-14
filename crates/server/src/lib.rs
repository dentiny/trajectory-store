pub mod config;
pub mod runner;

pub use config::{LocalArgs, ObjstoreArgs, ServerCliArgs, ServerCommand, ServerRunArgs};
pub use runner::run;

use duckdb_objserver::config::ObservabilityArgs;
use tracing_subscriber::EnvFilter;

/// Initialize tracing with default filters for `trajectory-store-server` and its embedded services.
pub fn init_tracing(observability: &ObservabilityArgs) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            let level = format!("{:?}", observability.log_level).to_ascii_lowercase();
            EnvFilter::new(format!(
                "trajectory_store_server={level},trajectory_store_viewer={level},duckdb_objserver={level},tower_http=info"
            ))
        }))
        .try_init();
}
