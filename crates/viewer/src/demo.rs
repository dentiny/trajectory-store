use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use async_trait::async_trait;
use serde_json::json;

use crate::catalog::CatalogBackend;
use crate::lance_reader::{LoadedAtif, MediaBytes};
use crate::models::{
    CatalogFilter, FilterOption, FiltersMap, JobDetail, JobSummary, Page, TaskSummary,
    TrialSummary,
};

const DEMO_DATA: &str = include_str!("../demo_data.json");

#[derive(serde::Deserialize)]
struct DemoFixture {
    jobs: Vec<JobDetail>,
    trials: Vec<TrialSummary>,
}

/// Built-in demo catalog so the Harbor UI can be previewed without `duckdb-objserver`.
pub struct DemoCatalog {
    jobs: Vec<JobDetail>,
    trials: Vec<TrialSummary>,
}

impl Default for DemoCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoCatalog {
    pub fn new() -> Self {
        let fixture: DemoFixture =
            serde_json::from_str(DEMO_DATA).expect("valid embedded demo_data.json");
        Self {
            jobs: fixture.jobs,
            trials: fixture.trials,
        }
    }
}

fn matches_opt(actual: Option<&str>, allowed: &[Option<String>]) -> bool {
    allowed.is_empty() || allowed.iter().any(|o| o.as_deref() == actual)
}

fn matches_vec(actual: &[String], allowed: &[Option<String>]) -> bool {
    allowed.is_empty()
        || allowed.iter().any(|o| match o {
            None => actual.is_empty(),
            Some(v) => actual.iter().any(|x| x == v),
        })
}

fn paginate<T>(items: Vec<T>, page: u64, page_size: u64) -> Page<T> {
    let total = items.len() as u64;
    let limit = page_size.clamp(1, 200);
    let skip = ((page.max(1) - 1) * limit) as usize;
    Page::new(items.into_iter().skip(skip).take(limit as usize).collect(), total, limit)
}

fn count_options<I: Iterator<Item = Option<String>>>(iter: I) -> Vec<FilterOption> {
    let mut counts = BTreeMap::<Option<String>, u64>::new();
    for val in iter {
        *counts.entry(val).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|(value, count)| FilterOption {
            label: Some(value.clone().unwrap_or_else(|| "—".into())),
            value,
            count: Some(count),
        })
        .collect()
}

fn demo_trajectory(trial: &TrialSummary) -> LoadedAtif {
    let media_url = format!("/api/trials/{}/media/0/0?index=0", trial.trial_id);
    let is_osworld = trial.source.as_deref() == Some("osworld-ubuntu");
    let task = trial.task_name.as_deref().unwrap_or(&trial.trial_name);

    let steps = if is_osworld {
        vec![
            json!({
                "step_id": 1, "source": "system", "timestamp": trial.started_at,
                "message": "You are a computer-use agent operating an Ubuntu desktop (1280x720). Inspect each screenshot before acting."
            }),
            json!({
                "step_id": 2, "source": "user", "timestamp": trial.started_at,
                "message": [
                    { "type": "text", "text": format!("Complete task `{task}` on the open desktop.") },
                    { "type": "image", "source": { "path": { "__media_url": media_url } } }
                ]
            }),
            json!({
                "step_id": 3, "source": "agent", "timestamp": trial.finished_at, "model_name": trial.model_name,
                "reasoning_content": "The screenshot shows LibreOffice Calc with Region, Quarter, and Revenue. Select A1:C25 and insert a Pivot Table.",
                "message": "Selecting data range `A1:C25` and opening the Pivot Table dialog.",
                "metrics": { "cost_usd": 0.042, "prompt_tokens": 6400, "completion_tokens": 410 },
                "tool_calls": [{ "tool_call_id": "call_01", "function_name": "computer_action", "arguments_json": "{\n  \"action\": \"hotkey\",\n  \"keys\": [\"ctrl\", \"a\"]\n}" }],
                "observation": { "results": [{ "source_call_id": "call_01", "content": [
                    { "type": "text", "text": "Action succeeded. Range A1:C25 highlighted." },
                    { "type": "image", "source": { "path": { "__media_url": media_url } } }
                ] }] }
            }),
        ]
    } else {
        vec![
            json!({
                "step_id": 1, "source": "system", "timestamp": trial.started_at,
                "message": "You are an autonomous software engineering agent. Reproduce the issue, implement a minimal fix, and run the test suite."
            }),
            json!({
                "step_id": 2, "source": "user", "timestamp": trial.started_at,
                "message": format!("Fix issue `{task}` in `/testbed`. `Sitemap.get_latest_lastmod()` raises `ValueError` on empty sitemaps instead of returning `None`.")
            }),
            json!({
                "step_id": 3, "source": "agent", "timestamp": trial.finished_at, "model_name": trial.model_name,
                "reasoning_content": "`max([])` raises `ValueError`, whereas line 171 only catches `TypeError`. Catch `(TypeError, ValueError)` and add a regression test.",
                "message": "Updated `get_latest_lastmod` to catch `(TypeError, ValueError)` and verified all 42 tests in `sitemaps_tests` pass.",
                "metrics": { "cost_usd": 0.048, "prompt_tokens": 7100, "completion_tokens": 580 },
                "tool_calls": [{ "tool_call_id": "toolu_01", "function_name": "bash", "arguments_json": "{\n  \"command\": \"./tests/runtests.py sitemaps_tests.test_http\"\n}" }],
                "observation": { "results": [{ "source_call_id": "toolu_01", "content": "Ran 42 tests in 0.418s\n\nOK" }] }
            }),
        ]
    };

    LoadedAtif {
        document: json!({
            "trajectory_id": trial.trial_name,
            "session_id": trial.trial_id,
            "agent": { "name": trial.agent_name, "version": "1.0.0", "model_name": trial.model_name },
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
    async fn list_jobs(&self, f: &CatalogFilter) -> Result<Page<JobSummary>> {
        let q = f.q.as_deref().unwrap_or("").trim().to_lowercase();
        let mut items: Vec<JobSummary> = self
            .jobs
            .iter()
            .map(|j| j.summary.clone())
            .filter(|j| {
                (q.is_empty()
                    || j.job_name.to_lowercase().contains(&q)
                    || j.job_id.to_lowercase().contains(&q))
                    && matches_vec(&j.agents, &f.agents)
                    && matches_vec(&j.providers, &f.providers)
                    && matches_vec(&j.models, &f.models)
            })
            .collect();
        if !f.sort_order.eq_ignore_ascii_case("asc") {
            items.reverse();
        }
        Ok(paginate(items, f.page, f.page_size))
    }

    async fn job_filters(&self) -> Result<FiltersMap> {
        Ok(BTreeMap::from([
            ("agents".into(), count_options(self.jobs.iter().flat_map(|j| j.summary.agents.iter().cloned().map(Some)))),
            ("providers".into(), count_options(self.jobs.iter().flat_map(|j| j.summary.providers.iter().cloned().map(Some)))),
            ("models".into(), count_options(self.jobs.iter().flat_map(|j| j.summary.models.iter().cloned().map(Some)))),
        ]))
    }

    async fn get_job(&self, job_id: &str) -> Result<Option<JobDetail>> {
        Ok(self.jobs.iter().find(|j| j.summary.job_id == job_id).cloned())
    }

    async fn list_tasks(&self, job_id: &str, f: &CatalogFilter) -> Result<Page<TaskSummary>> {
        let q = f.q.as_deref().unwrap_or("").trim().to_lowercase();
        let mut groups: BTreeMap<_, Vec<&TrialSummary>> = BTreeMap::new();
        for t in self.trials.iter().filter(|t| {
            t.job_id == job_id
                && (q.is_empty() || t.task_name.as_deref().unwrap_or("").to_lowercase().contains(&q))
                && matches_opt(t.agent_name.as_deref(), &f.agents)
                && matches_opt(t.model_provider.as_deref(), &f.providers)
                && matches_opt(t.model_name.as_deref(), &f.models)
                && matches_opt(t.task_name.as_deref(), &f.tasks)
        }) {
            groups
                .entry((t.task_name.clone(), t.source.clone(), t.agent_name.clone(), t.model_provider.clone(), t.model_name.clone()))
                .or_default()
                .push(t);
        }
        let avg = |vals: Vec<f64>| (!vals.is_empty()).then(|| vals.iter().sum::<f64>() / vals.len() as f64);
        let mut items: Vec<TaskSummary> = groups
            .into_iter()
            .map(|((task_name, source, agent_name, model_provider, model_name), rows)| {
                let n = rows.len() as i64;
                TaskSummary {
                    task_name, source, agent_name, model_provider, model_name,
                    n_trials: n,
                    n_completed: Some(n),
                    n_errors: Some(rows.iter().filter(|r| r.exception_type.is_some()).count() as i64),
                    avg_reward: avg(rows.iter().filter_map(|r| r.reward).collect()),
                    avg_duration_ms: avg(rows.iter().filter_map(|r| r.duration_ms).collect()),
                    avg_input_tokens: avg(rows.iter().filter_map(|r| r.input_tokens.map(|v| v as f64)).collect()),
                    avg_cached_input_tokens: avg(rows.iter().filter_map(|r| r.cached_input_tokens.map(|v| v as f64)).collect()),
                    cache_input_rate: avg(rows.iter().filter_map(|r| r.cache_input_rate).collect()),
                    cache_reporting_trials: Some(n),
                    avg_output_tokens: avg(rows.iter().filter_map(|r| r.output_tokens.map(|v| v as f64)).collect()),
                    avg_cost_usd: avg(rows.iter().filter_map(|r| r.cost_usd).collect()),
                    exception_types: rows.iter().filter_map(|r| r.exception_type.clone()).collect::<BTreeSet<_>>().into_iter().collect(),
                }
            })
            .collect();
        if f.sort_order.eq_ignore_ascii_case("desc") {
            items.reverse();
        }
        Ok(paginate(items, f.page, f.page_size))
    }

    async fn task_filters(&self, job_id: &str) -> Result<FiltersMap> {
        let rows: Vec<_> = self.trials.iter().filter(|t| t.job_id == job_id).collect();
        Ok(BTreeMap::from([
            ("agents".into(), count_options(rows.iter().map(|t| t.agent_name.clone()))),
            ("providers".into(), count_options(rows.iter().map(|t| t.model_provider.clone()))),
            ("models".into(), count_options(rows.iter().map(|t| t.model_name.clone()))),
            ("tasks".into(), count_options(rows.iter().map(|t| t.task_name.clone()))),
        ]))
    }

    async fn list_trials(&self, f: &CatalogFilter) -> Result<Page<TrialSummary>> {
        let q = f.q.as_deref().unwrap_or("").trim().to_lowercase();
        let mut items: Vec<TrialSummary> = self
            .trials
            .iter()
            .filter(|t| {
                f.job_id.as_deref().is_none_or(|id| t.job_id == id)
                    && f.task_name.as_deref().is_none_or(|n| t.task_name.as_deref() == Some(n))
                    && f.agent_name.as_deref().is_none_or(|n| t.agent_name.as_deref() == Some(n))
                    && (q.is_empty()
                        || t.trial_name.to_lowercase().contains(&q)
                        || t.task_name.as_deref().unwrap_or("").to_lowercase().contains(&q))
                    && matches_opt(t.agent_name.as_deref(), &f.agents)
                    && matches_opt(t.model_provider.as_deref(), &f.providers)
                    && matches_opt(t.model_name.as_deref(), &f.models)
                    && matches_opt(t.task_name.as_deref(), &f.tasks)
                    && matches_opt(t.source.as_deref(), &f.sources)
            })
            .cloned()
            .collect();
        if !f.sort_order.eq_ignore_ascii_case("asc") {
            items.reverse();
        }
        Ok(paginate(items, f.page, f.page_size))
    }

    async fn get_trial(&self, trial_id: &str) -> Result<Option<TrialSummary>> {
        Ok(self.trials.iter().find(|t| t.trial_id == trial_id).cloned())
    }

    async fn trial_neighbors(&self, job_id: &str, trial_id: &str) -> Result<(Option<String>, Option<String>, usize, usize)> {
        let ids: Vec<String> = self.trials.iter().filter(|t| t.job_id == job_id).map(|t| t.trial_id.clone()).collect();
        let pos = ids.iter().position(|id| id == trial_id).unwrap_or(0);
        Ok((pos.checked_sub(1).and_then(|i| ids.get(i).cloned()), ids.get(pos + 1).cloned(), pos, ids.len()))
    }

    async fn read_demo_trajectory(&self, trial_id: &str) -> Result<Option<LoadedAtif>> {
        Ok(self.trials.iter().find(|t| t.trial_id == trial_id).map(demo_trajectory))
    }

    async fn read_demo_raw_json(&self, trial_id: &str) -> Result<Option<String>> {
        let Some(loaded) = self.read_demo_trajectory(trial_id).await? else { return Ok(None) };
        Ok(Some(serde_json::to_string_pretty(&json!({ "document": loaded.document, "steps": loaded.steps }))?))
    }

    async fn read_demo_media(&self, _trial_id: &str) -> Result<Option<MediaBytes>> {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360">
  <rect width="640" height="360" fill="#fafafa" stroke="#e5e5e5" stroke-width="2"/>
  <rect width="640" height="32" fill="#171717"/>
  <text x="16" y="21" fill="#fff" font-family="monospace" font-size="13">Ubuntu Desktop · LibreOffice Calc — revenue_q4.xlsx</text>
  <rect x="24" y="54" width="592" height="278" fill="#fff" stroke="#d4d4d4"/>
  <text x="38" y="80" fill="#171717" font-family="monospace" font-size="12" font-weight="bold">Region         Quarter   Revenue</text>
  <text x="38" y="108" fill="#525252" font-family="monospace" font-size="12">North America  Q4        $1,420,000</text>
  <text x="38" y="136" fill="#525252" font-family="monospace" font-size="12">EMEA           Q4        $980,500</text>
  <rect x="24" y="54" width="592" height="96" fill="rgba(30,64,175,0.08)" stroke="#1e40af" stroke-width="1.5"/>
</svg>"##;
        Ok(Some(MediaBytes { bytes: svg.as_bytes().to_vec(), content_type: "image/svg+xml" }))
    }
}
