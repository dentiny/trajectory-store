//! Rust client library for importing agent trajectories into DuckDB
//! (`duckdb_agent_runs`) and writing ATIF Lance datasets to object storage or
//! the local filesystem.
//!
//! # Example
//!
//! ```no_run
//! use trajectory_store_client::{
//!     ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
//!     TrajectoryStoreClientConfig,
//! };
//!
//! # async fn run(quack_cfg: ClientConfig) -> anyhow::Result<()> {
//! let client = TrajectoryStoreClient::connect(
//!     quack_cfg,
//!     QuackPoolConfig::default(),
//!     TrajectoryStoreClientConfig::default().with_catalog("objdb"),
//! )
//! .await?;
//!
//! let imported = client
//!     .import_trajectory(
//!         &ImportTrajectoryRequest::new("/data/jobs/my-job")
//!             .with_destination("/data/datasets/my-job"),
//!     )
//!     .await?;
//!
//! println!("{} trials ingested for {}", imported.trials_ingested, imported.job_id);
//! # Ok(())
//! # }
//! ```

use anyhow::{Context, Result, bail};
use duckdb_objclient::QuackClient;
use serde::{Deserialize, Serialize};

pub use duckdb_objclient::{
    AsyncQuackClient, ClientConfig, ConnectionMode, QuackPoolConfig, SchemaEvolveRequest,
    SchemaRollbackRequest,
};

/// A DuckDB extension to install (optionally) and load on the remote server session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionSpec {
    /// Extension name (ASCII alphanumeric and `_`, e.g. `"agent_runs"`, `"duck_schema"`).
    pub name: String,
    /// Optional DuckDB extension repository (e.g. `Some("community")`).
    pub repository: Option<String>,
    /// When `true`, execute `FORCE INSTALL <name> [FROM <repo>]` before `LOAD <name>`.
    pub install: bool,
}

impl ExtensionSpec {
    /// Core DuckDB extension loaded without a custom repository (e.g. `"httpfs"`).
    pub fn core(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            repository: None,
            install: false,
        }
    }

    /// Community DuckDB extension (`FROM community`, e.g. `"agent_runs"`, `"duck_schema"`).
    pub fn community(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            repository: Some("community".to_owned()),
            install: false,
        }
    }

    /// Set whether `FORCE INSTALL` should run before `LOAD`.
    pub fn with_install(mut self, install: bool) -> Self {
        self.install = install;
        self
    }

    /// Render the SQL statement(s) to install (if enabled) and load this extension.
    pub fn to_sql(&self) -> Result<String> {
        validate_ident(&self.name, "extension name")?;
        let mut stmts = Vec::with_capacity(2);
        if self.install {
            if let Some(repo) = &self.repository {
                validate_ident(repo, "extension repository")?;
                stmts.push(format!("FORCE INSTALL {} FROM {};", self.name, repo));
            } else {
                stmts.push(format!("FORCE INSTALL {};", self.name));
            }
        }
        stmts.push(format!("LOAD {};", self.name));
        Ok(stmts.join("\n"))
    }
}

/// Configuration for [`TrajectoryStoreClient`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrajectoryStoreClientConfig {
    /// Target DuckDB catalog to `USE` before loading extensions and ingesting
    /// (defaults to `Some("objdb")`). Set to `None` to use the server's default catalog.
    pub catalog: Option<String>,

    /// DuckDB extensions to load on each session.
    /// Defaults to `agent_runs` and `duck_schema` from the `community` repository.
    pub extensions: Vec<ExtensionSpec>,

    /// Optional default for `SET agent_runs_failure_cleanup = <bool>;`.
    /// When `None`, the `agent_runs` extension default (`true`) applies.
    pub failure_cleanup: Option<bool>,
}

impl Default for TrajectoryStoreClientConfig {
    fn default() -> Self {
        Self {
            catalog: Some("objdb".to_owned()),
            extensions: vec![
                ExtensionSpec::community("agent_runs"),
                ExtensionSpec::community("duck_schema"),
            ],
            failure_cleanup: None,
        }
    }
}

impl TrajectoryStoreClientConfig {
    /// Target a specific DuckDB catalog (`USE "<catalog>";`).
    pub fn with_catalog(mut self, catalog: impl Into<String>) -> Self {
        self.catalog = Some(catalog.into());
        self
    }

    /// Use the remote DuckDB server's default catalog without issuing `USE`.
    pub fn without_catalog(mut self) -> Self {
        self.catalog = None;
        self
    }

    /// Append an additional DuckDB extension to load (deduplicated by name).
    pub fn with_extension(mut self, ext: ExtensionSpec) -> Self {
        if !self.extensions.iter().any(|e| e.name == ext.name) {
            self.extensions.push(ext);
        }
        self
    }

    /// Replace the configured extension list.
    pub fn with_extensions(mut self, extensions: impl IntoIterator<Item = ExtensionSpec>) -> Self {
        self.extensions = extensions.into_iter().collect();
        self
    }

    /// Toggle `FORCE INSTALL` before `LOAD` for all configured extensions.
    pub fn with_install_extensions(mut self, install: bool) -> Self {
        for ext in &mut self.extensions {
            ext.install = install;
        }
        self
    }

    /// Set the default `agent_runs_failure_cleanup` session setting.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.failure_cleanup = Some(enabled);
        self
    }

    /// Validate catalog and extension identifiers.
    pub fn validate(&self) -> Result<()> {
        if let Some(catalog) = &self.catalog {
            validate_ident(catalog, "catalog")?;
        }
        for ext in &self.extensions {
            ext.to_sql()?;
        }
        Ok(())
    }
}

/// Parameters for importing a job directory or prefix via `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryRequest {
    /// Local directory path or S3 prefix containing a Harbor job directory.
    pub source: String,

    /// Destination directory or S3 prefix where per-trial `.lance` datasets are written.
    pub trajectory_destination: Option<String>,

    /// Source trajectory format (defaults to `"harbor"` in `duckdb_agent_runs`).
    pub format: Option<String>,

    /// Optional per-call override for `SET agent_runs_failure_cleanup = <bool>;`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_cleanup: Option<bool>,
}

impl ImportTrajectoryRequest {
    /// Create a new import request for `source`.
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            trajectory_destination: None,
            format: None,
            failure_cleanup: None,
        }
    }

    /// Set the destination directory or S3 prefix for per-trial `.lance` datasets.
    pub fn with_destination(mut self, destination: impl Into<String>) -> Self {
        self.trajectory_destination = Some(destination.into());
        self
    }

    /// Set the trajectory source format (e.g. `"harbor"`).
    pub fn with_format(mut self, format: impl Into<String>) -> Self {
        self.format = Some(format.into());
        self
    }

    /// Override `agent_runs_failure_cleanup` for this import call.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.failure_cleanup = Some(enabled);
        self
    }

    /// Return `true` if either `source` or `trajectory_destination` uses an `s3://` URI.
    pub fn uses_s3(&self) -> bool {
        is_s3_uri(&self.source)
            || self
                .trajectory_destination
                .as_deref()
                .is_some_and(is_s3_uri)
    }

    /// Render the `CALL ingest_agent_run(...)` SQL statement.
    pub fn to_sql(&self) -> Result<String> {
        validate_str_arg(&self.source, "source")?;
        let mut args = vec![sql_string_literal(&self.source)];

        if let Some(dest) = &self.trajectory_destination {
            validate_str_arg(dest, "trajectory_destination")?;
            args.push(format!(
                "trajectory_destination := {}",
                sql_string_literal(dest)
            ));
        }

        if let Some(format) = &self.format {
            validate_str_arg(format, "format")?;
            args.push(format!("format := {}", sql_string_literal(format)));
        }

        Ok(format!("CALL ingest_agent_run({});", args.join(", ")))
    }
}

/// Summary returned by `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryResult {
    pub job_id: String,
    pub job_name: String,
    pub trials_ingested: u64,
}

/// Client for ingesting agent trajectories into a `duckdb-objserver` instance
/// with `duckdb_agent_runs` (and optionally `duck_schema`) loaded.
#[derive(Clone)]
pub struct TrajectoryStoreClient {
    client: AsyncQuackClient,
    config: TrajectoryStoreClientConfig,
}

impl TrajectoryStoreClient {
    /// Connect to `duckdb-objserver` and return a configured [`TrajectoryStoreClient`].
    ///
    /// When `pool_config.connection_mode` is [`ConnectionMode::Eager`], this also
    /// initializes the configured catalog and extensions immediately so missing
    /// extensions fail fast.
    pub async fn connect(
        quack_config: ClientConfig,
        pool_config: QuackPoolConfig,
        store_config: TrajectoryStoreClientConfig,
    ) -> Result<Self> {
        store_config.validate()?;
        let eager = pool_config.connection_mode == ConnectionMode::Eager;
        let client = AsyncQuackClient::connect_with_pool(quack_config, pool_config)
            .await
            .context("failed to connect to duckdb-objserver")?;
        let store = Self {
            client,
            config: store_config,
        };
        if eager {
            store.init_extensions().await?;
        }
        Ok(store)
    }

    /// Wrap an existing [`AsyncQuackClient`] with default [`TrajectoryStoreClientConfig`].
    pub fn new(client: AsyncQuackClient) -> Self {
        Self {
            client,
            config: TrajectoryStoreClientConfig::default(),
        }
    }

    /// Wrap an existing [`AsyncQuackClient`] with explicit [`TrajectoryStoreClientConfig`].
    pub fn from_client(
        client: AsyncQuackClient,
        config: TrajectoryStoreClientConfig,
    ) -> Result<Self> {
        config.validate()?;
        Ok(Self { client, config })
    }

    /// Borrow the underlying [`AsyncQuackClient`].
    pub fn quack_client(&self) -> &AsyncQuackClient {
        &self.client
    }

    /// Borrow the active [`TrajectoryStoreClientConfig`].
    pub fn config(&self) -> &TrajectoryStoreClientConfig {
        &self.config
    }

    /// Run `USE <catalog>` (if configured) and load all configured extensions on a session.
    pub async fn init_extensions(&self) -> Result<()> {
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| prepare_session(q, &cfg, false))
            .await
    }

    /// Import trajectories into DuckDB metadata (`agent_runs.jobs` / `agent_runs.trials`)
    /// and write ATIF Lance datasets to `trajectory_destination`.
    ///
    /// Runs inside a pinned DuckDB transaction so `duckdb_agent_runs` rolls back metadata
    /// and cleans up partial Lance datasets if ingestion fails.
    pub async fn import_trajectory(
        &self,
        request: &ImportTrajectoryRequest,
    ) -> Result<ImportTrajectoryResult> {
        let call_sql = request.to_sql()?;
        let needs_httpfs = request.uses_s3();
        let failure_cleanup = request.failure_cleanup.or(self.config.failure_cleanup);
        let cfg = self.config.clone();

        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, needs_httpfs)?;
                if let Some(enabled) = failure_cleanup {
                    q.execute(&format!("SET agent_runs_failure_cleanup = {enabled};"))
                        .context("failed to configure agent_runs_failure_cleanup")?;
                }
                q.with_transaction(|tx| {
                    let row: Option<ImportTrajectoryResult> = tx
                        .query_optional(&call_sql)
                        .context("failed to execute CALL ingest_agent_run")?;
                    row.ok_or_else(|| {
                        anyhow::anyhow!("CALL ingest_agent_run returned no summary row")
                    })
                })
            })
            .await
    }

    /// Apply a versioned schema evolution using the `duck_schema` extension.
    pub async fn schema_evolve(&self, req: SchemaEvolveRequest) -> Result<Vec<serde_json::Value>> {
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, false)?;
                q.schema_evolve(&req)
            })
            .await
    }

    /// Roll back one or more schema versions using the `duck_schema` extension.
    pub async fn schema_rollback(
        &self,
        req: SchemaRollbackRequest,
    ) -> Result<Vec<serde_json::Value>> {
        let cfg = self.config.clone();
        self.client
            .with_client(move |q| {
                prepare_session(q, &cfg, false)?;
                q.schema_rollback(&req)
            })
            .await
    }

    /// Run a lightweight connectivity check against `duckdb-objserver`.
    pub async fn ping(&self) -> Result<()> {
        self.client.ping().await
    }

    /// Close the underlying connection pool gracefully.
    pub async fn close(&self) -> Result<()> {
        self.client.close().await
    }
}

fn prepare_session(
    client: &mut QuackClient,
    config: &TrajectoryStoreClientConfig,
    ensure_httpfs: bool,
) -> Result<()> {
    if let Some(catalog) = &config.catalog {
        validate_ident(catalog, "catalog")?;
        client
            .execute(&format!("USE \"{catalog}\";"))
            .with_context(|| format!("failed to select catalog `{catalog}`"))?;
    }

    let mut has_httpfs = false;
    for ext in &config.extensions {
        if ext.name.eq_ignore_ascii_case("httpfs") {
            has_httpfs = true;
        }
        let sql = ext.to_sql()?;
        client
            .execute(&sql)
            .with_context(|| format!("failed to load DuckDB extension `{}`", ext.name))?;
    }

    if ensure_httpfs && !has_httpfs {
        let httpfs_sql = ExtensionSpec::core("httpfs").to_sql()?;
        client
            .execute(&httpfs_sql)
            .context("failed to load DuckDB extension `httpfs` for S3 trajectory URI")?;
    }

    Ok(())
}

fn is_s3_uri(value: &str) -> bool {
    value.starts_with("s3://") || value.starts_with("S3://")
}

fn validate_ident(value: &str, field: &str) -> Result<()> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        bail!("invalid {field} identifier: {value:?}");
    }
    Ok(())
}

fn validate_str_arg(value: &str, field: &str) -> Result<()> {
    if value.is_empty() {
        bail!("{field} must not be empty");
    }
    if value.chars().any(|c| c.is_control()) {
        bail!("{field} must not contain control characters");
    }
    Ok(())
}

fn sql_string_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_json() {
        let req = ImportTrajectoryRequest::new("/data/jobs/my-job")
            .with_destination("/data/datasets/my-job")
            .with_format("harbor")
            .with_failure_cleanup(false);
        let encoded = serde_json::to_string(&req).expect("serialize request");
        let decoded: ImportTrajectoryRequest =
            serde_json::from_str(&encoded).expect("deserialize request");
        assert_eq!(req, decoded);
    }

    #[test]
    fn request_to_sql_renders_all_parameters_and_escapes_quotes() {
        let req = ImportTrajectoryRequest::new("/data/jobs/o'reilly")
            .with_destination("s3://bucket/datasets/o'reilly")
            .with_format("harbor");
        assert!(req.uses_s3());
        let sql = req.to_sql().expect("render sql");
        assert_eq!(
            sql,
            "CALL ingest_agent_run('/data/jobs/o''reilly', trajectory_destination := 's3://bucket/datasets/o''reilly', format := 'harbor');"
        );
    }

    #[test]
    fn request_to_sql_omits_optional_arguments() {
        let req = ImportTrajectoryRequest::new("/data/jobs/empty-job");
        assert!(!req.uses_s3());
        let sql = req.to_sql().expect("render sql");
        assert_eq!(sql, "CALL ingest_agent_run('/data/jobs/empty-job');");
    }

    #[test]
    fn request_rejects_empty_or_control_chars() {
        assert!(ImportTrajectoryRequest::new("").to_sql().is_err());
        assert!(
            ImportTrajectoryRequest::new("/tmp/job\nDROP TABLE x")
                .to_sql()
                .is_err()
        );
        assert!(
            ImportTrajectoryRequest::new("/tmp/job")
                .with_destination("")
                .to_sql()
                .is_err()
        );
    }

    #[test]
    fn extension_spec_renders_load_and_optional_install() {
        assert_eq!(
            ExtensionSpec::community("agent_runs").to_sql().unwrap(),
            "LOAD agent_runs;"
        );
        assert_eq!(
            ExtensionSpec::community("agent_runs")
                .with_install(true)
                .to_sql()
                .unwrap(),
            "FORCE INSTALL agent_runs FROM community;\nLOAD agent_runs;"
        );
        assert_eq!(
            ExtensionSpec::core("httpfs")
                .with_install(true)
                .to_sql()
                .unwrap(),
            "FORCE INSTALL httpfs;\nLOAD httpfs;"
        );
        assert!(ExtensionSpec::core("bad;ext").to_sql().is_err());
    }

    #[test]
    fn default_config_includes_agent_runs_and_duck_schema() {
        let cfg = TrajectoryStoreClientConfig::default()
            .with_extension(ExtensionSpec::core("httpfs"))
            .with_extension(ExtensionSpec::community("agent_runs"));
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.catalog.as_deref(), Some("objdb"));
        let names: Vec<&str> = cfg.extensions.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["agent_runs", "duck_schema", "httpfs"]);
    }

    #[test]
    fn config_rejects_invalid_catalog() {
        let cfg = TrajectoryStoreClientConfig::default().with_catalog("objdb; DROP TABLE x");
        assert!(cfg.validate().is_err());
    }
}
