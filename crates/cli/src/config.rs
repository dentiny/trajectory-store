use std::path::Path;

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
    /// Log level for stderr diagnostics.
    #[arg(long, global = true, value_enum, default_value_t = LogLevel::Warn)]
    pub log_level: LogLevel,

    #[command(subcommand)]
    pub command: CliCommand,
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
    LoadOnly,
    Install,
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
    #[arg(short = 'd', long, value_name = "DESTINATION")]
    pub destination: Option<String>,

    /// Source trajectory format.
    #[arg(short = 'f', long, value_enum, default_value_t = FormatArg::Harbor)]
    pub format: FormatArg,

    /// Override `agent_runs_failure_cleanup` for this import (`true` or `false`).
    #[arg(long)]
    pub failure_cleanup: Option<bool>,

    /// Do not resolve relative local paths to absolute paths before sending to the server.
    #[arg(long, default_value_t = false)]
    pub no_resolve_paths: bool,

    /// Continue importing remaining sources if one source fails.
    #[arg(long, default_value_t = false)]
    pub continue_on_error: bool,

    /// Emit machine-readable JSON output to stdout.
    #[arg(long, default_value_t = false)]
    pub json: bool,

    #[command(flatten)]
    pub connection: ConnectionArgs,
}

impl ImportArgs {
    /// Build validated [`ImportTrajectoryRequest`] entries for all specified sources.
    pub fn build_requests(&self) -> Result<Vec<ImportTrajectoryRequest>> {
        let dest = self
            .destination
            .as_deref()
            .map(|d| resolve_location(d, !self.no_resolve_paths, false))
            .transpose()?;

        self.sources
            .iter()
            .map(|source| {
                let resolved = resolve_location(source, !self.no_resolve_paths, true)?;
                let mut req =
                    ImportTrajectoryRequest::new(resolved).with_format(self.format.into());
                if let Some(d) = &dest {
                    req = req.with_destination(d.clone());
                }
                if let Some(cleanup) = self.failure_cleanup {
                    req = req.with_failure_cleanup(cleanup);
                }
                req.to_sql()
                    .with_context(|| format!("invalid import parameters for source '{source}'"))?;
                Ok(req)
            })
            .collect()
    }
}

/// DuckDB + Quack remote server connection options (`duckdb-objclient`).
#[derive(Args, Debug, Clone)]
pub struct ConnectionArgs {
    #[command(flatten)]
    pub quack: QuackClientArgs,

    #[command(flatten)]
    pub duckdb: DuckdbArgs,

    /// DuckDB catalog name where `agent_runs` tables live on `duckdb-objserver`
    /// (pass `""` to use the server's default catalog without issuing `USE`).
    #[arg(long, default_value = "objdb")]
    pub catalog: String,

    /// Override extension install mode for `agent_runs` and `cache_httpfs`
    /// (defaults to `force-install` when `--install-extensions` is set, otherwise `load-only`).
    #[arg(long, value_enum)]
    pub extension_install_mode: Option<InstallModeArg>,
}

impl ConnectionArgs {
    /// Build a [`TrajectoryStoreClientConfig`] for connecting to `duckdb-objserver`.
    pub fn build_client_config(&self, log_level: LogLevel) -> Result<TrajectoryStoreClientConfig> {
        let install_extensions = self.duckdb.install_extensions;
        let quack_cfg = ClientConfig {
            log_level: log_level.into(),
            session: self.duckdb.clone().into_session_config(),
            install_extensions,
            quack: self
                .quack
                .clone()
                .into_attach_config()
                .context("invalid Quack client configuration")?,
        };

        let ext_mode = self.extension_install_mode.map(Into::into).unwrap_or(
            if install_extensions {
                ExtensionInstallMode::ForceInstall
            } else {
                ExtensionInstallMode::LoadOnly
            },
        );

        let mut cfg = TrajectoryStoreClientConfig::new(quack_cfg)
            .with_pool(QuackPoolConfig::default().with_max_size(1))
            .with_extensions([
                ExtensionSpec::community("agent_runs").install_mode(ext_mode),
                ExtensionSpec::community("cache_httpfs").install_mode(ext_mode),
            ]);
        cfg = if self.catalog.is_empty() {
            cfg.without_catalog()
        } else {
            cfg.with_catalog(self.catalog.clone())
        };
        cfg.validate()?;
        Ok(cfg)
    }
}

/// Resolve a local filesystem path to an absolute path when `resolve_local` is enabled,
/// while leaving remote URIs (`s3://`, `gs://`, etc.) untouched.
pub fn resolve_location(
    raw: &str,
    resolve_local: bool,
    verify_local_exists: bool,
) -> Result<String> {
    if raw.trim().is_empty() {
        bail!("path or URI must not be empty");
    }
    if !resolve_local || raw.contains("://") {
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
    fn parse_import_and_build_client_config() {
        let cli = CliArgs::try_parse_from([
            "trajectory-store-cli",
            "--log-level",
            "info",
            "import",
            "s3://bucket/jobs/a",
            "s3://bucket/jobs/b",
            "--destination",
            "s3://bucket/datasets",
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

        let CliCommand::Import(args) = cli.command else {
            panic!("expected import subcommand");
        };
        assert_eq!(args.sources, vec!["s3://bucket/jobs/a", "s3://bucket/jobs/b"]);
        assert_eq!(args.destination.as_deref(), Some("s3://bucket/datasets"));
        assert_eq!(args.failure_cleanup, Some(false));
        assert!(args.continue_on_error && args.json);

        let store_cfg = args
            .connection
            .build_client_config(cli.log_level)
            .expect("build client config");
        assert_eq!(store_cfg.pool.default_catalog, None);
        assert_eq!(store_cfg.pool.max_size, 1);
        assert!(store_cfg
            .pool
            .extensions
            .iter()
            .all(|e| e.install_mode == ExtensionInstallMode::ForceInstall));
    }

    #[test]
    fn resolve_location_and_build_requests() {
        assert_eq!(
            resolve_location("s3://bucket/jobs/run1", true, true).unwrap(),
            "s3://bucket/jobs/run1"
        );
        assert_eq!(
            resolve_location("relative/path", false, true).unwrap(),
            "relative/path"
        );

        let tmp = TempDir::new().unwrap();
        let src = tmp.path().to_str().unwrap();
        let missing = tmp.path().join("does-not-exist");
        assert!(resolve_location(missing.to_str().unwrap(), true, true).is_err());
        assert!(Path::new(&resolve_location(missing.to_str().unwrap(), true, false).unwrap()).is_absolute());

        let cli = CliArgs::try_parse_from([
            "trajectory-store-cli",
            "import",
            src,
            "--destination",
            "s3://bucket/datasets",
            "--quack-endpoint",
            "quack:127.0.0.1:9494",
            "--quack-token",
            "dev-token",
        ])
        .unwrap();
        let CliCommand::Import(args) = cli.command else {
            panic!("expected import");
        };
        let reqs = args.build_requests().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].to_sql().unwrap().contains("CALL ingest_agent_run("));
    }
}
