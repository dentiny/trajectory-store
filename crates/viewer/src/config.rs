use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser};
use duckdb_objclient::ClientConfig;
use duckdb_objclient::config::{DuckdbArgs, LogLevel, QuackClientArgs};

#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajectory-store-viewer",
    version,
    about = "Harbor-style Agent Trajectory Viewer backed by duckdb-objclient and Lance ATIF datasets"
)]
pub struct CliArgs {
    #[command(flatten)]
    pub server: ServerArgs,

    #[command(flatten)]
    pub catalog: CatalogArgs,

    #[command(flatten)]
    pub duckdb_client: DuckdbClientArgs,
}

/// HTTP server and frontend serving options.
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "Server")]
pub struct ServerArgs {
    /// Address to bind the HTTP server to.
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub listen: String,

    /// Run with built-in demo data (no duckdb-objserver required).
    #[arg(long, default_value_t = false)]
    pub demo: bool,

    /// Directory containing the built frontend assets (index.html, assets/).
    #[arg(long)]
    pub static_dir: Option<PathBuf>,
}

/// `agent_runs` catalog location inside DuckDB.
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "Catalog")]
pub struct CatalogArgs {
    /// DuckDB catalog name where `agent_runs` tables live on duckdb-objserver (empty for default).
    #[arg(long, default_value = "objdb")]
    pub catalog: String,

    /// DuckDB schema name containing `jobs` and `trials`.
    #[arg(long, default_value = "agent_runs")]
    pub schema: String,
}

impl CatalogArgs {
    pub fn validate(&self) -> Result<()> {
        if !self.catalog.is_empty() && !is_safe_ident(&self.catalog) {
            bail!("invalid catalog identifier: {}", self.catalog);
        }
        if !is_safe_ident(&self.schema) {
            bail!("invalid schema identifier: {}", self.schema);
        }
        Ok(())
    }

    pub fn table_ref(&self, table: &str) -> String {
        if self.catalog.is_empty() {
            format!("\"{}\".\"{table}\"", self.schema)
        } else {
            format!("\"{}\".\"{}\".\"{table}\"", self.catalog, self.schema)
        }
    }
}

/// DuckDB + Quack remote client connection options (`duckdb-objclient`).
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "DuckDB Client")]
pub struct DuckdbClientArgs {
    /// Remote Quack endpoint URI (e.g. "quack:127.0.0.1:9494").
    #[arg(long)]
    pub quack_endpoint: Option<String>,

    /// Local catalog alias for the attached remote server.
    #[arg(long, default_value = "remote")]
    pub quack_alias: String,

    /// Quack authentication token.
    #[arg(long)]
    pub quack_token: Option<String>,

    /// File containing the Quack authentication token.
    #[arg(long)]
    pub quack_token_file: Option<PathBuf>,

    /// Disable TLS for cluster-internal ClusterIP connections.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub quack_disable_ssl: bool,

    /// Route the full session to the remote server via `CONNECT <alias>;`.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub quack_connect: bool,

    /// Optional HEARTBEAT_TIMEOUT in seconds.
    #[arg(long)]
    pub quack_heartbeat_timeout: Option<u64>,

    /// Maximum concurrent QuackClient sessions in the pool.
    #[arg(long, default_value_t = 4)]
    pub quack_pool_size: usize,

    /// Path to the installed `duckdb` CLI binary.
    #[arg(long, default_value = "duckdb")]
    pub duckdb_bin: PathBuf,

    /// Optional DuckDB `extension_directory`.
    #[arg(long)]
    pub extension_dir: Option<PathBuf>,

    /// Run `FORCE INSTALL` before `LOAD` for the `quack` extension.
    #[arg(long, default_value_t = false)]
    pub install_extensions: bool,
}

impl DuckdbClientArgs {
    pub fn build_client_config(&self) -> Result<ClientConfig> {
        let endpoint = self.quack_endpoint.clone().ok_or_else(|| {
            anyhow::anyhow!("--quack-endpoint is required unless --demo is enabled")
        })?;

        let duckdb_args = DuckdbArgs {
            duckdb_bin: self.duckdb_bin.clone(),
            extension_dir: self.extension_dir.clone(),
            install_extensions: self.install_extensions,
        };
        let quack_args = QuackClientArgs {
            quack_endpoint: endpoint,
            quack_alias: self.quack_alias.clone(),
            quack_token: self.quack_token.clone(),
            quack_token_file: self.quack_token_file.clone(),
            quack_disable_ssl: self.quack_disable_ssl,
            quack_connect: self.quack_connect,
            quack_heartbeat_timeout: self.quack_heartbeat_timeout,
        };

        let session = duckdb_args.into_session_config();
        let quack = quack_args
            .into_attach_config()
            .context("invalid Quack client configuration")?;

        Ok(ClientConfig {
            log_level: LogLevel::Warn.into(),
            session,
            install_extensions: self.install_extensions,
            quack,
        })
    }
}

fn is_safe_ident(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
