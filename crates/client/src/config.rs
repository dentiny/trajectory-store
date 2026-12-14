use anyhow::Result;
use duckdb_objclient::{ClientConfig, QuackPoolConfig};
use duckdb_util::{ExtensionInstallMode, ExtensionSpec, install_and_load_sql, validate_non_empty};

/// Unified configuration for connecting [`crate::TrajectoryStoreClient`] to `duckdb-objserver`.
///
/// Combines `duckdb-objclient` connection settings (`quack`), connection pool & session init
/// settings (`pool`), and optional default `agent_runs_failure_cleanup`.
#[derive(Debug, Clone)]
pub struct TrajectoryStoreClientConfig {
    /// Remote `duckdb-objserver` Quack connection configuration.
    pub quack: ClientConfig,

    /// Connection pool settings for `AsyncQuackClient`.
    /// Defaults to `default_catalog = "objdb"` and extensions `agent_runs`, `duck_schema`,
    /// `cache_httpfs` from `community`.
    pub pool: QuackPoolConfig,

    /// Optional default for `SET agent_runs_failure_cleanup = <bool>;`.
    /// When `None`, the `agent_runs` extension default (`true`) applies.
    pub failure_cleanup: Option<bool>,
}

impl TrajectoryStoreClientConfig {
    /// Create a new client configuration from a `duckdb-objclient` [`ClientConfig`],
    /// targeting catalog `"objdb"` with default extensions (`agent_runs`, `duck_schema`,
    /// `cache_httpfs`).
    pub fn new(quack: ClientConfig) -> Self {
        let pool = QuackPoolConfig::default()
            .with_default_catalog("objdb")
            .with_extensions([
                ExtensionSpec::community("agent_runs"),
                ExtensionSpec::community("duck_schema"),
                ExtensionSpec::community("cache_httpfs"),
            ]);
        Self {
            quack,
            pool,
            failure_cleanup: None,
        }
    }

    /// Override the connection pool configuration (preserves `default_catalog` and `extensions`
    /// from the existing pool when the supplied `pool` leaves them unset).
    pub fn with_pool(mut self, mut pool: QuackPoolConfig) -> Self {
        if pool.default_catalog.is_none() {
            pool.default_catalog = self.pool.default_catalog;
        }
        if pool.extensions.is_empty() {
            pool.extensions = self.pool.extensions;
        }
        self.pool = pool;
        self
    }

    /// Target a specific DuckDB catalog (`USE "<catalog>";`).
    pub fn with_catalog(mut self, catalog: impl Into<String>) -> Self {
        self.pool.default_catalog = Some(catalog.into());
        self
    }

    /// Use the remote DuckDB server's default catalog without issuing `USE`.
    pub fn without_catalog(mut self) -> Self {
        self.pool.default_catalog = None;
        self
    }

    /// Append an additional DuckDB extension to load (deduplicated by name).
    pub fn with_extension(mut self, ext: ExtensionSpec) -> Self {
        if !self.pool.extensions.iter().any(|e| e.name == ext.name) {
            self.pool.extensions.push(ext);
        }
        self
    }

    /// Replace the configured extension list.
    pub fn with_extensions(mut self, extensions: impl IntoIterator<Item = ExtensionSpec>) -> Self {
        self.pool.extensions = extensions.into_iter().collect();
        self
    }

    /// Set the [`ExtensionInstallMode`] (`ForceInstall`, `Install`, or `LoadOnly`)
    /// for all configured extensions.
    pub fn with_extension_install_mode(mut self, mode: ExtensionInstallMode) -> Self {
        for ext in &mut self.pool.extensions {
            ext.install_mode = mode;
        }
        self
    }

    /// Set the default `agent_runs_failure_cleanup` session setting.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.failure_cleanup = Some(enabled);
        self
    }

    /// Validate catalog and extension specifications.
    pub fn validate(&self) -> Result<()> {
        if let Some(catalog) = &self.pool.default_catalog {
            validate_non_empty(catalog, "catalog")?;
        }
        for ext in &self.pool.extensions {
            install_and_load_sql(ext)?;
        }
        Ok(())
    }
}
