use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args, Parser};
use duckdb_objserver::config::{
    CacheHttpfsArgs, CliArgs as ObjServerCliArgs, DuckdbArgs as ObjServerDuckdbArgs,
    ObjectStorageArgs, ObservabilityArgs, QuackArgs as ObjServerQuackArgs, ServerConfig, S3Args,
};
use trajectory_store_viewer::config::{
    CatalogArgs, CliArgs as ViewerCliArgs, DuckdbClientArgs, ServerArgs,
};

/// Unified CLI arguments for `trajectory-store-server`.
///
/// Can run the web viewer against an external `duckdb-objserver`, run an embedded
/// `duckdb-objserver` alongside the web viewer (`--with-duckdb-server`), or run only
/// the embedded `duckdb-objserver` (`--with-duckdb-server --no-viewer`).
#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajectory-store-server",
    version,
    about = "Unified trajectory-store server (optionally manages duckdb-objserver alongside the web viewer)"
)]
pub struct ServerCliArgs {
    /// Start and manage an embedded `duckdb-objserver` instance in this process.
    #[arg(long, default_value_t = false)]
    pub with_duckdb_server: bool,

    /// Disable the web viewer HTTP server (requires `--with-duckdb-server`).
    #[arg(long, default_value_t = false)]
    pub no_viewer: bool,

    #[command(flatten)]
    pub server: ServerArgs,

    #[command(flatten)]
    pub catalog: CatalogArgs,

    #[command(flatten)]
    pub duckdb_client: DuckdbClientArgs,

    #[command(flatten)]
    pub embedded: EmbeddedDuckdbArgs,

    #[command(flatten)]
    pub obj_store_backend: ObjStoreBackendConfig,

    #[command(flatten)]
    pub cache_httpfs: CacheHttpfsArgs,

    #[command(flatten)]
    pub observability: ObservabilityArgs,
}

/// Object-storage backend configuration for the embedded `duckdb-objserver` database
/// (`duckdb_object_storage` mount settings and S3 backend credentials when `--objfs-backend s3`).
#[derive(Args, Debug, Clone)]
pub struct ObjStoreBackendConfig {
    #[command(flatten)]
    pub mount: ObjectStorageArgs,

    #[command(flatten)]
    pub s3: S3Args,
}

/// Embedded `duckdb-objserver` runtime options (used when `--with-duckdb-server` is enabled).
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "Embedded DuckDB Server (--with-duckdb-server)")]
pub struct EmbeddedDuckdbArgs {
    /// Quack listen URI for the embedded `duckdb-objserver` (e.g. "quack:127.0.0.1:9494").
    #[arg(long, default_value = "quack:127.0.0.1:9494")]
    pub quack_listen_uri: String,

    /// Allow `quack_serve` to bind to non-local hostnames (e.g. `0.0.0.0`).
    #[arg(long, default_value_t = false, action = clap::ArgAction::Set)]
    pub quack_allow_other_hostname: bool,

    /// Optional DuckDB `temp_directory` for spilling on the embedded server.
    #[arg(long)]
    pub temp_dir: Option<PathBuf>,

    /// Optional DuckDB `memory_limit` on the embedded server (e.g. "2GB").
    #[arg(long)]
    pub memory_limit: Option<String>,

    /// Optional DuckDB worker thread count on the embedded server.
    #[arg(long)]
    pub threads: Option<usize>,

    /// Skip initializing `agent_runs` / `duck_schema` / `cache_httpfs` extensions on startup.
    #[arg(long, default_value_t = false)]
    pub skip_init_extensions: bool,
}

impl ServerCliArgs {
    /// Validate flag combinations.
    pub fn validate(&self) -> Result<()> {
        if self.no_viewer && !self.with_duckdb_server {
            bail!("--no-viewer requires --with-duckdb-server");
        }
        if self.server.demo && self.with_duckdb_server {
            bail!("--demo cannot be combined with --with-duckdb-server");
        }
        self.catalog.validate()?;
        Ok(())
    }

    /// Build the [`ServerConfig`] for the embedded `duckdb-objserver` instance.
    pub fn build_objserver_config(&self) -> Result<ServerConfig> {
        let cli = ObjServerCliArgs {
            duckdb: ObjServerDuckdbArgs {
                duckdb_bin: self.duckdb_client.duckdb_bin.clone(),
                extension_dir: self.duckdb_client.extension_dir.clone(),
                temp_dir: self.embedded.temp_dir.clone(),
                memory_limit: self.embedded.memory_limit.clone(),
                threads: self.embedded.threads,
                install_extensions: self.duckdb_client.install_extensions,
            },
            quack: ObjServerQuackArgs {
                quack_listen_uri: self.embedded.quack_listen_uri.clone(),
                quack_allow_other_hostname: self.embedded.quack_allow_other_hostname,
                quack_disable_ssl: self.duckdb_client.quack_disable_ssl,
                quack_token: self.duckdb_client.quack_token.clone(),
                quack_token_file: self.duckdb_client.quack_token_file.clone(),
            },
            object_storage: self.obj_store_backend.mount.clone(),
            s3: self.obj_store_backend.s3.clone(),
            cache_httpfs: self.cache_httpfs.clone(),
            observability: self.observability.clone(),
        };
        ServerConfig::from_cli(cli)
    }

    /// Build the [`ViewerCliArgs`] for `trajectory-store-viewer`, automatically wiring
    /// `--quack-endpoint` to the embedded server when `--with-duckdb-server` is enabled.
    pub fn build_viewer_args(&self, embedded_listen_uri: Option<&str>) -> ViewerCliArgs {
        let mut duckdb_client = self.duckdb_client.clone();
        if duckdb_client.quack_endpoint.is_none()
            && let Some(uri) = embedded_listen_uri
        {
            duckdb_client.quack_endpoint = Some(uri.to_owned());
        }
        ViewerCliArgs {
            server: self.server.clone(),
            catalog: self.catalog.clone(),
            duckdb_client,
        }
    }
}
