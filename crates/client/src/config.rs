use anyhow::{Result, bail};
use duckdb_objclient::{ClientConfig, QuackPoolConfig};
use serde::{Deserialize, Serialize};

/// A DuckDB extension to install (once per process when `install = true`) and load on
/// the remote server session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionSpec {
    /// Extension name (ASCII alphanumeric and `_`, e.g. `"agent_runs"`, `"duck_schema"`).
    pub name: String,
    /// Optional DuckDB extension repository (e.g. `Some("community")`).
    pub repository: Option<String>,
    /// When `true` (default), execute `FORCE INSTALL <name> [FROM <repo>]` once per process
    /// before `LOAD <name>`.
    pub install: bool,
}

impl ExtensionSpec {
    /// Core DuckDB extension loaded without a custom repository.
    pub fn core(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            repository: None,
            install: true,
        }
    }

    /// Community DuckDB extension (`FROM community`, e.g. `"agent_runs"`, `"duck_schema"`,
    /// `"cache_httpfs"`).
    pub fn community(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            repository: Some("community".to_owned()),
            install: true,
        }
    }

    /// Set whether `FORCE INSTALL` should run before `LOAD`.
    pub fn with_install(mut self, install: bool) -> Self {
        self.install = install;
        self
    }

    /// Render the `FORCE INSTALL` SQL statement for this extension.
    pub fn install_sql(&self) -> Result<String> {
        validate_ident(&self.name, "extension name")?;
        if let Some(repo) = &self.repository {
            validate_ident(repo, "extension repository")?;
            Ok(format!("FORCE INSTALL {} FROM {};", self.name, repo))
        } else {
            Ok(format!("FORCE INSTALL {};", self.name))
        }
    }

    /// Render the `LOAD` SQL statement for this extension.
    pub fn load_sql(&self) -> Result<String> {
        validate_ident(&self.name, "extension name")?;
        Ok(format!("LOAD {};", self.name))
    }

    /// Validate extension name and optional repository identifier.
    pub fn validate(&self) -> Result<()> {
        validate_ident(&self.name, "extension name")?;
        if let Some(repo) = &self.repository {
            validate_ident(repo, "extension repository")?;
        }
        Ok(())
    }
}

/// Session-level DuckDB catalog and extension settings shared across pooled sessions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionOptions {
    /// Target DuckDB catalog to `USE` before loading extensions and ingesting
    /// (defaults to `Some("objdb")`). Set to `None` to use the server's default catalog.
    pub catalog: Option<String>,

    /// DuckDB extensions to install (once per process) and load on each session.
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
    /// Validate catalog and extension identifiers.
    pub fn validate(&self) -> Result<()> {
        if let Some(catalog) = &self.catalog {
            validate_ident(catalog, "catalog")?;
        }
        for ext in &self.extensions {
            ext.validate()?;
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

    /// Toggle `FORCE INSTALL` before `LOAD` for all configured extensions.
    pub fn with_install_extensions(mut self, install: bool) -> Self {
        for ext in &mut self.session.extensions {
            ext.install = install;
        }
        self
    }

    /// Set the default `agent_runs_failure_cleanup` session setting.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.session.failure_cleanup = Some(enabled);
        self
    }

    /// Validate catalog and extension identifiers.
    pub fn validate(&self) -> Result<()> {
        self.session.validate()
    }
}

pub(crate) fn validate_ident(value: &str, field: &str) -> Result<()> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        bail!("invalid {field} identifier: {value:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_spec_renders_install_and_load_sql() {
        let ext = ExtensionSpec::community("agent_runs");
        assert!(ext.install);
        assert_eq!(
            ext.install_sql().unwrap(),
            "FORCE INSTALL agent_runs FROM community;"
        );
        assert_eq!(ext.load_sql().unwrap(), "LOAD agent_runs;");

        let core = ExtensionSpec::core("json").with_install(false);
        assert!(!core.install);
        assert_eq!(core.install_sql().unwrap(), "FORCE INSTALL json;");
        assert_eq!(core.load_sql().unwrap(), "LOAD json;");

        assert!(ExtensionSpec::core("bad;ext").validate().is_err());
    }

    #[test]
    fn default_session_options_include_agent_runs_duck_schema_and_cache_httpfs() {
        let opts = SessionOptions::default();
        assert!(opts.validate().is_ok());
        assert_eq!(opts.catalog.as_deref(), Some("objdb"));
        let names: Vec<&str> = opts.extensions.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["agent_runs", "duck_schema", "cache_httpfs"]);
    }

    #[test]
    fn session_options_rejects_invalid_catalog() {
        let opts = SessionOptions {
            catalog: Some("objdb; DROP TABLE x".to_owned()),
            ..SessionOptions::default()
        };
        assert!(opts.validate().is_err());
    }
}
