use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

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

/// Configuration for [`crate::TrajectoryStoreClient`].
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
