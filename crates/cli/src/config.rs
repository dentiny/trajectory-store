use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use duckdb_objclient::config::{DuckdbArgs, LogLevel, QuackClientArgs};
use trajectory_store_client::{
    ClientConfig, ExtensionInstallMode, ExtensionSpec, ImportTrajectoryRequest, QuackPoolConfig,
    TrajectoryFormat, TrajectoryStoreClientConfig,
};

/// CLI entrypoint for `trajectory-store-cli`.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "trajectory-store-cli",
    version,
    about = "CLI for importing agent trajectory directories into a running trajectory-store / duckdb-objserver"
)]
pub struct CliArgs {
    /// Log level for stderr diagnostics (`error`, `warn`, `info`, `debug`, `trace`).
    #[arg(long, global = true, default_value = "warn")]
    pub log_level: CliLogLevel,

    #[command(subcommand)]
    pub command: CliCommand,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliLogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl CliLogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }

    fn to_client_log_level(self) -> LogLevel {
        match self {
            Self::Error => LogLevel::Error,
            Self::Warn => LogLevel::Warn,
            Self::Info => LogLevel::Info,
            Self::Debug => LogLevel::Debug,
            Self::Trace => LogLevel::Trace,
        }
    }
}

/// Top-level CLI subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum CliCommand {
    /// Import one or more trajectory directories (or remote prefixes) into `duckdb-objserver`.
    Import(ImportArgs),

    /// Run `CALL migrate_agent_runs_schema();` against the target DuckDB catalog.
    MigrateSchema(ConnectionArgs),

    /// Verify connectivity to `duckdb-objserver`.
    Ping(ConnectionArgs),
}

/// Supported source trajectory formats.
#[derive(ValueEnum, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FormatArg {
    /// Harbor job directory layout (`config.json`, `result.json`, per-trial ATIF `trajectory.json`).
    #[default]
    Harbor,
}

impl From<FormatArg> for TrajectoryFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Harbor => TrajectoryFormat::Harbor,
        }
    }
}

/// Extension installation mode for `agent_runs` and `cache_httpfs`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallModeArg {
    /// Only run `LOAD <ext>;` (requires extensions to be pre-installed on the server).
    LoadOnly,
    /// Run `INSTALL <ext> FROM community; LOAD <ext>;`.
    Install,
    /// Run `FORCE INSTALL <ext> FROM community; LOAD <ext>;`.
    ForceInstall,
}

impl From<InstallModeArg> for ExtensionInstallMode {
    fn from(value: InstallModeArg) -> Self {
        match value {
            InstallModeArg::LoadOnly => ExtensionInstallMode::LoadOnly,
            InstallModeArg::Install => ExtensionInstallMode::Install,
            InstallModeArg::ForceInstall => ExtensionInstallMode::ForceInstall,
        }
    }
}

/// Arguments for `trajectory-store-cli import`.
#[derive(Args, Debug, Clone)]
pub struct ImportArgs {
    /// One or more local trajectory directories or remote prefixes (`s3://...`, `gs://...`).
    #[arg(value_name = "SOURCE", required = true)]
    pub sources: Vec<String>,

    /// Destination directory or remote prefix (`s3://...`, `gs://...`) for per-trial `.lance` datasets.
    #[arg(short = 'd', long = "destination", value_name = "DESTINATION")]
    pub destination: Option<String>,

    /// Source trajectory format.
    #[arg(short = 'f', long = "format", value_enum, default_value_t = FormatArg::Harbor)]
    pub format: FormatArg,

    /// Override `agent_runs_failure_cleanup` for this import (`true` or `false`).
    #[arg(long = "failure-cleanup")]
    pub failure_cleanup: Option<bool>,

    /// Do not resolve relative local paths to absolute paths before sending to the server.
    #[arg(long = "no-resolve-paths", default_value_t = false)]
    pub no_resolve_paths: bool,

    /// Continue importing remaining sources if one source fails.
    #[arg(long = "continue-on-error", default_value_t = false)]
    pub continue_on_error: bool,

    /// Emit machine-readable JSON output to stdout.
    #[arg(long = "json", default_value_t = false)]
    pub json: bool,

    #[command(flatten)]
    pub connection: ConnectionArgs,
}

impl ImportArgs {
    /// Build validated [`ImportTrajectoryRequest`] entries for all specified sources.
    pub fn build_requests(&self) -> Result<Vec<ImportTrajectoryRequest>> {
        let resolved_dest = match &self.destination {
            Some(dest) => Some(resolve_location(dest, !self.no_resolve_paths, false)?),
            None => None,
        };

        let mut requests = Vec::with_capacity(self.sources.len());
        for source in &self.sources {
            let resolved_source = resolve_location(source, !self.no_resolve_paths, true)?;
            let mut req =
                ImportTrajectoryRequest::new(resolved_source).with_format(self.format.into());
            if let Some(dest) = &resolved_dest {
                req = req.with_destination(dest.clone());
            }
            if let Some(cleanup) = self.failure_cleanup {
                req = req.with_failure_cleanup(cleanup);
            }
            // Validate SQL rendering upfront before connecting to the server.
            req.to_sql()
                .with_context(|| format!("invalid import parameters for source '{source}'"))?;
            requests.push(req);
        }
        Ok(requests)
    }
}

/// DuckDB + Quack remote server connection options (`duckdb-objclient`).
#[derive(Args, Debug, Clone)]
#[command(next_help_heading = "Server Connection")]
pub struct ConnectionArgs {
    /// Remote Quack endpoint URI (e.g. `quack:127.0.0.1:9494`).
    #[arg(long, default_value = "quack:127.0.0.1:9494")]
    pub quack_endpoint: String,

    /// Local catalog alias for the attached remote server.
    #[arg(long, default_value = "remote")]
    pub quack_alias: String,

    /// Quack authentication token.
    #[arg(long)]
    pub quack_token: Option<String>,

    /// File containing the Quack authentication token.
    #[arg(long)]
    pub quack_token_file: Option<PathBuf>,

    /// Disable TLS for Quack connections.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub quack_disable_ssl: bool,

    /// Route the full session to the remote server via `CONNECT <alias>;`.
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub quack_connect: bool,

    /// Optional HEARTBEAT_TIMEOUT in seconds.
    #[arg(long)]
    pub quack_heartbeat_timeout: Option<u64>,

    /// DuckDB catalog name where `agent_runs` tables live on `duckdb-objserver`
    /// (pass `""` to use the server's default catalog without issuing `USE`).
    #[arg(long, default_value = "objdb")]
    pub catalog: String,

    /// Path to the installed `duckdb` CLI binary.
    #[arg(long, default_value = "duckdb")]
    pub duckdb_bin: PathBuf,

    /// Optional DuckDB `extension_directory`.
    #[arg(long)]
    pub extension_dir: Option<PathBuf>,

    /// Run `FORCE INSTALL` before `LOAD` for extensions.
    #[arg(long, default_value_t = false)]
    pub install_extensions: bool,

    /// Override extension install mode for `agent_runs` and `cache_httpfs`
    /// (`load-only`, `install`, `force-install`). Defaults to `force-install` when
    /// `--install-extensions` is set, otherwise `load-only`.
    #[arg(long, value_enum)]
    pub extension_install_mode: Option<InstallModeArg>,
}

impl ConnectionArgs {
    /// Build a [`TrajectoryStoreClientConfig`] for connecting to `duckdb-objserver`.
    pub fn build_client_config(&self, log_level: CliLogLevel) -> Result<TrajectoryStoreClientConfig> {
        let duckdb_args = DuckdbArgs {
            duckdb_bin: self.duckdb_bin.clone(),
            extension_dir: self.extension_dir.clone(),
            install_extensions: self.install_extensions,
        };
        let quack_args = QuackClientArgs {
            quack_endpoint: self.quack_endpoint.clone(),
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

        let quack_cfg = ClientConfig {
            log_level: log_level.to_client_log_level().into(),
            session,
            install_extensions: self.install_extensions,
            quack,
        };

        let ext_mode = match self.extension_install_mode {
            Some(mode) => mode.into(),
            None if self.install_extensions => ExtensionInstallMode::ForceInstall,
            None => ExtensionInstallMode::LoadOnly,
        };

        let mut cfg = TrajectoryStoreClientConfig::new(quack_cfg)
            .with_pool(QuackPoolConfig::default().with_max_size(1))
            .with_extensions([
                ExtensionSpec::community("agent_runs").install_mode(ext_mode),
                ExtensionSpec::community("cache_httpfs").install_mode(ext_mode),
            ]);

        if self.catalog.is_empty() {
            cfg = cfg.without_catalog();
        } else {
            cfg = cfg.with_catalog(self.catalog.clone());
        }

        cfg.validate()?;
        Ok(cfg)
    }
}

/// Return true if `value` looks like a remote URI (e.g. `s3://`, `gs://`, `https://`).
pub fn is_remote_uri(value: &str) -> bool {
    value.contains("://")
}

/// Resolve a local filesystem path to an absolute path when `resolve_local` is enabled,
/// while leaving remote URIs (`s3://`, `gs://`, etc.) untouched.
///
/// When `verify_local_exists` is true and `resolve_local` is enabled, local paths are checked
/// for existence and canonicalized if possible so a remote/background `duckdb-objserver` with a
/// different working directory can locate the directory reliably.
pub fn resolve_location(
    raw: &str,
    resolve_local: bool,
    verify_local_exists: bool,
) -> Result<String> {
    if raw.trim().is_empty() {
        bail!("path or URI must not be empty");
    }
    if !resolve_local || is_remote_uri(raw) {
        return Ok(raw.to_owned());
    }

    let path = Path::new(raw);
    if verify_local_exists && !path.exists() {
        bail!("local trajectory source does not exist: {raw}");
    }

    let abs = if path.exists() {
        std::fs::canonicalize(path)
            .with_context(|| format!("failed to canonicalize path '{raw}'"))?
    } else if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to determine current working directory")?
            .join(path)
    };

    abs.to_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow::anyhow!("path is not valid UTF-8: {}", abs.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parse_import_defaults() {
        let cli = CliArgs::try_parse_from([
            "trajectory-store-cli",
            "import",
            "s3://my-bucket/jobs/job-1",
        ])
        .expect("parse cli");

        assert_eq!(cli.log_level, CliLogLevel::Warn);
        let CliCommand::Import(args) = cli.command else {
            panic!("expected import subcommand");
        };
        assert_eq!(args.sources, vec!["s3://my-bucket/jobs/job-1"]);
        assert_eq!(args.destination, None);
        assert_eq!(args.format, FormatArg::Harbor);
        assert_eq!(args.failure_cleanup, None);
        assert!(!args.json);
        assert!(!args.continue_on_error);
        assert_eq!(args.connection.quack_endpoint, "quack:127.0.0.1:9494");
        assert_eq!(args.connection.catalog, "objdb");
        assert!(!args.connection.install_extensions);
    }

    #[test]
    fn parse_import_with_all_flags() {
        let cli = CliArgs::try_parse_from([
            "trajectory-store-cli",
            "--log-level",
            "info",
            "import",
            "s3://bucket/jobs/a",
            "s3://bucket/jobs/b",
            "--destination",
            "s3://bucket/datasets",
            "--format",
            "harbor",
            "--failure-cleanup",
            "false",
            "--continue-on-error",
            "--json",
            "--quack-endpoint",
            "quack:10.0.0.5:9494",
            "--quack-token",
            "secret",
            "--quack-disable-ssl",
            "false",
            "--catalog",
            "",
            "--install-extensions",
        ])
        .expect("parse cli");

        assert_eq!(cli.log_level, CliLogLevel::Info);
        let CliCommand::Import(args) = cli.command else {
            panic!("expected import subcommand");
        };
        assert_eq!(args.sources, vec!["s3://bucket/jobs/a", "s3://bucket/jobs/b"]);
        assert_eq!(args.destination.as_deref(), Some("s3://bucket/datasets"));
        assert_eq!(args.failure_cleanup, Some(false));
        assert!(args.continue_on_error);
        assert!(args.json);
        assert_eq!(args.connection.quack_endpoint, "quack:10.0.0.5:9494");
        assert_eq!(args.connection.quack_token.as_deref(), Some("secret"));
        assert!(!args.connection.quack_disable_ssl);
        assert_eq!(args.connection.catalog, "");
        assert!(args.connection.install_extensions);

        let store_cfg = args
            .connection
            .build_client_config(cli.log_level)
            .expect("build client config");
        assert_eq!(store_cfg.pool.default_catalog, None);
        assert_eq!(store_cfg.pool.max_size, 1);
        assert_eq!(store_cfg.pool.extensions.len(), 2);
        assert!(store_cfg
            .pool
            .extensions
            .iter()
            .all(|e| e.install_mode == ExtensionInstallMode::ForceInstall));
    }

    #[test]
    fn resolve_location_handles_remote_and_local_paths() {
        assert_eq!(
            resolve_location("s3://bucket/jobs/run1", true, true).expect("remote uri"),
            "s3://bucket/jobs/run1"
        );
        assert_eq!(
            resolve_location("relative/path", false, true).expect("no-resolve"),
            "relative/path"
        );

        let tmp = TempDir::new().expect("tempdir");
        let resolved =
            resolve_location(tmp.path().to_str().unwrap(), true, true).expect("local exists");
        assert!(Path::new(&resolved).is_absolute());

        let missing = tmp.path().join("does-not-exist");
        assert!(resolve_location(missing.to_str().unwrap(), true, true).is_err());
        // Destination paths do not need to exist yet.
        let dest = resolve_location(missing.to_str().unwrap(), true, false).expect("missing dest");
        assert!(Path::new(&dest).is_absolute());
    }

    #[test]
    fn build_requests_renders_valid_sql() {
        let tmp = TempDir::new().expect("tempdir");
        let src = tmp.path().to_str().unwrap();
        let cli = CliArgs::try_parse_from([
            "trajectory-store-cli",
            "import",
            src,
            "--destination",
            "s3://bucket/datasets",
        ])
        .expect("parse");
        let CliCommand::Import(args) = cli.command else {
            panic!("expected import");
        };
        let reqs = args.build_requests().expect("build requests");
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            reqs[0].trajectory_destination.as_deref(),
            Some("s3://bucket/datasets")
        );
        assert!(reqs[0].to_sql().expect("sql").contains("CALL ingest_agent_run("));
    }
}
