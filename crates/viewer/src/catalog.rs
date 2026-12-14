use anyhow::Result;
use async_trait::async_trait;
use duckdb_objclient::{AsyncQuackClient, SqlParam};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::lance_reader::{LoadedAtif, MediaBytes};
use crate::models::{
    CatalogFilter, FilterOption, FiltersMap, JobDetail, JobSummary, Page, ResultMetric,
    TaskSummary, TrialSummary,
};

const TRIAL_SUMMARIES_SQL: &str = include_str!("../sql/trial_summaries.sql");
const JOB_SUMMARIES_SQL: &str = include_str!("../sql/job_summaries.sql");
const LIST_TASKS_SQL: &str = include_str!("../sql/list_tasks.sql");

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

/// Live backend querying `agent_runs.{jobs,trials}` on `duckdb-objserver` via `AsyncQuackClient`.
pub struct QuackCatalog {
    client: AsyncQuackClient,
    jobs_table: String,
    trials_table: String,
}

impl QuackCatalog {
    pub fn new(client: AsyncQuackClient, jobs_table: String, trials_table: String) -> Self {
        Self { client, jobs_table, trials_table }
    }

    fn trial_cte(&self) -> String {
        TRIAL_SUMMARIES_SQL
            .replace("{{jobs_table}}", &self.jobs_table)
            .replace("{{trials_table}}", &self.trials_table)
    }

    fn job_cte(&self) -> String {
        format!(
            "{},\n{}",
            self.trial_cte(),
            JOB_SUMMARIES_SQL.replace("{{jobs_table}}", &self.jobs_table)
        )
    }

    async fn query_rows(&self, sql: String, params: Vec<SqlParam>) -> Result<Vec<Value>> {
        match self.client.query_json_params(sql, params).await {
            Ok(rows) => Ok(rows),
            Err(err) if is_missing_catalog_table(&err) => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    async fn query_page<T: DeserializeOwned>(
        &self,
        sql: String,
        params: Vec<SqlParam>,
        limit: u64,
    ) -> Result<Page<T>> {
        let rows = self.query_rows(sql, params).await?;
        let total = rows
            .first()
            .and_then(|r| {
                r["__total"]
                    .as_u64()
                    .or_else(|| r["__total"].as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0);
        let items = rows
            .into_iter()
            .map(serde_json::from_value)
            .collect::<std::result::Result<Vec<T>, _>>()?;
        Ok(Page::new(items, total, limit))
    }
}

/// Returns true when DuckDB reports that the `agent_runs` schema or `jobs`/`trials` tables
/// have not been created yet on a fresh, empty database.
fn is_missing_catalog_table(err: &anyhow::Error) -> bool {
    let msg = format!("{err:#}");
    msg.contains("Catalog Error:") && msg.contains("does not exist")
}

#[derive(Default)]
struct SqlWhere {
    clauses: Vec<String>,
    params: Vec<SqlParam>,
}

impl SqlWhere {
    fn push_eq(&mut self, col: &str, val: Option<&String>) {
        if let Some(v) = val {
            self.params.push(SqlParam::from(v.clone()));
            self.clauses.push(format!("{col} = ${}", self.params.len()));
        }
    }

    fn push_like(&mut self, expr: &str, q: Option<&String>) {
        if let Some(q) = q.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            self.params.push(SqlParam::from(format!("%{}%", q.to_lowercase())));
            self.clauses.push(expr.replace("$P", &format!("${}", self.params.len())));
        }
    }

    fn push_in(&mut self, col: &str, values: &[Option<String>], is_array: bool) {
        if values.is_empty() {
            return;
        }
        let parts: Vec<String> = values
            .iter()
            .map(|v| match v {
                None if is_array => format!("len({col}) = 0"),
                None => format!("{col} IS NULL"),
                Some(s) => {
                    self.params.push(SqlParam::from(s.clone()));
                    let p = self.params.len();
                    if is_array {
                        format!("list_contains({col}, ${p})")
                    } else {
                        format!("{col} = ${p}")
                    }
                }
            })
            .collect();
        self.clauses.push(format!("({})", parts.join(" OR ")));
    }

    fn push_dates(&mut self, col: &str, dates: &[String]) {
        let parts: Vec<String> = dates
            .iter()
            .filter_map(|d| match d.as_str() {
                "today" => Some(format!("{col} >= now() - INTERVAL 1 DAY")),
                "week" => Some(format!("{col} >= now() - INTERVAL 7 DAY")),
                "month" => Some(format!("{col} >= now() - INTERVAL 30 DAY")),
                _ => None,
            })
            .collect();
        if !parts.is_empty() {
            self.clauses.push(format!("({})", parts.join(" OR ")));
        }
    }

    fn sql(&self) -> String {
        if self.clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.clauses.join(" AND "))
        }
    }
}

fn parse_evals_metrics(raw: Option<&str>) -> Vec<ResultMetric> {
    let Some(Value::Object(map)) = raw.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
        return Vec::new();
    };
    map.into_iter()
        .flat_map(|(group, eval)| {
            eval.get("metrics")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_object)
                .flat_map(move |obj| {
                    let g = group.clone();
                    obj.iter().map(move |(metric, value)| ResultMetric {
                        group: g.clone(),
                        metric: metric.clone(),
                        value: value.clone(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn decode_job(mut row: Value) -> Result<JobSummary> {
    let metrics = parse_evals_metrics(row["evals_json"].as_str());
    let mut job: JobSummary = serde_json::from_value(row.take())?;
    job.result_metrics = metrics;
    Ok(job)
}

fn sort_dir(order: &str, default_asc: bool) -> &'static str {
    if order.eq_ignore_ascii_case("asc") {
        "ASC"
    } else if order.eq_ignore_ascii_case("desc") {
        "DESC"
    } else if default_asc {
        "ASC"
    } else {
        "DESC"
    }
}

#[async_trait]
impl CatalogBackend for QuackCatalog {
    async fn list_jobs(&self, f: &CatalogFilter) -> Result<Page<JobSummary>> {
        let mut w = SqlWhere::default();
        w.push_like("(lower(job_name) LIKE $P OR lower(job_id) LIKE $P)", f.q.as_ref());
        w.push_in("agents", &f.agents, true);
        w.push_in("providers", &f.providers, true);
        w.push_in("models", &f.models, true);
        w.push_dates("started_at_ts", &f.dates);

        let sort_col = match f.sort_by.as_deref() {
            Some("job_name" | "status" | "n_total_trials" | "n_errored_trials"
                | "total_input_tokens" | "total_cached_input_tokens" | "cache_input_rate"
                | "total_output_tokens" | "cost_usd" | "duration_ms" | "environment_type") => {
                f.sort_by.as_deref().unwrap()
            }
            _ => "started_at_ts",
        };
        let limit = f.page_size.clamp(1, 200);
        let offset = (f.page.max(1) - 1) * limit;
        let sql = format!(
            "WITH {cte}, filtered AS (SELECT * FROM job_base {where_sql})
             SELECT *, (SELECT count(*) FROM filtered) AS __total
             FROM filtered ORDER BY {sort_col} {dir} NULLS LAST, job_id ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.job_cte(),
            where_sql = w.sql(),
            dir = sort_dir(&f.sort_order, false),
        );
        let rows = self.query_rows(sql, w.params).await?;
        let total = rows.first().and_then(|r| r["__total"].as_u64()).unwrap_or(0);
        let items = rows.into_iter().map(decode_job).collect::<Result<Vec<_>>>()?;
        Ok(Page::new(items, total, limit))
    }

    async fn job_filters(&self) -> Result<FiltersMap> {
        let mut out = FiltersMap::new();
        for col in ["agents", "providers", "models"] {
            let sql = format!(
                "WITH {cte}, expanded AS (SELECT unnest({col}) AS val FROM job_base)
                 SELECT val, count(*) AS cnt FROM expanded WHERE val IS NOT NULL
                 GROUP BY val ORDER BY cnt DESC, val ASC;",
                cte = self.job_cte()
            );
            let opts = self
                .query_rows(sql, Vec::new())
                .await?
                .into_iter()
                .map(|r| FilterOption {
                    value: r["val"].as_str().map(ToOwned::to_owned),
                    label: r["val"].as_str().map(ToOwned::to_owned),
                    count: r["cnt"].as_u64(),
                })
                .collect();
            out.insert(col.to_owned(), opts);
        }
        Ok(out)
    }

    async fn get_job(&self, job_id: &str) -> Result<Option<JobDetail>> {
        let sql = format!(
            "WITH {cte}
             SELECT jb.*, to_json(j.config) AS config_json, to_json(j.result) AS result_json
             FROM job_base jb JOIN {jobs} j ON CAST(j.job_id AS VARCHAR) = jb.job_id
             WHERE jb.job_id = $1 LIMIT 1;",
            cte = self.job_cte(),
            jobs = self.jobs_table,
        );
        let rows = self
            .query_rows(sql, vec![SqlParam::from(job_id.to_owned())])
            .await?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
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
            summary: decode_job(row)?,
            n_trials,
            config,
            result,
        }))
    }

    async fn list_tasks(&self, job_id: &str, f: &CatalogFilter) -> Result<Page<TaskSummary>> {
        let mut w = SqlWhere::default();
        w.push_eq("job_id", Some(&job_id.to_owned()));
        w.push_like(
            "(lower(coalesce(task_name, '')) LIKE $P OR lower(coalesce(source, '')) LIKE $P)",
            f.q.as_ref(),
        );
        w.push_in("agent_name", &f.agents, false);
        w.push_in("model_provider", &f.providers, false);
        w.push_in("model_name", &f.models, false);
        w.push_in("task_name", &f.tasks, false);

        let sort_col = match f.sort_by.as_deref() {
            Some("source" | "agent_name" | "model_provider" | "model_name" | "n_trials"
                | "n_completed" | "n_errors" | "avg_reward" | "avg_duration_ms"
                | "avg_input_tokens" | "avg_cached_input_tokens" | "cache_input_rate"
                | "avg_output_tokens" | "avg_cost_usd") => f.sort_by.as_deref().unwrap(),
            _ => "task_name",
        };
        let limit = f.page_size.clamp(1, 200);
        let offset = (f.page.max(1) - 1) * limit;
        let sql = format!(
            "WITH {cte}, selected_trials AS (SELECT * FROM trial_base {where_sql}),
             grouped AS ({tasks_sql})
             SELECT *, (SELECT count(*) FROM grouped) AS __total
             FROM grouped ORDER BY {sort_col} {dir} NULLS LAST, task_name ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.trial_cte(),
            where_sql = w.sql(),
            tasks_sql = LIST_TASKS_SQL,
            dir = sort_dir(&f.sort_order, true),
        );
        self.query_page(sql, w.params, limit).await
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
                "WITH {cte} SELECT {col} AS val, count(*) AS cnt FROM trial_base
                 WHERE job_id = $1 GROUP BY {col} ORDER BY cnt DESC, val ASC NULLS LAST;",
                cte = self.trial_cte()
            );
            let opts = self
                .query_rows(sql, vec![SqlParam::from(job_id.to_owned())])
                .await?
                .into_iter()
                .map(|r| {
                    let value = r["val"].as_str().map(ToOwned::to_owned);
                    FilterOption {
                        label: Some(value.clone().unwrap_or_else(|| "—".into())),
                        value,
                        count: r["cnt"].as_u64(),
                    }
                })
                .collect();
            out.insert(key.to_owned(), opts);
        }
        Ok(out)
    }

    async fn list_trials(&self, f: &CatalogFilter) -> Result<Page<TrialSummary>> {
        let mut w = SqlWhere::default();
        w.push_eq("job_id", f.job_id.as_ref());
        w.push_eq("task_name", f.task_name.as_ref());
        w.push_eq("agent_name", f.agent_name.as_ref());
        w.push_like(
            "(lower(trial_name) LIKE $P OR lower(coalesce(task_name, '')) LIKE $P OR lower(trial_id) LIKE $P)",
            f.q.as_ref(),
        );
        w.push_in("agent_name", &f.agents, false);
        w.push_in("model_provider", &f.providers, false);
        w.push_in("model_name", &f.models, false);
        w.push_in("task_name", &f.tasks, false);
        w.push_in("source", &f.sources, false);

        let sort_col = match f.sort_by.as_deref() {
            Some("trial_name" | "task_name" | "agent_name" | "model_provider" | "model_name"
                | "source" | "reward" | "duration_ms" | "input_tokens" | "cached_input_tokens"
                | "cache_input_rate" | "output_tokens" | "cost_usd") => {
                f.sort_by.as_deref().unwrap()
            }
            _ => "started_at_ts",
        };
        let limit = f.page_size.clamp(1, 200);
        let offset = (f.page.max(1) - 1) * limit;
        let sql = format!(
            "WITH {cte}, filtered AS (SELECT * FROM trial_base {where_sql})
             SELECT *, (SELECT count(*) FROM filtered) AS __total
             FROM filtered ORDER BY {sort_col} {dir} NULLS LAST, trial_id ASC
             LIMIT {limit} OFFSET {offset};",
            cte = self.trial_cte(),
            where_sql = w.sql(),
            dir = sort_dir(&f.sort_order, false),
        );
        self.query_page(sql, w.params, limit).await
    }

    async fn get_trial(&self, trial_id: &str) -> Result<Option<TrialSummary>> {
        let sql = format!(
            "WITH {cte} SELECT * FROM trial_base WHERE trial_id = $1 LIMIT 1;",
            cte = self.trial_cte()
        );
        let rows = self
            .query_rows(sql, vec![SqlParam::from(trial_id.to_owned())])
            .await?;
        rows.into_iter().next().map(serde_json::from_value).transpose().map_err(Into::into)
    }

    async fn trial_neighbors(
        &self,
        job_id: &str,
        trial_id: &str,
    ) -> Result<(Option<String>, Option<String>, usize, usize)> {
        let sql = format!(
            "WITH {cte} SELECT trial_id FROM trial_base
             WHERE job_id = $1 ORDER BY started_at_ts DESC NULLS LAST, trial_id ASC;",
            cte = self.trial_cte()
        );
        let ids: Vec<String> = self
            .query_rows(sql, vec![SqlParam::from(job_id.to_owned())])
            .await?
            .into_iter()
            .filter_map(|r| r["trial_id"].as_str().map(ToOwned::to_owned))
            .collect();
        let pos = ids.iter().position(|id| id == trial_id).unwrap_or(0);
        let prev = pos.checked_sub(1).and_then(|i| ids.get(i).cloned());
        let next = ids.get(pos + 1).cloned();
        Ok((prev, next, pos, ids.len()))
    }
}
