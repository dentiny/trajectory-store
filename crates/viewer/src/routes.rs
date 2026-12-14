use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use url::form_urlencoded;

use crate::catalog::CatalogBackend;
use crate::lance_reader::{read_atif_from_lance, read_media_from_lance, read_raw_json_from_lance};
use crate::models::{AppInfo, AtifTrajectoryResponse, CatalogFilter};

pub struct AppState {
    pub info: AppInfo,
    pub catalog: Arc<dyn CatalogBackend>,
}

pub struct ApiError(StatusCode, String);

impl ApiError {
    fn not_found(msg: impl Into<String>) -> Self {
        Self(StatusCode::NOT_FOUND, msg.into())
    }
    fn bad_request(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

pub fn api_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(|| async { Json(json!({ "status": "ok" })) }))
        .route("/config", get(|State(s): State<Arc<AppState>>| async move { Json(s.info.clone()) }))
        .route("/jobs", get(list_jobs))
        .route("/jobs/filters", get(|State(s): State<Arc<AppState>>| async move { Ok::<_, ApiError>(Json(s.catalog.job_filters().await?)) }))
        .route("/jobs/{job_id}", get(get_job))
        .route("/jobs/{job_id}/tasks", get(list_tasks))
        .route("/jobs/{job_id}/tasks/filters", get(task_filters))
        .route("/trials", get(list_trials))
        .route("/trials/{trial_id}/trajectory", get(get_trajectory))
        .route("/trials/{trial_id}/json", get(get_trajectory_json))
        .route("/trials/{trial_id}/media/{field_id}/{row_address}", get(get_trial_media))
        .with_state(state)
}

fn parse_filter_value(raw: &str) -> Option<String> {
    if raw == "null" {
        return None;
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::String(s)) => Some(s),
        Ok(Value::Null) => None,
        _ => Some(raw.to_owned()),
    }
}

fn parse_filter(raw_query: Option<&str>, default_sort_order: &str) -> CatalogFilter {
    let mut f = CatalogFilter {
        page: 1,
        page_size: 25,
        sort_order: default_sort_order.into(),
        ..Default::default()
    };
    for (k, v) in form_urlencoded::parse(raw_query.unwrap_or("").as_bytes()) {
        match k.as_ref() {
            "q" => f.q = Some(v.into_owned()),
            "agent" => f.agents.push(parse_filter_value(&v)),
            "provider" => f.providers.push(parse_filter_value(&v)),
            "model" => f.models.push(parse_filter_value(&v)),
            "task" => f.tasks.push(parse_filter_value(&v)),
            "source" => f.sources.push(parse_filter_value(&v)),
            "date" => f.dates.push(v.into_owned()),
            "job_id" => f.job_id = Some(v.into_owned()),
            "task_name" => f.task_name = Some(v.into_owned()),
            "agent_name" => f.agent_name = Some(v.into_owned()),
            "sort_by" => f.sort_by = Some(v.into_owned()),
            "sort_order" => f.sort_order = v.into_owned(),
            "page" => if let Ok(p) = v.parse::<u64>() { f.page = p.max(1); },
            "page_size" => if let Ok(ps) = v.parse::<u64>() { f.page_size = ps.clamp(1, 200); },
            _ => {}
        }
    }
    f
}

async fn list_jobs(State(s): State<Arc<AppState>>, RawQuery(qs): RawQuery) -> ApiResult<impl IntoResponse> {
    Ok(Json(s.catalog.list_jobs(&parse_filter(qs.as_deref(), "desc")).await?))
}

async fn get_job(State(s): State<Arc<AppState>>, Path(job_id): Path<String>) -> ApiResult<impl IntoResponse> {
    let job = s.catalog.get_job(&job_id).await?
        .ok_or_else(|| ApiError::not_found(format!("job `{job_id}` not found")))?;
    Ok(Json(job))
}

async fn list_tasks(
    State(s): State<Arc<AppState>>,
    Path(job_id): Path<String>,
    RawQuery(qs): RawQuery,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(s.catalog.list_tasks(&job_id, &parse_filter(qs.as_deref(), "asc")).await?))
}

async fn task_filters(State(s): State<Arc<AppState>>, Path(job_id): Path<String>) -> ApiResult<impl IntoResponse> {
    Ok(Json(s.catalog.task_filters(&job_id).await?))
}

async fn list_trials(State(s): State<Arc<AppState>>, RawQuery(qs): RawQuery) -> ApiResult<impl IntoResponse> {
    Ok(Json(s.catalog.list_trials(&parse_filter(qs.as_deref(), "desc")).await?))
}

async fn get_trajectory(State(s): State<Arc<AppState>>, Path(trial_id): Path<String>) -> ApiResult<impl IntoResponse> {
    let trial = s.catalog.get_trial(&trial_id).await?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;
    let (prev_trial_id, next_trial_id, trial_index, total_job_trials) =
        s.catalog.trial_neighbors(&trial.job_id, &trial.trial_id).await?;
    let loaded = match s.catalog.read_demo_trajectory(&trial.trial_id).await? {
        Some(demo) => demo,
        None => read_atif_from_lance(&trial.dataset_uri, &trial.trial_id).await?,
    };
    Ok(Json(AtifTrajectoryResponse {
        trial, prev_trial_id, next_trial_id, trial_index, total_job_trials,
        document: loaded.document,
        row_address: loaded.row_address,
        steps_field_id: loaded.steps_field_id,
        steps: loaded.steps,
    }))
}

async fn get_trajectory_json(State(s): State<Arc<AppState>>, Path(trial_id): Path<String>) -> ApiResult<impl IntoResponse> {
    let trial = s.catalog.get_trial(&trial_id).await?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;
    let raw = match s.catalog.read_demo_raw_json(&trial.trial_id).await? {
        Some(demo) => demo,
        None => read_raw_json_from_lance(&trial.dataset_uri).await?,
    };
    Ok(Json(raw))
}

#[derive(Deserialize)]
struct MediaQuery {
    index: Option<String>,
}

async fn get_trial_media(
    State(s): State<Arc<AppState>>,
    Path((trial_id, field_id, row_address)): Path<(String, i32, u64)>,
    Query(query): Query<MediaQuery>,
) -> ApiResult<Response> {
    let trial = s.catalog.get_trial(&trial_id).await?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;
    let media = match s.catalog.read_demo_media(&trial.trial_id).await? {
        Some(demo) => demo,
        None => {
            let index_path: Vec<usize> = query
                .index
                .unwrap_or_default()
                .split(',')
                .filter(|p| !p.is_empty())
                .map(str::parse)
                .collect::<Result<_, _>>()
                .map_err(|_| ApiError::bad_request("invalid `index` query parameter"))?;
            read_media_from_lance(&trial.dataset_uri, field_id, row_address, &index_path).await?
        }
    };
    let mut resp = media.bytes.into_response();
    resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(media.content_type));
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
    Ok(resp)
}
