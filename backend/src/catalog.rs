use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use async_trait::async_trait;
use duckdb_objclient::{AsyncQuackClient, SqlParam};
use serde_json::{Value, json};

use crate::lance_reader::{LoadedAtif, MediaBytes};
use crate::models::{
    CatalogFilter, FilterOption, FiltersMap, JobDetail, JobSummary, Page, ResultMetric,
    TaskSummary, TrialSummary,
};

#[async_trait]
pub trait CatalogBackend: Send + Sync {
    async fn list_jobs(&self, filter: &CatalogFilter) -> Result<Page<JobSummary>>;
    async fn job_filters(&self) -> Result<FiltersMap>;
    async fn get_job(&self, job_id: &str) -> Result<Option<JobDetail>>;
    async fn list_tasks(&self, job_id: &str, filter: &CatalogFilter) -> Result<Page<TaskSummary>>;
    async fn task_filters(&self, job_id: &str) -> Result<FiltersMap>;
    async fn list_trials(&self, filter: &CatalogFilter) -> Result<Page<TrialSummary>>;
    async fn get_trial(&self, trial_id: &str) -> Result<Option<TrialSummary>>;
    async fn trial_neighbors(
        &self,
        job_id: &str,
        trial_id: &str,
    ) -> Result<(Option<String>, Option<String>, usize, usize)>;

    /// Optional demo override for reading ATIF trajectories without a Lance dataset on disk.
    async fn read_demo_trajectory(&self, _trial_id: &str) -> Result<Option<LoadedAtif>> {
        Ok(None)
    }

    async fn read_demo_raw_json(&self, _trial_id: &str) -> Result<Option<String>> {
        Ok(None)
    }

    async fn read_demo_media(&self, _trial_id: &str) -> Result<Option<MediaBytes>> {
        Ok(None)
    }
}

/// Live backend querying `agent_runs.jobs` and `agent_runs.trials` on `duckdb-objserver`
/// via `duckdb-objclient::AsyncQuackClient`.
pub struct QuackCatalog {
    client: AsyncQuackClient,
    jobs_table: String,
    trials_table: String,
}

const TRIAL_SUMMARIES_SQL: &str = include_str!("../sql/trial_summaries.sql");
const JOB_SUMMARIES_SQL: &str = include_str!("../sql/job_summaries.sql");
const LIST_TASKS_SQL: &str = include_str!("../sql/list_tasks.sql");

impl QuackCatalog {
    pub fn new(client: AsyncQuackClient, jobs_table: String, trials_table: String) -> Self {
        Self {
            client,
            jobs_table,
            trials_table,
        }
    }

    /// Reusable CTE that reproduces `agent_runs.trial_summaries` without relying on remote search_path.
    fn trial_summaries_cte(&self) -> String {
        TRIAL_SUMMARIES_SQL
            .replace("{{jobs_table}}", &self.jobs_table)
            .replace("{{trials_table}}", &self.trials_table)
    }

    fn job_summaries_cte(&self) -> String {
        format!(
            "{},\n{}",
            self.trial_summaries_cte(),
            JOB_SUMMARIES_SQL.replace("{{jobs_table}}", &self.jobs_table)
        )
    }
}

fn push_string_list_filter(
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlParam>,
    column: &str,
    values: &[Option<String>],
    is_array_col: bool,
) {
    if values.is_empty() {
        return;
    }
    let mut parts = Vec::new();
    for v in values {
        match v {
            None => {
                if is_array_col {
                    parts.push(format!("len({column}) = 0"));
                } else {
                    parts.push(format!("{column} IS NULL"));
                }
            }
            Some(s) => {
                params.push(SqlParam::from(s.clone()));
                let idx = params.len();
                if is_array_col {
                    parts.push(format!("list_contains({column}, ${idx})"));
                } else {
                    parts.push(format!("{column} = ${idx}"));
                }
            }
        }
    }
    clauses.push(format!("({})", parts.join(" OR ")));
}

fn push_date_filter(clauses: &mut Vec<String>, col: &str, dates: &[String]) {
    if dates.is_empty() {
        return;
    }
    let mut parts = Vec::new();
    for d in dates {
        match d.as_str() {
            "today" => parts.push(format!("{col} >= now() - INTERVAL 1 DAY")),
            "week" => parts.push(format!("{col} >= now() - INTERVAL 7 DAY")),
            "month" => parts.push(format!("{col} >= now() - INTERVAL 30 DAY")),
            _ => {}
        }
    }
    if !parts.is_empty() {
        clauses.push(format!("({})", parts.join(" OR ")));
    }
}

fn parse_evals_metrics(evals_json: Option<&str>) -> Vec<ResultMetric> {
    let Some(raw) = evals_json else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (group, eval_val) in map {
        if let Some(metrics) = eval_val.get("metrics").and_then(Value::as_array) {
            for m in metrics {
                if let Some(obj) = m.as_object() {
                    for (k, v) in obj {
                        out.push(ResultMetric {
                            group: group.clone(),
                            metric: k.clone(),
                            value: v.clone(),
                        });
                    }
                }
            }
        }
    }
    out
}

fn value_str_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn row_to_job_summary(row: &Value) -> JobSummary {
    JobSummary {
        job_id: row["job_id"].as_str().unwrap_or_default().to_owned(),
        job_name: row["job_name"].as_str().unwrap_or_default().to_owned(),
        status: row["status"].as_str().unwrap_or("unknown").to_owned(),
        metadata_status: row["metadata_status"]
            .as_str()
            .unwrap_or("partial")
            .to_owned(),
        source_uri: row["source_uri"].as_str().map(ToOwned::to_owned),
        datasets: value_str_vec(row.get("datasets")),
        agents: value_str_vec(row.get("agents")),
        providers: value_str_vec(row.get("providers")),
        models: value_str_vec(row.get("models")),
        result_metrics: parse_evals_metrics(row["evals_json"].as_str()),
        n_total_trials: row["n_total_trials"].as_i64(),
        n_completed_trials: row["n_completed_trials"].as_i64(),
        n_errored_trials: row["n_errored_trials"].as_i64(),
        total_input_tokens: row["total_input_tokens"].as_i64(),
        total_cached_input_tokens: row["total_cached_input_tokens"].as_i64(),
        cache_input_rate: row["cache_input_rate"].as_f64(),
        cache_reporting_trials: row["cache_reporting_trials"].as_i64(),
        cache_total_trials: row["cache_total_trials"].as_i64(),
        total_output_tokens: row["total_output_tokens"].as_i64(),
        cost_usd: row["cost_usd"].as_f64(),
        started_at: row["started_at"].as_str().map(ToOwned::to_owned),
        finished_at: row["finished_at"].as_str().map(ToOwned::to_owned),
        duration_ms: row["duration_ms"].as_f64(),
        environment_type: row["environment_type"].as_str().map(ToOwned::to_owned),
    }
}

fn row_to_trial_summary(row: &Value) -> TrialSummary {
    TrialSummary {
        trial_id: row["trial_id"].as_str().unwrap_or_default().to_owned(),
        job_id: row["job_id"].as_str().unwrap_or_default().to_owned(),
        job_name: row["job_name"].as_str().unwrap_or_default().to_owned(),
        trial_name: row["trial_name"].as_str().unwrap_or_default().to_owned(),
        task_name: row["task_name"].as_str().map(ToOwned::to_owned),
        source: row["source"].as_str().map(ToOwned::to_owned),
        agent_name: row["agent_name"].as_str().map(ToOwned::to_owned),
        model_provider: row["model_provider"].as_str().map(ToOwned::to_owned),
        model_name: row["model_name"].as_str().map(ToOwned::to_owned),
        metadata_status: row["metadata_status"]
            .as_str()
            .unwrap_or("partial")
            .to_owned(),
        reward: row["reward"].as_f64(),
        duration_ms: row["duration_ms"].as_f64(),
        started_at: row["started_at"].as_str().map(ToOwned::to_owned),
        finished_at: row["finished_at"].as_str().map(ToOwned::to_owned),
        input_tokens: row["input_tokens"].as_i64(),
        cached_input_tokens: row["cached_input_tokens"].as_i64(),
        cache_input_rate: row["cache_input_rate"].as_f64(),
        output_tokens: row["output_tokens"].as_i64(),
        cost_usd: row["cost_usd"].as_f64(),
        exception_type: row["exception_type"].as_str().map(ToOwned::to_owned),
        dataset_uri: row["dataset_uri"].as_str().unwrap_or_default().to_owned(),
        source_uri: row["source_uri"].as_str().map(ToOwned::to_owned),
    }
}

fn row_to_task_summary(row: &Value) -> TaskSummary {
    TaskSummary {
        task_name: row["task_name"].as_str().map(ToOwned::to_owned),
        source: row["source"].as_str().map(ToOwned::to_owned),
        agent_name: row["agent_name"].as_str().map(ToOwned::to_owned),
        model_provider: row["model_provider"].as_str().map(ToOwned::to_owned),
        model_name: row["model_name"].as_str().map(ToOwned::to_owned),
        n_trials: row["n_trials"].as_i64().unwrap_or(0),
        n_completed: row["n_completed"].as_i64(),
        n_errors: row["n_errors"].as_i64(),
        avg_reward: row["avg_reward"].as_f64(),
        avg_duration_ms: row["avg_duration_ms"].as_f64(),
        avg_input_tokens: row["avg_input_tokens"].as_f64(),
        avg_cached_input_tokens: row["avg_cached_input_tokens"].as_f64(),
        cache_input_rate: row["cache_input_rate"].as_f64(),
        cache_reporting_trials: row["cache_reporting_trials"].as_i64(),
        avg_output_tokens: row["avg_output_tokens"].as_f64(),
        avg_cost_usd: row["avg_cost_usd"].as_f64(),
        exception_types: value_str_vec(row.get("exception_types")),
    }
}

#[async_trait]
impl CatalogBackend for QuackCatalog {
    async fn list_jobs(&self, filter: &CatalogFilter) -> Result<Page<JobSummary>> {
        let mut clauses = Vec::new();
        let mut params = Vec::new();
        if let Some(q) = &filter.q {
            if !q.trim().is_empty() {
                params.push(SqlParam::from(format!("%{}%", q.trim().to_lowercase())));
                let idx = params.len();
                clauses.push(format!(
                    "(lower(job_name) LIKE ${idx} OR lower(job_id) LIKE ${idx})"
                ));
            }
        }
        push_string_list_filter(&mut clauses, &mut params, "agents", &filter.agents, true);
        push_string_list_filter(
            &mut clauses,
            &mut params,
            "providers",
            &filter.providers,
            true,
        );
        push_string_list_filter(&mut clauses, &mut params, "models", &filter.models, true);
        push_date_filter(&mut clauses, "started_at_ts", &filter.dates);

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };

        let sort_col = match filter.sort_by.as_deref() {
            Some("job_name") => "job_name",
            Some("status") => "status",
            Some("n_total_trials") => "n_total_trials",
            Some("n_errored_trials") => "n_errored_trials",
            Some("total_input_tokens") => "total_input_tokens",
            Some("total_cached_input_tokens") => "total_cached_input_tokens",
            Some("cache_input_rate") => "cache_input_rate",
            Some("total_output_tokens") => "total_output_tokens",
            Some("cost_usd") => "cost_usd",
            Some("duration_ms") => "duration_ms",
            Some("environment_type") => "environment_type",
            _ => "started_at_ts",
        };
        let dir = if filter.sort_order.eq_ignore_ascii_case("asc") {
            "ASC"
        } else {
            "DESC"
        };

        let limit = filter.page_size.clamp(1, 200);
        let offset = (filter.page.max(1) - 1) * limit;

        let sql = format!(
            "WITH {cte}, filtered AS (SELECT * FROM job_base {where_sql})
             SELECT *, (SELECT count(*) FROM filtered) AS __total
             FROM filtered
             ORDER BY {sort_col} {dir} NULLS LAST, job_id ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.job_summaries_cte(),
        );

        let rows = self.client.query_json_params(sql, params).await?;
        let total = rows
            .first()
            .and_then(|r| r["__total"].as_u64())
            .unwrap_or(0);
        let items = rows.iter().map(row_to_job_summary).collect();
        Ok(Page::from_items(items, total, limit))
    }

    async fn job_filters(&self) -> Result<FiltersMap> {
        let mut out = FiltersMap::new();
        for (key, col) in [
            ("agents", "agents"),
            ("providers", "providers"),
            ("models", "models"),
        ] {
            let sql = format!(
                "WITH {cte}, expanded AS (SELECT unnest({col}) AS val FROM job_base)
                 SELECT val, count(*) AS cnt FROM expanded WHERE val IS NOT NULL GROUP BY val ORDER BY cnt DESC, val ASC;",
                cte = self.job_summaries_cte()
            );
            let rows = self.client.query_json(sql).await?;
            out.insert(
                key.to_owned(),
                rows.into_iter()
                    .map(|r| FilterOption {
                        value: r["val"].as_str().map(ToOwned::to_owned),
                        label: r["val"].as_str().map(ToOwned::to_owned),
                        count: r["cnt"].as_u64(),
                    })
                    .collect(),
            );
        }
        Ok(out)
    }

    async fn get_job(&self, job_id: &str) -> Result<Option<JobDetail>> {
        let sql = format!(
            "WITH {cte}
             SELECT jb.*, to_json(j.config) AS config_json, to_json(j.result) AS result_json
             FROM job_base jb
             JOIN {jobs} j ON CAST(j.job_id AS VARCHAR) = jb.job_id
             WHERE jb.job_id = $1
             LIMIT 1;",
            cte = self.job_summaries_cte(),
            jobs = self.jobs_table,
        );
        let rows = self
            .client
            .query_json_params(sql, vec![SqlParam::from(job_id.to_owned())])
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let summary = row_to_job_summary(row);
        let n_trials = row["n_trials"].as_i64().unwrap_or(0);
        let config = row["config_json"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        let result = row["result_json"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        Ok(Some(JobDetail {
            summary,
            n_trials,
            config,
            result,
        }))
    }

    async fn list_tasks(&self, job_id: &str, filter: &CatalogFilter) -> Result<Page<TaskSummary>> {
        let mut clauses = vec!["job_id = $1".to_owned()];
        let mut params = vec![SqlParam::from(job_id.to_owned())];
        if let Some(q) = &filter.q {
            if !q.trim().is_empty() {
                params.push(SqlParam::from(format!("%{}%", q.trim().to_lowercase())));
                let idx = params.len();
                clauses.push(format!(
                    "(lower(coalesce(task_name, '')) LIKE ${idx} OR lower(coalesce(source, '')) LIKE ${idx})"
                ));
            }
        }
        push_string_list_filter(&mut clauses, &mut params, "agent_name", &filter.agents, false);
        push_string_list_filter(
            &mut clauses,
            &mut params,
            "model_provider",
            &filter.providers,
            false,
        );
        push_string_list_filter(&mut clauses, &mut params, "model_name", &filter.models, false);
        push_string_list_filter(&mut clauses, &mut params, "task_name", &filter.tasks, false);

        let where_sql = format!("WHERE {}", clauses.join(" AND "));
        let sort_col = match filter.sort_by.as_deref() {
            Some("source") => "source",
            Some("agent_name") => "agent_name",
            Some("model_provider") => "model_provider",
            Some("model_name") => "model_name",
            Some("n_trials") => "n_trials",
            Some("n_completed") => "n_completed",
            Some("n_errors") => "n_errors",
            Some("avg_reward") => "avg_reward",
            Some("avg_duration_ms") => "avg_duration_ms",
            Some("avg_input_tokens") => "avg_input_tokens",
            Some("avg_cached_input_tokens") => "avg_cached_input_tokens",
            Some("cache_input_rate") => "cache_input_rate",
            Some("avg_output_tokens") => "avg_output_tokens",
            Some("avg_cost_usd") => "avg_cost_usd",
            _ => "task_name",
        };
        let dir = if filter.sort_order.eq_ignore_ascii_case("desc") {
            "DESC"
        } else {
            "ASC"
        };
        let limit = filter.page_size.clamp(1, 200);
        let offset = (filter.page.max(1) - 1) * limit;

        let sql = format!(
            "WITH {cte},
             selected_trials AS (SELECT * FROM trial_base {where_sql}),
             grouped AS ({tasks_sql})
             SELECT *, (SELECT count(*) FROM grouped) AS __total
             FROM grouped
             ORDER BY {sort_col} {dir} NULLS LAST, task_name ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.trial_summaries_cte(),
            tasks_sql = LIST_TASKS_SQL,
        );

        let rows = self.client.query_json_params(sql, params).await?;
        let total = rows
            .first()
            .and_then(|r| r["__total"].as_u64())
            .unwrap_or(0);
        let items = rows.iter().map(row_to_task_summary).collect();
        Ok(Page::from_items(items, total, limit))
    }

    async fn task_filters(&self, job_id: &str) -> Result<FiltersMap> {
        let mut out = FiltersMap::new();
        for (key, col) in [
            ("agents", "agent_name"),
            ("providers", "model_provider"),
            ("models", "model_name"),
            ("tasks", "task_name"),
        ] {
            let sql = format!(
                "WITH {cte}
                 SELECT {col} AS val, count(*) AS cnt
                 FROM trial_base
                 WHERE job_id = $1
                 GROUP BY {col}
                 ORDER BY cnt DESC, val ASC NULLS LAST;",
                cte = self.trial_summaries_cte()
            );
            let rows = self
                .client
                .query_json_params(sql, vec![SqlParam::from(job_id.to_owned())])
                .await?;
            out.insert(
                key.to_owned(),
                rows.into_iter()
                    .map(|r| {
                        let val = r["val"].as_str().map(ToOwned::to_owned);
                        FilterOption {
                            label: Some(val.clone().unwrap_or_else(|| "—".to_owned())),
                            value: val,
                            count: r["cnt"].as_u64(),
                        }
                    })
                    .collect(),
            );
        }
        Ok(out)
    }

    async fn list_trials(&self, filter: &CatalogFilter) -> Result<Page<TrialSummary>> {
        let mut clauses = Vec::new();
        let mut params = Vec::new();
        if let Some(job_id) = &filter.job_id {
            params.push(SqlParam::from(job_id.clone()));
            let idx = params.len();
            clauses.push(format!("job_id = ${idx}"));
        }
        if let Some(task_name) = &filter.task_name {
            params.push(SqlParam::from(task_name.clone()));
            let idx = params.len();
            clauses.push(format!("task_name = ${idx}"));
        }
        if let Some(agent_name) = &filter.agent_name {
            params.push(SqlParam::from(agent_name.clone()));
            let idx = params.len();
            clauses.push(format!("agent_name = ${idx}"));
        }
        if let Some(q) = &filter.q {
            if !q.trim().is_empty() {
                params.push(SqlParam::from(format!("%{}%", q.trim().to_lowercase())));
                let idx = params.len();
                clauses.push(format!(
                    "(lower(trial_name) LIKE ${idx} OR lower(coalesce(task_name, '')) LIKE ${idx} OR lower(trial_id) LIKE ${idx})"
                ));
            }
        }
        push_string_list_filter(&mut clauses, &mut params, "agent_name", &filter.agents, false);
        push_string_list_filter(
            &mut clauses,
            &mut params,
            "model_provider",
            &filter.providers,
            false,
        );
        push_string_list_filter(&mut clauses, &mut params, "model_name", &filter.models, false);
        push_string_list_filter(&mut clauses, &mut params, "task_name", &filter.tasks, false);
        push_string_list_filter(&mut clauses, &mut params, "source", &filter.sources, false);

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };

        let sort_col = match filter.sort_by.as_deref() {
            Some("trial_name") => "trial_name",
            Some("task_name") => "task_name",
            Some("agent_name") => "agent_name",
            Some("model_provider") => "model_provider",
            Some("model_name") => "model_name",
            Some("source") => "source",
            Some("reward") => "reward",
            Some("duration_ms") => "duration_ms",
            Some("input_tokens") => "input_tokens",
            Some("cached_input_tokens") => "cached_input_tokens",
            Some("cache_input_rate") => "cache_input_rate",
            Some("output_tokens") => "output_tokens",
            Some("cost_usd") => "cost_usd",
            _ => "started_at_ts",
        };
        let dir = if filter.sort_order.eq_ignore_ascii_case("asc") {
            "ASC"
        } else {
            "DESC"
        };
        let limit = filter.page_size.clamp(1, 200);
        let offset = (filter.page.max(1) - 1) * limit;

        let sql = format!(
            "WITH {cte}, filtered AS (SELECT * FROM trial_base {where_sql})
             SELECT *, (SELECT count(*) FROM filtered) AS __total
             FROM filtered
             ORDER BY {sort_col} {dir} NULLS LAST, trial_id ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.trial_summaries_cte()
        );

        let rows = self.client.query_json_params(sql, params).await?;
        let total = rows
            .first()
            .and_then(|r| r["__total"].as_u64())
            .unwrap_or(0);
        let items = rows.iter().map(row_to_trial_summary).collect();
        Ok(Page::from_items(items, total, limit))
    }

    async fn get_trial(&self, trial_id: &str) -> Result<Option<TrialSummary>> {
        let sql = format!(
            "WITH {cte} SELECT * FROM trial_base WHERE trial_id = $1 LIMIT 1;",
            cte = self.trial_summaries_cte()
        );
        let rows = self
            .client
            .query_json_params(sql, vec![SqlParam::from(trial_id.to_owned())])
            .await?;
        Ok(rows.first().map(row_to_trial_summary))
    }

    async fn trial_neighbors(
        &self,
        job_id: &str,
        trial_id: &str,
    ) -> Result<(Option<String>, Option<String>, usize, usize)> {
        let sql = format!(
            "WITH {cte}
             SELECT trial_id FROM trial_base WHERE job_id = $1 ORDER BY started_at_ts DESC NULLS LAST, trial_id ASC;",
            cte = self.trial_summaries_cte()
        );
        let rows = self
            .client
            .query_json_params(sql, vec![SqlParam::from(job_id.to_owned())])
            .await?;
        let ids: Vec<String> = rows
            .iter()
            .filter_map(|r| r["trial_id"].as_str().map(ToOwned::to_owned))
            .collect();
        let total = ids.len();
        let pos = ids.iter().position(|id| id == trial_id).unwrap_or(0);
        let prev = if pos > 0 { ids.get(pos - 1).cloned() } else { None };
        let next = ids.get(pos + 1).cloned();
        Ok((prev, next, pos, total))
    }
}

/// Built-in demo catalog so the Harbor-style UI can be previewed and verified
/// without a running `duckdb-objserver`.
pub struct DemoCatalog {
    jobs: Vec<JobDetail>,
    trials: Vec<TrialSummary>,
}

impl DemoCatalog {
    pub fn new() -> Self {
        let jobs = vec![
            JobDetail {
                summary: JobSummary {
                    job_id: "0196a1b0-7c4e-7000-8000-000000000001".into(),
                    job_name: "swebench-verified-claude-sonnet-4".into(),
                    status: "completed".into(),
                    metadata_status: "complete".into(),
                    source_uri: Some("s3://agent-runs/jobs/swebench-verified-claude-sonnet-4".into()),
                    datasets: vec!["swe-bench-verified".into()],
                    agents: vec!["claude-code".into()],
                    providers: vec!["anthropic".into()],
                    models: vec!["claude-sonnet-4-20250514".into()],
                    result_metrics: vec![
                        ResultMetric {
                            group: "swe-bench-verified".into(),
                            metric: "pass@1".into(),
                            value: json!(0.75),
                        },
                        ResultMetric {
                            group: "swe-bench-verified".into(),
                            metric: "resolved".into(),
                            value: json!(3),
                        },
                    ],
                    n_total_trials: Some(4),
                    n_completed_trials: Some(4),
                    n_errored_trials: Some(0),
                    total_input_tokens: Some(48200),
                    total_cached_input_tokens: Some(312400),
                    cache_input_rate: Some(0.866),
                    cache_reporting_trials: Some(4),
                    cache_total_trials: Some(4),
                    total_output_tokens: Some(19850),
                    cost_usd: Some(0.7420),
                    started_at: Some("2026-12-12T18:10:00Z".into()),
                    finished_at: Some("2026-12-12T18:24:35Z".into()),
                    duration_ms: Some(875_000.0),
                    environment_type: Some("docker".into()),
                },
                n_trials: 4,
                config: json!({
                    "job_name": "swebench-verified-claude-sonnet-4",
                    "n_attempts": 1,
                    "environment": { "type": "docker", "cpu": 4, "memory_mb": 8192 },
                    "agents": [{ "name": "claude-code", "model_name": "anthropic/claude-sonnet-4-20250514" }],
                    "datasets": [{ "name": "swe-bench-verified" }]
                }),
                result: json!({
                    "started_at": "2026-12-12T18:10:00Z",
                    "finished_at": "2026-12-12T18:24:35Z",
                    "n_total_trials": 4,
                    "stats": {
                        "n_completed_trials": 4,
                        "n_errored_trials": 0,
                        "n_running_trials": 0,
                        "n_pending_trials": 0,
                        "n_cancelled_trials": 0,
                        "n_retries": 0,
                        "cost_usd": 0.7420,
                        "evals": {
                            "claude-code__swe-bench-verified": {
                                "metrics": [{ "pass@1": 0.75, "resolved": 3, "total": 4 }]
                            }
                        }
                    }
                }),
            },
            JobDetail {
                summary: JobSummary {
                    job_id: "0196a1b0-7c4e-7000-8000-000000000002".into(),
                    job_name: "osworld-desktop-eval-v2".into(),
                    status: "failed".into(),
                    metadata_status: "complete".into(),
                    source_uri: Some("s3://agent-runs/jobs/osworld-desktop-eval-v2".into()),
                    datasets: vec!["osworld-ubuntu".into()],
                    agents: vec!["cua-agent".into()],
                    providers: vec!["openai".into()],
                    models: vec!["gpt-5.2".into()],
                    result_metrics: vec![ResultMetric {
                        group: "osworld-ubuntu".into(),
                        metric: "success_rate".into(),
                        value: json!(0.50),
                    }],
                    n_total_trials: Some(2),
                    n_completed_trials: Some(2),
                    n_errored_trials: Some(1),
                    total_input_tokens: Some(31400),
                    total_cached_input_tokens: Some(128000),
                    cache_input_rate: Some(0.803),
                    cache_reporting_trials: Some(2),
                    cache_total_trials: Some(2),
                    total_output_tokens: Some(9400),
                    cost_usd: Some(0.5180),
                    started_at: Some("2026-12-13T04:00:00Z".into()),
                    finished_at: Some("2026-12-13T04:19:10Z".into()),
                    duration_ms: Some(1_150_000.0),
                    environment_type: Some("vm".into()),
                },
                n_trials: 2,
                config: json!({
                    "job_name": "osworld-desktop-eval-v2",
                    "n_attempts": 1,
                    "environment": { "type": "vm", "resolution": "1280x720" },
                    "agents": [{ "name": "cua-agent", "model_name": "openai/gpt-5.2" }],
                    "datasets": [{ "name": "osworld-ubuntu" }]
                }),
                result: json!({
                    "started_at": "2026-12-13T04:00:00Z",
                    "finished_at": "2026-12-13T04:19:10Z",
                    "n_total_trials": 2,
                    "stats": {
                        "n_completed_trials": 2,
                        "n_errored_trials": 1,
                        "n_running_trials": 0,
                        "n_pending_trials": 0,
                        "n_cancelled_trials": 0,
                        "n_retries": 1,
                        "cost_usd": 0.5180,
                        "evals": {
                            "cua-agent__osworld-ubuntu": {
                                "metrics": [{ "success_rate": 0.50, "passed": 1, "errored": 1 }]
                            }
                        }
                    }
                }),
            },
        ];

        let trials = vec![
            TrialSummary {
                trial_id: "0196a1b0-aaaa-7000-8000-000000000101".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000001".into(),
                job_name: "swebench-verified-claude-sonnet-4".into(),
                trial_name: "django__django-16255__attempt_1".into(),
                task_name: Some("django__django-16255".into()),
                source: Some("swe-bench-verified".into()),
                agent_name: Some("claude-code".into()),
                model_provider: Some("anthropic".into()),
                model_name: Some("claude-sonnet-4-20250514".into()),
                metadata_status: "complete".into(),
                reward: Some(1.0),
                duration_ms: Some(184_000.0),
                started_at: Some("2026-12-12T18:10:02Z".into()),
                finished_at: Some("2026-12-12T18:13:06Z".into()),
                input_tokens: Some(11200),
                cached_input_tokens: Some(84500),
                cache_input_rate: Some(0.883),
                output_tokens: Some(4820),
                cost_usd: Some(0.1820),
                exception_type: None,
                dataset_uri: "demo://django-16255.lance".into(),
                source_uri: Some("s3://agent-runs/jobs/swebench-verified-claude-sonnet-4/django__django-16255/agent/trajectory.json".into()),
            },
            TrialSummary {
                trial_id: "0196a1b0-aaaa-7000-8000-000000000102".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000001".into(),
                job_name: "swebench-verified-claude-sonnet-4".into(),
                trial_name: "sympy__sympy-24066__attempt_1".into(),
                task_name: Some("sympy__sympy-24066".into()),
                source: Some("swe-bench-verified".into()),
                agent_name: Some("claude-code".into()),
                model_provider: Some("anthropic".into()),
                model_name: Some("claude-sonnet-4-20250514".into()),
                metadata_status: "complete".into(),
                reward: Some(1.0),
                duration_ms: Some(212_000.0),
                started_at: Some("2026-12-12T18:13:10Z".into()),
                finished_at: Some("2026-12-12T18:16:42Z".into()),
                input_tokens: Some(13400),
                cached_input_tokens: Some(91200),
                cache_input_rate: Some(0.872),
                output_tokens: Some(5310),
                cost_usd: Some(0.2040),
                exception_type: None,
                dataset_uri: "demo://sympy-24066.lance".into(),
                source_uri: None,
            },
            TrialSummary {
                trial_id: "0196a1b0-aaaa-7000-8000-000000000103".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000001".into(),
                job_name: "swebench-verified-claude-sonnet-4".into(),
                trial_name: "scikit-learn__scikit-learn-25747__attempt_1".into(),
                task_name: Some("scikit-learn__scikit-learn-25747".into()),
                source: Some("swe-bench-verified".into()),
                agent_name: Some("claude-code".into()),
                model_provider: Some("anthropic".into()),
                model_name: Some("claude-sonnet-4-20250514".into()),
                metadata_status: "complete".into(),
                reward: Some(0.0),
                duration_ms: Some(295_000.0),
                started_at: Some("2026-12-12T18:16:50Z".into()),
                finished_at: Some("2026-12-12T18:21:45Z".into()),
                input_tokens: Some(14100),
                cached_input_tokens: Some(76800),
                cache_input_rate: Some(0.845),
                output_tokens: Some(5900),
                cost_usd: Some(0.2110),
                exception_type: None,
                dataset_uri: "demo://sklearn-25747.lance".into(),
                source_uri: None,
            },
            TrialSummary {
                trial_id: "0196a1b0-aaaa-7000-8000-000000000104".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000001".into(),
                job_name: "swebench-verified-claude-sonnet-4".into(),
                trial_name: "pytest-dev__pytest-10893__attempt_1".into(),
                task_name: Some("pytest-dev__pytest-10893".into()),
                source: Some("swe-bench-verified".into()),
                agent_name: Some("claude-code".into()),
                model_provider: Some("anthropic".into()),
                model_name: Some("claude-sonnet-4-20250514".into()),
                metadata_status: "complete".into(),
                reward: Some(1.0),
                duration_ms: Some(168_000.0),
                started_at: Some("2026-12-12T18:21:47Z".into()),
                finished_at: Some("2026-12-12T18:24:35Z".into()),
                input_tokens: Some(9500),
                cached_input_tokens: Some(59900),
                cache_input_rate: Some(0.863),
                output_tokens: Some(3820),
                cost_usd: Some(0.1450),
                exception_type: None,
                dataset_uri: "demo://pytest-10893.lance".into(),
                source_uri: None,
            },
            TrialSummary {
                trial_id: "0196a1b0-bbbb-7000-8000-000000000201".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000002".into(),
                job_name: "osworld-desktop-eval-v2".into(),
                trial_name: "libreoffice_calc_pivot_table__0".into(),
                task_name: Some("libreoffice_calc_pivot_table".into()),
                source: Some("osworld-ubuntu".into()),
                agent_name: Some("cua-agent".into()),
                model_provider: Some("openai".into()),
                model_name: Some("gpt-5.2".into()),
                metadata_status: "complete".into(),
                reward: Some(1.0),
                duration_ms: Some(410_000.0),
                started_at: Some("2026-12-13T04:00:05Z".into()),
                finished_at: Some("2026-12-13T04:06:55Z".into()),
                input_tokens: Some(15200),
                cached_input_tokens: Some(71000),
                cache_input_rate: Some(0.824),
                output_tokens: Some(4600),
                cost_usd: Some(0.2640),
                exception_type: None,
                dataset_uri: "demo://osworld-calc.lance".into(),
                source_uri: None,
            },
            TrialSummary {
                trial_id: "0196a1b0-bbbb-7000-8000-000000000202".into(),
                job_id: "0196a1b0-7c4e-7000-8000-000000000002".into(),
                job_name: "osworld-desktop-eval-v2".into(),
                trial_name: "gimp_batch_export_png__0".into(),
                task_name: Some("gimp_batch_export_png".into()),
                source: Some("osworld-ubuntu".into()),
                agent_name: Some("cua-agent".into()),
                model_provider: Some("openai".into()),
                model_name: Some("gpt-5.2".into()),
                metadata_status: "complete".into(),
                reward: None,
                duration_ms: Some(600_000.0),
                started_at: Some("2026-12-13T04:09:10Z".into()),
                finished_at: Some("2026-12-13T04:19:10Z".into()),
                input_tokens: Some(16200),
                cached_input_tokens: Some(57000),
                cache_input_rate: Some(0.779),
                output_tokens: Some(4800),
                cost_usd: Some(0.2540),
                exception_type: Some("AgentTimeoutError".into()),
                dataset_uri: "demo://osworld-gimp.lance".into(),
                source_uri: None,
            },
        ];

        Self { jobs, trials }
    }
}

fn demo_matches_opt_list(actual: Option<&str>, allowed: &[Option<String>]) -> bool {
    if allowed.is_empty() {
        return true;
    }
    allowed.iter().any(|opt| opt.as_deref() == actual)
}

fn demo_matches_vec_list(actual: &[String], allowed: &[Option<String>]) -> bool {
    if allowed.is_empty() {
        return true;
    }
    allowed.iter().any(|opt| match opt {
        None => actual.is_empty(),
        Some(v) => actual.iter().any(|item| item == v),
    })
}

fn demo_steps_for_trial(trial: &TrialSummary) -> LoadedAtif {
    let media_url = format!("/api/trials/{}/media/0/0?index=0", trial.trial_id);
    let is_osworld = trial.source.as_deref() == Some("osworld-ubuntu");

    let steps = if is_osworld {
        vec![
            json!({
                "step_id": 1,
                "source": "system",
                "timestamp": trial.started_at,
                "message": "You are a computer-use agent operating an Ubuntu desktop (1280x720).\nInspect each screenshot carefully before issuing mouse/keyboard actions.\nAlways verify the final saved file exists on disk before calling finish()."
            }),
            json!({
                "step_id": 2,
                "source": "user",
                "timestamp": trial.started_at,
                "message": [
                    { "type": "text", "text": format!("Complete task `{}` on the open desktop.", trial.task_name.as_deref().unwrap_or(&trial.trial_name)) },
                    { "type": "image", "source": { "path": { "__media_url": media_url } } }
                ]
            }),
            json!({
                "step_id": 3,
                "source": "agent",
                "timestamp": trial.started_at,
                "model_name": trial.model_name,
                "reasoning_content": "The desktop screenshot shows LibreOffice Calc with columns `Region`, `Quarter`, and `Revenue`. I should select `A1:C25` and open **Insert → Pivot Table** to summarize revenue by region.",
                "message": "Selecting data range `A1:C25` and opening the Pivot Table dialog.",
                "metrics": { "cost_usd": 0.042, "prompt_tokens": 6400, "completion_tokens": 410 },
                "tool_calls": [
                    {
                        "tool_call_id": "call_01",
                        "function_name": "computer_action",
                        "arguments_json": "{\n  \"action\": \"hotkey\",\n  \"keys\": [\"ctrl\", \"a\"]\n}"
                    }
                ],
                "observation": {
                    "results": [
                        {
                            "source_call_id": "call_01",
                            "content": [
                                { "type": "text", "text": "Action succeeded. Range A1:C25 highlighted." },
                                { "type": "image", "source": { "path": { "__media_url": media_url } } }
                            ]
                        }
                    ]
                }
            }),
        ]
    } else {
        vec![
            json!({
                "step_id": 1,
                "source": "system",
                "timestamp": trial.started_at,
                "message": "You are an autonomous software engineering agent.\nReproduce the reported issue with a failing test first, implement a minimal clean fix, and run the relevant test suite before finishing.\nDo not modify unrelated files."
            }),
            json!({
                "step_id": 2,
                "source": "user",
                "timestamp": trial.started_at,
                "message": format!("Fix issue `{}` in `/testbed`.\n\nWhen `Sitemap.get_latest_lastmod()` is called on a sitemap with no items and a callable `lastmod`, it raises `ValueError: max() arg is an empty sequence` instead of returning `None`.", trial.task_name.as_deref().unwrap_or(&trial.trial_name))
            }),
            json!({
                "step_id": 3,
                "source": "agent",
                "timestamp": trial.started_at,
                "model_name": trial.model_name,
                "reasoning_content": "Let's locate `get_latest_lastmod` in `django/contrib/sitemaps/__init__.py` and check how `ValueError` vs `TypeError` is handled when `self.items()` is empty.",
                "message": "I'll inspect `django/contrib/sitemaps/__init__.py` around `get_latest_lastmod`.",
                "metrics": { "cost_usd": 0.031, "prompt_tokens": 4800, "completion_tokens": 320 },
                "tool_calls": [
                    {
                        "tool_call_id": "toolu_01A",
                        "function_name": "bash",
                        "arguments_json": "{\n  \"command\": \"rg -n -C 8 'def get_latest_lastmod' django/contrib/sitemaps/__init__.py\"\n}"
                    }
                ],
                "observation": {
                    "results": [
                        {
                            "source_call_id": "toolu_01A",
                            "content": "```python\n165:    def get_latest_lastmod(self):\n166:        if not hasattr(self, \"lastmod\"):\n167:            return None\n168:        if callable(self.lastmod):\n169:            try:\n170:                return max([self.lastmod(item) for item in self.items()])\n171:            except TypeError:\n172:                return None\n173:        else:\n174:            return self.lastmod\n```"
                        }
                    ]
                }
            }),
            json!({
                "step_id": 4,
                "source": "agent",
                "timestamp": trial.finished_at,
                "model_name": trial.model_name,
                "reasoning_content": "Line 171 only catches `TypeError`, not `ValueError` (which `max([])` raises on an empty list). Catching `(TypeError, ValueError)` cleanly returns `None` when `self.items()` is empty.",
                "message": "Updated `get_latest_lastmod` to catch `(TypeError, ValueError)` and added a regression test in `tests/sitemaps_tests/test_http.py`. All 42 tests in `sitemaps_tests` pass.",
                "metrics": { "cost_usd": 0.048, "prompt_tokens": 7100, "completion_tokens": 580 },
                "tool_calls": [
                    {
                        "tool_call_id": "toolu_02B",
                        "function_name": "bash",
                        "arguments_json": "{\n  \"command\": \"./tests/runtests.py sitemaps_tests.test_http\"\n}"
                    }
                ],
                "observation": {
                    "results": [
                        {
                            "source_call_id": "toolu_02B",
                            "content": "Ran 42 tests in 0.418s\n\nOK"
                        }
                    ]
                }
            }),
        ]
    };

    LoadedAtif {
        document: json!({
            "trajectory_id": trial.trial_name,
            "session_id": trial.trial_id,
            "agent": {
                "name": trial.agent_name,
                "version": "1.0.0",
                "model_name": trial.model_name,
            },
            "notes": format!("Demo trajectory loaded from `{}`.", trial.dataset_uri),
            "final_metrics": {
                "total_cost_usd": trial.cost_usd,
                "total_prompt_tokens": trial.input_tokens.unwrap_or(0) + trial.cached_input_tokens.unwrap_or(0),
                "total_completion_tokens": trial.output_tokens,
            }
        }),
        row_address: "0".into(),
        steps_field_id: 0,
        steps,
    }
}

#[async_trait]
impl CatalogBackend for DemoCatalog {
    async fn list_jobs(&self, filter: &CatalogFilter) -> Result<Page<JobSummary>> {
        let mut items: Vec<JobSummary> = self
            .jobs
            .iter()
            .map(|j| j.summary.clone())
            .filter(|j| {
                if let Some(q) = &filter.q {
                    let ql = q.trim().to_lowercase();
                    if !ql.is_empty()
                        && !j.job_name.to_lowercase().contains(&ql)
                        && !j.job_id.to_lowercase().contains(&ql)
                    {
                        return false;
                    }
                }
                demo_matches_vec_list(&j.agents, &filter.agents)
                    && demo_matches_vec_list(&j.providers, &filter.providers)
                    && demo_matches_vec_list(&j.models, &filter.models)
            })
            .collect();

        let desc = !filter.sort_order.eq_ignore_ascii_case("asc");
        items.sort_by(|a, b| {
            let ord = match filter.sort_by.as_deref() {
                Some("job_name") => a.job_name.cmp(&b.job_name),
                Some("status") => a.status.cmp(&b.status),
                Some("cost_usd") => a.cost_usd.partial_cmp(&b.cost_usd).unwrap_or(std::cmp::Ordering::Equal),
                _ => a.started_at.cmp(&b.started_at),
            };
            if desc { ord.reverse() } else { ord }
        });

        let total = items.len() as u64;
        let limit = filter.page_size.clamp(1, 200);
        let start = ((filter.page.max(1) - 1) * limit) as usize;
        let page_items = items.into_iter().skip(start).take(limit as usize).collect();
        Ok(Page::from_items(page_items, total, limit))
    }

    async fn job_filters(&self) -> Result<FiltersMap> {
        let mut agents = BTreeMap::<String, u64>::new();
        let mut providers = BTreeMap::<String, u64>::new();
        let mut models = BTreeMap::<String, u64>::new();
        for j in &self.jobs {
            for a in &j.summary.agents {
                *agents.entry(a.clone()).or_default() += 1;
            }
            for p in &j.summary.providers {
                *providers.entry(p.clone()).or_default() += 1;
            }
            for m in &j.summary.models {
                *models.entry(m.clone()).or_default() += 1;
            }
        }
        let to_opts = |m: BTreeMap<String, u64>| {
            m.into_iter()
                .map(|(k, c)| FilterOption {
                    value: Some(k.clone()),
                    label: Some(k),
                    count: Some(c),
                })
                .collect()
        };
        Ok(BTreeMap::from([
            ("agents".into(), to_opts(agents)),
            ("providers".into(), to_opts(providers)),
            ("models".into(), to_opts(models)),
        ]))
    }

    async fn get_job(&self, job_id: &str) -> Result<Option<JobDetail>> {
        Ok(self.jobs.iter().find(|j| j.summary.job_id == job_id).cloned())
    }

    async fn list_tasks(&self, job_id: &str, filter: &CatalogFilter) -> Result<Page<TaskSummary>> {
        let mut groups: BTreeMap<
            (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>),
            Vec<&TrialSummary>,
        > = BTreeMap::new();

        for t in &self.trials {
            if t.job_id != job_id {
                continue;
            }
            if let Some(q) = &filter.q {
                let ql = q.trim().to_lowercase();
                if !ql.is_empty()
                    && !t.task_name.as_deref().unwrap_or("").to_lowercase().contains(&ql)
                {
                    continue;
                }
            }
            if !demo_matches_opt_list(t.agent_name.as_deref(), &filter.agents)
                || !demo_matches_opt_list(t.model_provider.as_deref(), &filter.providers)
                || !demo_matches_opt_list(t.model_name.as_deref(), &filter.models)
                || !demo_matches_opt_list(t.task_name.as_deref(), &filter.tasks)
            {
                continue;
            }
            groups
                .entry((
                    t.task_name.clone(),
                    t.source.clone(),
                    t.agent_name.clone(),
                    t.model_provider.clone(),
                    t.model_name.clone(),
                ))
                .or_default()
                .push(t);
        }

        let mut items: Vec<TaskSummary> = groups
            .into_iter()
            .map(|((task_name, source, agent_name, model_provider, model_name), rows)| {
                let n = rows.len() as i64;
                let n_errors = rows.iter().filter(|r| r.exception_type.is_some()).count() as i64;
                let rewards: Vec<f64> = rows.iter().filter_map(|r| r.reward).collect();
                let avg_reward = if rewards.is_empty() {
                    None
                } else {
                    Some(rewards.iter().sum::<f64>() / rewards.len() as f64)
                };
                let avg = |vals: Vec<f64>| {
                    if vals.is_empty() {
                        None
                    } else {
                        Some(vals.iter().sum::<f64>() / vals.len() as f64)
                    }
                };
                let exc: BTreeSet<String> = rows
                    .iter()
                    .filter_map(|r| r.exception_type.clone())
                    .collect();
                TaskSummary {
                    task_name,
                    source,
                    agent_name,
                    model_provider,
                    model_name,
                    n_trials: n,
                    n_completed: Some(n),
                    n_errors: Some(n_errors),
                    avg_reward,
                    avg_duration_ms: avg(rows.iter().filter_map(|r| r.duration_ms).collect()),
                    avg_input_tokens: avg(
                        rows.iter().filter_map(|r| r.input_tokens.map(|v| v as f64)).collect(),
                    ),
                    avg_cached_input_tokens: avg(
                        rows.iter()
                            .filter_map(|r| r.cached_input_tokens.map(|v| v as f64))
                            .collect(),
                    ),
                    cache_input_rate: avg(rows.iter().filter_map(|r| r.cache_input_rate).collect()),
                    cache_reporting_trials: Some(n),
                    avg_output_tokens: avg(
                        rows.iter().filter_map(|r| r.output_tokens.map(|v| v as f64)).collect(),
                    ),
                    avg_cost_usd: avg(rows.iter().filter_map(|r| r.cost_usd).collect()),
                    exception_types: exc.into_iter().collect(),
                }
            })
            .collect();

        if filter.sort_order.eq_ignore_ascii_case("desc") {
            items.reverse();
        }
        let total = items.len() as u64;
        let limit = filter.page_size.clamp(1, 200);
        let start = ((filter.page.max(1) - 1) * limit) as usize;
        let page_items = items.into_iter().skip(start).take(limit as usize).collect();
        Ok(Page::from_items(page_items, total, limit))
    }

    async fn task_filters(&self, job_id: &str) -> Result<FiltersMap> {
        let mut agents = BTreeMap::<Option<String>, u64>::new();
        let mut providers = BTreeMap::<Option<String>, u64>::new();
        let mut models = BTreeMap::<Option<String>, u64>::new();
        let mut tasks = BTreeMap::<Option<String>, u64>::new();
        for t in self.trials.iter().filter(|t| t.job_id == job_id) {
            *agents.entry(t.agent_name.clone()).or_default() += 1;
            *providers.entry(t.model_provider.clone()).or_default() += 1;
            *models.entry(t.model_name.clone()).or_default() += 1;
            *tasks.entry(t.task_name.clone()).or_default() += 1;
        }
        let to_opts = |m: BTreeMap<Option<String>, u64>| {
            m.into_iter()
                .map(|(k, c)| FilterOption {
                    label: Some(k.clone().unwrap_or_else(|| "—".into())),
                    value: k,
                    count: Some(c),
                })
                .collect()
        };
        Ok(BTreeMap::from([
            ("agents".into(), to_opts(agents)),
            ("providers".into(), to_opts(providers)),
            ("models".into(), to_opts(models)),
            ("tasks".into(), to_opts(tasks)),
        ]))
    }

    async fn list_trials(&self, filter: &CatalogFilter) -> Result<Page<TrialSummary>> {
        let mut items: Vec<TrialSummary> = self
            .trials
            .iter()
            .filter(|t| {
                if let Some(job_id) = &filter.job_id {
                    if &t.job_id != job_id {
                        return false;
                    }
                }
                if let Some(tn) = &filter.task_name {
                    if t.task_name.as_deref() != Some(tn.as_str()) {
                        return false;
                    }
                }
                if let Some(an) = &filter.agent_name {
                    if t.agent_name.as_deref() != Some(an.as_str()) {
                        return false;
                    }
                }
                if let Some(q) = &filter.q {
                    let ql = q.trim().to_lowercase();
                    if !ql.is_empty()
                        && !t.trial_name.to_lowercase().contains(&ql)
                        && !t.task_name.as_deref().unwrap_or("").to_lowercase().contains(&ql)
                    {
                        return false;
                    }
                }
                demo_matches_opt_list(t.agent_name.as_deref(), &filter.agents)
                    && demo_matches_opt_list(t.model_provider.as_deref(), &filter.providers)
                    && demo_matches_opt_list(t.model_name.as_deref(), &filter.models)
                    && demo_matches_opt_list(t.task_name.as_deref(), &filter.tasks)
                    && demo_matches_opt_list(t.source.as_deref(), &filter.sources)
            })
            .cloned()
            .collect();

        let desc = !filter.sort_order.eq_ignore_ascii_case("asc");
        items.sort_by(|a, b| {
            let ord = match filter.sort_by.as_deref() {
                Some("trial_name") => a.trial_name.cmp(&b.trial_name),
                Some("task_name") => a.task_name.cmp(&b.task_name),
                Some("reward") => a.reward.partial_cmp(&b.reward).unwrap_or(std::cmp::Ordering::Equal),
                Some("cost_usd") => a.cost_usd.partial_cmp(&b.cost_usd).unwrap_or(std::cmp::Ordering::Equal),
                _ => a.started_at.cmp(&b.started_at),
            };
            if desc { ord.reverse() } else { ord }
        });

        let total = items.len() as u64;
        let limit = filter.page_size.clamp(1, 200);
        let start = ((filter.page.max(1) - 1) * limit) as usize;
        let page_items = items.into_iter().skip(start).take(limit as usize).collect();
        Ok(Page::from_items(page_items, total, limit))
    }

    async fn get_trial(&self, trial_id: &str) -> Result<Option<TrialSummary>> {
        Ok(self.trials.iter().find(|t| t.trial_id == trial_id).cloned())
    }

    async fn trial_neighbors(
        &self,
        job_id: &str,
        trial_id: &str,
    ) -> Result<(Option<String>, Option<String>, usize, usize)> {
        let ids: Vec<String> = self
            .trials
            .iter()
            .filter(|t| t.job_id == job_id)
            .map(|t| t.trial_id.clone())
            .collect();
        let total = ids.len();
        let pos = ids.iter().position(|id| id == trial_id).unwrap_or(0);
        let prev = if pos > 0 { ids.get(pos - 1).cloned() } else { None };
        let next = ids.get(pos + 1).cloned();
        Ok((prev, next, pos, total))
    }

    async fn read_demo_trajectory(&self, trial_id: &str) -> Result<Option<LoadedAtif>> {
        Ok(self
            .trials
            .iter()
            .find(|t| t.trial_id == trial_id)
            .map(demo_steps_for_trial))
    }

    async fn read_demo_raw_json(&self, trial_id: &str) -> Result<Option<String>> {
        let Some(loaded) = self.read_demo_trajectory(trial_id).await? else {
            return Ok(None);
        };
        let full = json!({
            "document": loaded.document,
            "steps": loaded.steps,
        });
        Ok(Some(serde_json::to_string_pretty(&full)?))
    }

    async fn read_demo_media(&self, _trial_id: &str) -> Result<Option<MediaBytes>> {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360">
  <rect width="640" height="360" fill="#fafafa" stroke="#e5e5e5" stroke-width="2"/>
  <rect x="0" y="0" width="640" height="32" fill="#171717"/>
  <text x="16" y="21" fill="#ffffff" font-family="monospace" font-size="13">Ubuntu Desktop · LibreOffice Calc — revenue_q4.xlsx</text>
  <rect x="24" y="54" width="592" height="278" fill="#ffffff" stroke="#d4d4d4"/>
  <line x1="24" y1="84" x2="616" y2="84" stroke="#e5e5e5"/>
  <line x1="24" y1="114" x2="616" y2="114" stroke="#e5e5e5"/>
  <line x1="24" y1="144" x2="616" y2="144" stroke="#e5e5e5"/>
  <line x1="220" y1="54" x2="220" y2="332" stroke="#e5e5e5"/>
  <line x1="416" y1="54" x2="416" y2="332" stroke="#e5e5e5"/>
  <text x="38" y="74" fill="#171717" font-family="monospace" font-size="12" font-weight="bold">Region</text>
  <text x="234" y="74" fill="#171717" font-family="monospace" font-size="12" font-weight="bold">Quarter</text>
  <text x="430" y="74" fill="#171717" font-family="monospace" font-size="12" font-weight="bold">Revenue (USD)</text>
  <text x="38" y="104" fill="#525252" font-family="monospace" font-size="12">North America</text>
  <text x="234" y="104" fill="#525252" font-family="monospace" font-size="12">Q4</text>
  <text x="430" y="104" fill="#166534" font-family="monospace" font-size="12">$1,420,000</text>
  <text x="38" y="134" fill="#525252" font-family="monospace" font-size="12">EMEA</text>
  <text x="234" y="134" fill="#525252" font-family="monospace" font-size="12">Q4</text>
  <text x="430" y="134" fill="#166534" font-family="monospace" font-size="12">$980,500</text>
  <rect x="24" y="54" width="592" height="90" fill="rgba(30,64,175,0.08)" stroke="#1e40af" stroke-width="1.5"/>
</svg>"##;
        Ok(Some(MediaBytes {
            bytes: svg.as_bytes().to_vec(),
            content_type: "image/svg+xml",
        }))
    }
}
