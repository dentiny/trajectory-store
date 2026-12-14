use anyhow::Result;
use duckdb_objclient::{ClientConfig, QuackPoolConfig};
use duckdb_util::{
    ExtensionInstallMode, ExtensionSpec, install_and_load_sql, validate_non_empty,
};

/// Session-level DuckDB catalog and extension settings shared across pooled sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOptions {
    /// Target DuckDB catalog to `USE` before loading extensions and ingesting
    /// (defaults to `Some("objdb")`). Set to `None` to use the server's default catalog.
    pub catalog: Option<String>,

    /// DuckDB extensions to install and load on each session.
    /// Defaults to `agent_runs`, `duck_schema`, and `cache_httpfs` from `community`.
    pub extensions: Vec<ExtensionSpec>,

    /// Optional default for `SET agent_runs_failure_cleanup = <bool>;`.
    /// When `None`, the `agent_runs` extension default (`true`) applies.
    pub failure_cleanup: Option<bool>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            catalog: Some("objdb".to_owned()),
            extensions: vec![
                ExtensionSpec::community("agent_runs"),
                ExtensionSpec::community("duck_schema"),
                ExtensionSpec::community("cache_httpfs"),
            ],
            failure_cleanup: None,
        }
    }
}

impl SessionOptions {
    /// Validate catalog and extension specifications.
    pub fn validate(&self) -> Result<()> {
        if let Some(catalog) = &self.catalog {
            validate_non_empty(catalog, "catalog")?;
        }
        for ext in &self.extensions {
            install_and_load_sql(ext)?;
        }
        Ok(())
    }
}

/// Unified configuration for connecting [`crate::TrajectoryStoreClient`] to `duckdb-objserver`.
///
/// Combines `duckdb-objclient` connection settings (`quack`), connection pool settings (`pool`),
/// and trajectory store session options (`catalog`, `extensions`, `failure_cleanup`).
#[derive(Debug, Clone)]
pub struct TrajectoryStoreClientConfig {
    /// Remote `duckdb-objserver` Quack connection configuration.
    pub quack: ClientConfig,

    /// Connection pool settings for `AsyncQuackClient` (defaults to [`QuackPoolConfig::default()`]).
    pub pool: QuackPoolConfig,

    /// Session-level catalog, extension, and cleanup options.
    pub session: SessionOptions,
}

impl TrajectoryStoreClientConfig {
    /// Create a new client configuration from a `duckdb-objclient` [`ClientConfig`],
    /// using default pool settings and default extensions (`agent_runs`, `duck_schema`,
    /// `cache_httpfs`).
    pub fn new(quack: ClientConfig) -> Self {
        Self {
            quack,
            pool: QuackPoolConfig::default(),
            session: SessionOptions::default(),
        }
    }

    /// Override the connection pool configuration.
    pub fn with_pool(mut self, pool: QuackPoolConfig) -> Self {
        self.pool = pool;
        self
    }

    /// Target a specific DuckDB catalog (`USE "<catalog>";`).
    pub fn with_catalog(mut self, catalog: impl Into<String>) -> Self {
        self.session.catalog = Some(catalog.into());
        self
    }

    /// Use the remote DuckDB server's default catalog without issuing `USE`.
    pub fn without_catalog(mut self) -> Self {
        self.session.catalog = None;
        self
    }

    /// Append an additional DuckDB extension to load (deduplicated by name).
    pub fn with_extension(mut self, ext: ExtensionSpec) -> Self {
        if !self.session.extensions.iter().any(|e| e.name == ext.name) {
            self.session.extensions.push(ext);
        }
        self
    }

    /// Replace the configured extension list.
    pub fn with_extensions(mut self, extensions: impl IntoIterator<Item = ExtensionSpec>) -> Self {
        self.session.extensions = extensions.into_iter().collect();
        self
    }

    /// Set the [`ExtensionInstallMode`] (`ForceInstall`, `Install`, or `LoadOnly`)
    /// for all configured extensions.
    pub fn with_extension_install_mode(mut self, mode: ExtensionInstallMode) -> Self {
        for ext in &mut self.session.extensions {
            ext.install_mode = mode;
        }
        self
    }

    /// Set the default `agent_runs_failure_cleanup` session setting.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.session.failure_cleanup = Some(enabled);
        self
    }

    /// Validate catalog and extension specifications.
    pub fn validate(&self) -> Result<()> {
        self.session.validate()
    }
}
