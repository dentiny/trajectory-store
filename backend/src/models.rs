use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub mode: String,
    pub catalog: String,
    pub schema: String,
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub total_pages: u64,
}

impl<T> Page<T> {
    pub fn from_items(items: Vec<T>, total: u64, page_size: u64) -> Self {
        let total_pages = if total == 0 {
            1
        } else {
            total.div_ceil(page_size.max(1))
        };
        Self {
            items,
            total,
            total_pages,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FilterOption {
    pub value: Option<String>,
    pub label: Option<String>,
    pub count: Option<u64>,
}

pub type FiltersMap = BTreeMap<String, Vec<FilterOption>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultMetric {
    pub group: String,
    pub metric: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSummary {
    pub job_id: String,
    pub job_name: String,
    pub status: String,
    pub metadata_status: String,
    pub source_uri: Option<String>,
    pub datasets: Vec<String>,
    pub agents: Vec<String>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub result_metrics: Vec<ResultMetric>,
    pub n_total_trials: Option<i64>,
    pub n_completed_trials: Option<i64>,
    pub n_errored_trials: Option<i64>,
    pub total_input_tokens: Option<i64>,
    pub total_cached_input_tokens: Option<i64>,
    pub cache_input_rate: Option<f64>,
    pub cache_reporting_trials: Option<i64>,
    pub cache_total_trials: Option<i64>,
    pub total_output_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub environment_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobDetail {
    #[serde(flatten)]
    pub summary: JobSummary,
    pub n_trials: i64,
    pub config: Value,
    pub result: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSummary {
    pub task_name: Option<String>,
    pub source: Option<String>,
    pub agent_name: Option<String>,
    pub model_provider: Option<String>,
    pub model_name: Option<String>,
    pub n_trials: i64,
    pub n_completed: Option<i64>,
    pub n_errors: Option<i64>,
    pub avg_reward: Option<f64>,
    pub avg_duration_ms: Option<f64>,
    pub avg_input_tokens: Option<f64>,
    pub avg_cached_input_tokens: Option<f64>,
    pub cache_input_rate: Option<f64>,
    pub cache_reporting_trials: Option<i64>,
    pub avg_output_tokens: Option<f64>,
    pub avg_cost_usd: Option<f64>,
    pub exception_types: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrialSummary {
    pub trial_id: String,
    pub job_id: String,
    pub job_name: String,
    pub trial_name: String,
    pub task_name: Option<String>,
    pub source: Option<String>,
    pub agent_name: Option<String>,
    pub model_provider: Option<String>,
    pub model_name: Option<String>,
    pub metadata_status: String,
    pub reward: Option<f64>,
    pub duration_ms: Option<f64>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub input_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub cache_input_rate: Option<f64>,
    pub output_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub exception_type: Option<String>,
    pub dataset_uri: String,
    pub source_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AtifTrajectoryResponse {
    pub trial: TrialSummary,
    pub prev_trial_id: Option<String>,
    pub next_trial_id: Option<String>,
    pub trial_index: usize,
    pub total_job_trials: usize,
    pub document: Value,
    pub row_address: String,
    pub steps_field_id: i32,
    pub steps: Vec<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct CatalogFilter {
    pub q: Option<String>,
    pub agents: Vec<Option<String>>,
    pub providers: Vec<Option<String>>,
    pub models: Vec<Option<String>>,
    pub tasks: Vec<Option<String>>,
    pub sources: Vec<Option<String>>,
    pub dates: Vec<String>,
    pub job_id: Option<String>,
    pub task_name: Option<String>,
    pub agent_name: Option<String>,
    pub sort_by: Option<String>,
    pub sort_order: String,
    pub page: u64,
    pub page_size: u64,
}
