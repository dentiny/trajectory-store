use std::fmt;

use anyhow::Result;
use duckdb_util::{sql_literal, validate_non_empty};
use serde::{Deserialize, Serialize};

/// Supported source trajectory formats for `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TrajectoryFormat {
    /// Harbor job directory layout (`config.json`, `result.json`, per-trial ATIF `trajectory.json`).
    #[default]
    Harbor,
}

impl TrajectoryFormat {
    /// Return the format identifier expected by `duckdb_agent_runs`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Harbor => "harbor",
        }
    }
}

impl fmt::Display for TrajectoryFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parameters for importing a job directory or prefix via `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryRequest {
    /// Local directory path or remote object-storage prefix (e.g. `s3://`, `gs://`)
    /// containing a Harbor job directory.
    pub source: String,

    /// Destination directory or remote prefix where per-trial `.lance` datasets are written.
    pub trajectory_destination: Option<String>,

    /// Source trajectory format (defaults to [`TrajectoryFormat::Harbor`]).
    #[serde(default)]
    pub format: TrajectoryFormat,

    /// Optional per-call override for `SET agent_runs_failure_cleanup = <bool>;`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_cleanup: Option<bool>,
}

impl ImportTrajectoryRequest {
    /// Create a new import request for `source` using [`TrajectoryFormat::Harbor`].
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            trajectory_destination: None,
            format: TrajectoryFormat::default(),
            failure_cleanup: None,
        }
    }

    /// Set the destination directory or remote prefix for per-trial `.lance` datasets.
    pub fn with_destination(mut self, destination: impl Into<String>) -> Self {
        self.trajectory_destination = Some(destination.into());
        self
    }

    /// Set the trajectory source format.
    pub fn with_format(mut self, format: TrajectoryFormat) -> Self {
        self.format = format;
        self
    }

    /// Override `agent_runs_failure_cleanup` for this import call.
    pub fn with_failure_cleanup(mut self, enabled: bool) -> Self {
        self.failure_cleanup = Some(enabled);
        self
    }

    /// Render the `CALL ingest_agent_run(...)` SQL statement.
    pub fn to_sql(&self) -> Result<String> {
        validate_non_empty(&self.source, "source")?;
        let mut args = vec![sql_literal(&self.source)];

        if let Some(dest) = &self.trajectory_destination {
            validate_non_empty(dest, "trajectory_destination")?;
            args.push(format!("trajectory_destination := {}", sql_literal(dest)));
        }

        args.push(format!("format := {}", sql_literal(self.format.as_str())));

        Ok(format!("CALL ingest_agent_run({});", args.join(", ")))
    }
}

/// Summary returned by `CALL ingest_agent_run(...)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportTrajectoryResult {
    pub job_id: String,
    pub job_name: String,
    /// Number of trials ingested (DuckDB JSON output may encode `BIGINT` as a string or integer).
    #[serde(deserialize_with = "deserialize_u64_or_str")]
    pub trials_ingested: u64,
}

fn deserialize_u64_or_str<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum U64OrStr {
        Int(u64),
        Str(String),
    }

    match U64OrStr::deserialize(deserializer)? {
        U64OrStr::Int(v) => Ok(v),
        U64OrStr::Str(s) => s.parse::<u64>().map_err(serde::de::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_json() {
        let req = ImportTrajectoryRequest::new("/data/jobs/my-job")
            .with_destination("/data/datasets/my-job")
            .with_format(TrajectoryFormat::Harbor)
            .with_failure_cleanup(false);
        let encoded = serde_json::to_string(&req).expect("serialize request");
        let decoded: ImportTrajectoryRequest =
            serde_json::from_str(&encoded).expect("deserialize request");
        assert_eq!(req, decoded);
    }

    #[test]
    fn request_to_sql_renders_all_parameters_and_escapes_quotes() {
        let req = ImportTrajectoryRequest::new("/data/jobs/o'reilly")
            .with_destination("gs://bucket/datasets/o'reilly")
            .with_format(TrajectoryFormat::Harbor);
        let sql = req.to_sql().expect("render sql");
        assert_eq!(
            sql,
            "CALL ingest_agent_run('/data/jobs/o''reilly', trajectory_destination := 'gs://bucket/datasets/o''reilly', format := 'harbor');"
        );
    }

    #[test]
    fn request_to_sql_uses_default_harbor_format() {
        let req = ImportTrajectoryRequest::new("/data/jobs/empty-job");
        assert_eq!(req.format, TrajectoryFormat::Harbor);
        let sql = req.to_sql().expect("render sql");
        assert_eq!(
            sql,
            "CALL ingest_agent_run('/data/jobs/empty-job', format := 'harbor');"
        );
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
