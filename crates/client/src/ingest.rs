use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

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

    /// Return `true` if either `source` or `trajectory_destination` references external
    /// remote storage (e.g. `s3://`, `gs://`, `gcs://`, `r2://`, `http://`, `https://`).
    pub fn uses_remote_storage(&self) -> bool {
        is_remote_uri(&self.source)
            || self
                .trajectory_destination
                .as_deref()
                .is_some_and(is_remote_uri)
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

fn is_remote_uri(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "s3" | "s3a" | "s3n" | "gs" | "gcs" | "r2" | "http" | "https"
    )
}

fn validate_str_arg(value: &str, field: &str) -> Result<()> {
    if value.is_empty() {
        bail!("{field} must not be empty");
    }
    if value.chars().any(char::is_control) {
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
        assert!(req.uses_remote_storage());
        let sql = req.to_sql().expect("render sql");
        assert_eq!(
            sql,
            "CALL ingest_agent_run('/data/jobs/o''reilly', trajectory_destination := 's3://bucket/datasets/o''reilly', format := 'harbor');"
        );
    }

    #[test]
    fn request_detects_gcs_and_other_remote_uris() {
        assert!(ImportTrajectoryRequest::new("gs://bucket/jobs/j1").uses_remote_storage());
        assert!(
            ImportTrajectoryRequest::new("/local/jobs/j1")
                .with_destination("gcs://bucket/datasets/j1")
                .uses_remote_storage()
        );
        assert!(ImportTrajectoryRequest::new("https://example.com/job").uses_remote_storage());
        assert!(!ImportTrajectoryRequest::new("/local/jobs/j1").uses_remote_storage());
    }

    #[test]
    fn request_to_sql_omits_optional_arguments() {
        let req = ImportTrajectoryRequest::new("/data/jobs/empty-job");
        assert!(!req.uses_remote_storage());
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
}
