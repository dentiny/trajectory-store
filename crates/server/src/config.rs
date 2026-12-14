use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use duckdb_objserver::config::{
    BackendKind, CacheHttpfsArgs, CliArgs as ObjServerCliArgs, DuckdbArgs as ObjServerDuckdbArgs,
    ObjectStorageArgs, ObservabilityArgs, QuackArgs as ObjServerQuackArgs, S3Args, S3AuthMode,
    ServerConfig,
};
use duckdb_util::{ExtensionInstallMode, ExtensionSpec};
use trajectory_store_viewer::config::{
    CatalogArgs, CliArgs as ViewerCliArgs, DuckdbClientArgs, ServerArgs,
};

pub const DEFAULT_LOCAL_DATA_DIR: &str = ".trajectory-store";
pub const DEFAULT_LOCAL_QUACK_TOKEN: &str = "local-dev-token";

/// Reusable CLI arguments for embedding `trajectory-store-server` as a subcommand in another CLI.
#[derive(Args, Debug, Clone)]
pub struct ServerRunArgs {
    #[command(flatten)]
    pub observability: ObservabilityArgs,

    #[command(subcommand)]
    pub command: ServerCommand,
}

/// Unified CLI entrypoint for `trajectory-store-server`.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajectory-store-server",
    version,
    about = "Unified trajectory-store server (local mode, embedded object-storage duckdb-objserver, or standalone viewer)"
)]
pub struct ServerCliArgs {
    #[command(flatten)]
    pub run: ServerRunArgs,
}

/// Top-level server operating mode.
#[derive(Subcommand, Debug, Clone)]
pub enum ServerCommand {
    /// Zero-config local mode: embedded `duckdb-objserver` backed by the local filesystem + web viewer.
    Local(Box<LocalArgs>),

    /// Embedded `duckdb-objserver` backed by object storage (`s3` / `local` / `memory`) + optional web viewer.
    Objstore(Box<ObjstoreArgs>),

    /// Standalone web viewer connecting to an external `duckdb-objserver` (or `--demo`).
    Viewer(Box<ViewerCliArgs>),
}

/// Resolved runtime parameters for an embedded `duckdb-objserver` run (`local` or `objstore`).
pub struct EmbeddedRunPlan {
    pub objserver_config: ServerConfig,
    pub viewer_args: Option<ViewerCliArgs>,
}

/// Arguments for `trajectory-store-server local`.
#[derive(Args, Debug, Clone)]
pub struct LocalArgs {
    /// Local directory storing the embedded DuckDB object-storage database
    /// (positional argument, defaults to `.trajectory-store`).
    #[arg(value_name = "DATA_DIR", conflicts_with = "data_dir_flag")]
    pub data_dir_pos: Option<PathBuf>,

    /// Local directory storing the embedded DuckDB object-storage database
    /// (flag form `--data-dir`, defaults to `.trajectory-store`).
    #[arg(long = "data-dir", value_name = "DATA_DIR")]
    pub data_dir_flag: Option<PathBuf>,

    /// Address to bind the web viewer HTTP server to.
    #[arg(long, default_value = "127.0.0.1:8080")]
    pub listen: String,

    /// Directory containing the built frontend assets (index.html, assets/).
    #[arg(long)]
    pub static_dir: Option<PathBuf>,

    /// Disable the web viewer HTTP server and run only the embedded DuckDB server.
    #[arg(long, default_value_t = false)]
    pub no_viewer: bool,

    /// Quack listen URI for the embedded `duckdb-objserver`.
    #[arg(long, default_value = "quack:127.0.0.1:9494")]
    pub quack_listen_uri: String,

    /// Quack authentication token for local clients.
    #[arg(long, default_value = DEFAULT_LOCAL_QUACK_TOKEN)]
    pub quack_token: String,

    #[command(flatten)]
    pub catalog: CatalogArgs,

    /// Path to the installed `duckdb` CLI binary.
    #[arg(long, default_value = "duckdb")]
    pub duckdb_bin: PathBuf,

    /// Optional DuckDB `extension_directory`.
    #[arg(long)]
    pub extension_dir: Option<PathBuf>,

    /// Run `FORCE INSTALL` before `LOAD` for extensions.
    #[arg(long, default_value_t = false)]
    pub install_extensions: bool,
}

impl LocalArgs {
    /// Return the effective local data directory (positional `DATA_DIR`, `--data-dir`, or `.trajectory-store`).
    pub fn resolved_data_dir(&self) -> PathBuf {
        self.data_dir_pos
            .clone()
            .or_else(|| self.data_dir_flag.clone())
            .unwrap_or_else(|| PathBuf::from(DEFAULT_LOCAL_DATA_DIR))
    }

    /// Resolve `local` subcommand arguments into an [`EmbeddedRunPlan`].
    pub fn into_run_plan(self, observability: ObservabilityArgs) -> Result<EmbeddedRunPlan> {
        self.catalog.validate()?;
        let data_dir = self.resolved_data_dir();

        let db_alias = if self.catalog.catalog.is_empty() {
            "objdb".to_owned()
        } else {
            self.catalog.catalog.clone()
        };

        let obj_cli = ObjServerCliArgs {
            duckdb: ObjServerDuckdbArgs {
                duckdb_bin: self.duckdb_bin.clone(),
                extension_dir: self.extension_dir.clone(),
                temp_dir: None,
                memory_limit: None,
                threads: None,
                install_extensions: self.install_extensions,
            },
            quack: ObjServerQuackArgs {
                quack_listen_uri: self.quack_listen_uri.clone(),
                quack_allow_other_hostname: false,
                quack_disable_ssl: true,
                quack_token: Some(self.quack_token.clone()),
                quack_token_file: None,
            },
            object_storage: ObjectStorageArgs {
                objfs_backend: BackendKind::Local,
                objfs_db_name: "main.db".to_owned(),
                objfs_db_alias: db_alias,
                objfs_local_root: data_dir,
                objfs_memory_cache_bytes: None,
                objfs_metadata_cache_bytes: None,
                objfs_cache_shards: None,
                objfs_persistent_cache_path: None,
                objfs_persistent_cache_bytes: None,
                objfs_checkpoint_interval_secs: 0,
            },
            s3: empty_s3_args(),
            cache_httpfs: empty_cache_httpfs_args(),
            observability,
        };
        let objserver_config =
            with_store_extensions(ServerConfig::from_cli(obj_cli)?, self.install_extensions);

        let viewer_args = (!self.no_viewer).then_some(ViewerCliArgs {
            server: ServerArgs {
                listen: self.listen,
                demo: false,
                static_dir: self.static_dir,
            },
            catalog: self.catalog,
            duckdb_client: DuckdbClientArgs {
                quack_endpoint: Some(self.quack_listen_uri),
                quack_alias: "remote".to_owned(),
                quack_token: Some(self.quack_token),
                quack_token_file: None,
                quack_disable_ssl: true,
                quack_connect: true,
                quack_heartbeat_timeout: None,
                quack_pool_size: 4,
                duckdb_bin: self.duckdb_bin,
                extension_dir: self.extension_dir,
                install_extensions: self.install_extensions,
            },
        });

        Ok(EmbeddedRunPlan {
            objserver_config,
            viewer_args,
        })
    }
}

/// Arguments for `trajectory-store-server objstore`.
#[derive(Args, Debug, Clone)]
pub struct ObjstoreArgs {
    /// Disable the web viewer HTTP server and run only the embedded `duckdb-objserver`.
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
}

impl ObjstoreArgs {
    /// Resolve `objstore` subcommand arguments into an [`EmbeddedRunPlan`].
    pub fn into_run_plan(self, observability: ObservabilityArgs) -> Result<EmbeddedRunPlan> {
        if self.server.demo {
            bail!("--demo is only supported under the `viewer` subcommand");
        }
        self.catalog.validate()?;

        let obj_cli = ObjServerCliArgs {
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
            object_storage: self.obj_store_backend.mount,
            s3: self.obj_store_backend.s3,
            cache_httpfs: self.cache_httpfs,
            observability,
        };
        let objserver_config = with_store_extensions(
            ServerConfig::from_cli(obj_cli)?,
            self.duckdb_client.install_extensions,
        );

        let mut duckdb_client = self.duckdb_client;
        if duckdb_client.quack_endpoint.is_none() {
            duckdb_client.quack_endpoint = Some(self.embedded.quack_listen_uri);
        }

        let viewer_args = (!self.no_viewer).then_some(ViewerCliArgs {
            server: self.server,
            catalog: self.catalog,
            duckdb_client,
        });

        Ok(EmbeddedRunPlan {
            objserver_config,
            viewer_args,
        })
    }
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

/// Embedded `duckdb-objserver` runtime options for the `objstore` subcommand.
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "Embedded DuckDB Server")]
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
}

fn with_store_extensions(mut cfg: ServerConfig, install_extensions: bool) -> ServerConfig {
    let mode = if install_extensions {
        ExtensionInstallMode::ForceInstall
    } else {
        ExtensionInstallMode::LoadOnly
    };
    let already_has_cache_httpfs = cfg
        .extension_specs()
        .iter()
        .any(|spec| spec.name == "cache_httpfs");
    if !already_has_cache_httpfs {
        cfg = cfg.with_extension(ExtensionSpec::community("cache_httpfs").install_mode(mode));
    }
    let escaped_alias = cfg.mount.attach_alias.replace('"', "\"\"");
    cfg.with_extension(ExtensionSpec::community("duck_schema").install_mode(mode))
        .with_extension(ExtensionSpec::community("agent_runs").install_mode(mode))
        .with_init_sql(format!("USE \"{escaped_alias}\";"))
        .with_init_sql("CALL migrate_agent_runs_schema();")
}

fn empty_s3_args() -> S3Args {
    S3Args {
        s3_bucket: None,
        s3_root: "duckdb_objfs".to_owned(),
        s3_region: None,
        s3_endpoint: None,
        s3_url_style: None,
        s3_auth: S3AuthMode::CredentialChain,
        s3_access_key_id: None,
        s3_access_key_id_file: None,
        s3_secret_access_key: None,
        s3_secret_access_key_file: None,
        s3_session_token: None,
        s3_session_token_file: None,
    }
}

fn empty_cache_httpfs_args() -> CacheHttpfsArgs {
    CacheHttpfsArgs {
        cache_httpfs_type: None,
        cache_httpfs_block_size: 524_288,
        cache_httpfs_max_in_mem_blocks: 256,
        cache_httpfs_directory: None,
        cache_httpfs_min_free_disk_bytes: 0,
    }
}
