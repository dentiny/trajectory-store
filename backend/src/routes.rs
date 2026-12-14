use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

use crate::catalog::CatalogBackend;
use crate::lance_reader::{
    read_atif_from_lance, read_media_from_lance, read_raw_json_from_lance,
};
use crate::models::{AppInfo, AtifTrajectoryResponse, CatalogFilter};

pub struct AppState {
    pub info: AppInfo,
    pub catalog: Arc<dyn CatalogBackend>,
}

pub struct ApiError(StatusCode, String);

impl ApiError {
    fn internal(err: anyhow::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }

    fn not_found(msg: impl Into<String>) -> Self {
        Self(StatusCode::NOT_FOUND, msg.into())
    }

    fn bad_request(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

pub fn api_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/config", get(config))
        .route("/jobs", get(list_jobs))
        .route("/jobs/filters", get(job_filters))
        .route("/jobs/{job_id}", get(get_job))
        .route("/jobs/{job_id}/tasks", get(list_tasks))
        .route("/jobs/{job_id}/tasks/filters", get(task_filters))
        .route("/trials", get(list_trials))
        .route("/trials/{trial_id}/trajectory", get(get_trajectory))
        .route("/trials/{trial_id}/json", get(get_trajectory_json))
        .route(
            "/trials/{trial_id}/media/{field_id}/{row_address}",
            get(get_trial_media),
        )
        .with_state(state)
}

async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok" }))
}

async fn config(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.info.clone())
}

fn parse_filter_value(raw: &str) -> Option<String> {
    if raw == "null" {
        return None;
    }
    if let Ok(serde_json::Value::String(s)) = serde_json::from_str::<serde_json::Value>(raw) {
        return Some(s);
    }
    if let Ok(serde_json::Value::Null) = serde_json::from_str::<serde_json::Value>(raw) {
        return None;
    }
    Some(raw.to_owned())
}

fn parse_catalog_filter(raw_query: Option<&str>) -> CatalogFilter {
    let mut filter = CatalogFilter {
        page: 1,
        page_size: 25,
        sort_order: "desc".into(),
        ..Default::default()
    };
    let Some(qs) = raw_query else {
        return filter;
    };
    for (k, v) in url_decode_pairs(qs) {
        match k.as_str() {
            "q" => filter.q = Some(v),
            "agent" => filter.agents.push(parse_filter_value(&v)),
            "provider" => filter.providers.push(parse_filter_value(&v)),
            "model" => filter.models.push(parse_filter_value(&v)),
            "task" => filter.tasks.push(parse_filter_value(&v)),
            "source" => filter.sources.push(parse_filter_value(&v)),
            "date" => filter.dates.push(v),
            "job_id" => filter.job_id = Some(v),
            "task_name" => filter.task_name = Some(v),
            "agent_name" => filter.agent_name = Some(v),
            "sort_by" => filter.sort_by = Some(v),
            "sort_order" => filter.sort_order = v,
            "page" => {
                if let Ok(p) = v.parse::<u64>() {
                    filter.page = p.max(1);
                }
            }
            "page_size" => {
                if let Ok(ps) = v.parse::<u64>() {
                    filter.page_size = ps.clamp(1, 200);
                }
            }
            _ => {}
        }
    }
    filter
}

fn url_decode_pairs(qs: &str) -> Vec<(String, String)> {
    qs.split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(b) = u8::from_str_radix(hex, 16) {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn list_jobs(
    State(state): State<Arc<AppState>>,
    RawQuery(qs): RawQuery,
) -> Result<impl IntoResponse, ApiError> {
    let filter = parse_catalog_filter(qs.as_deref());
    let page = state
        .catalog
        .list_jobs(&filter)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(page))
}

async fn job_filters(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, ApiError> {
    let filters = state
        .catalog
        .job_filters()
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(filters))
}

async fn get_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let job = state
        .catalog
        .get_job(&job_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found(format!("job `{job_id}` not found")))?;
    Ok(Json(job))
}

async fn list_tasks(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
    RawQuery(qs): RawQuery,
) -> Result<impl IntoResponse, ApiError> {
    let mut filter = parse_catalog_filter(qs.as_deref());
    if qs.as_deref().is_none_or(|s| !s.contains("sort_order=")) {
        filter.sort_order = "asc".into();
    }
    let page = state
        .catalog
        .list_tasks(&job_id, &filter)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(page))
}

async fn task_filters(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let filters = state
        .catalog
        .task_filters(&job_id)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(filters))
}

async fn list_trials(
    State(state): State<Arc<AppState>>,
    RawQuery(qs): RawQuery,
) -> Result<impl IntoResponse, ApiError> {
    let filter = parse_catalog_filter(qs.as_deref());
    let page = state
        .catalog
        .list_trials(&filter)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(page))
}

async fn get_trajectory(
    State(state): State<Arc<AppState>>,
    Path(trial_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let trial = state
        .catalog
        .get_trial(&trial_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;

    let (prev_trial_id, next_trial_id, trial_index, total_job_trials) = state
        .catalog
        .trial_neighbors(&trial.job_id, &trial.trial_id)
        .await
        .map_err(ApiError::internal)?;

    let loaded = if let Some(demo) = state
        .catalog
        .read_demo_trajectory(&trial.trial_id)
        .await
        .map_err(ApiError::internal)?
    {
        demo
    } else {
        read_atif_from_lance(&trial.dataset_uri, &trial.trial_id)
            .await
            .map_err(ApiError::internal)?
    };

    Ok(Json(AtifTrajectoryResponse {
        trial,
        prev_trial_id,
        next_trial_id,
        trial_index,
        total_job_trials,
        document: loaded.document,
        row_address: loaded.row_address,
        steps_field_id: loaded.steps_field_id,
        steps: loaded.steps,
    }))
}

async fn get_trajectory_json(
    State(state): State<Arc<AppState>>,
    Path(trial_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let trial = state
        .catalog
        .get_trial(&trial_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;

    let raw = if let Some(demo) = state
        .catalog
        .read_demo_raw_json(&trial.trial_id)
        .await
        .map_err(ApiError::internal)?
    {
        demo
    } else {
        read_raw_json_from_lance(&trial.dataset_uri)
            .await
            .map_err(ApiError::internal)?
    };

    Ok(Json(raw))
}

#[derive(Deserialize)]
struct MediaQuery {
    index: Option<String>,
}

async fn get_trial_media(
    State(state): State<Arc<AppState>>,
    Path((trial_id, field_id, row_address)): Path<(String, i32, u64)>,
    Query(query): Query<MediaQuery>,
) -> Result<Response, ApiError> {
    let trial = state
        .catalog
        .get_trial(&trial_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found(format!("trial `{trial_id}` not found")))?;

    let media = if let Some(demo) = state
        .catalog
        .read_demo_media(&trial.trial_id)
        .await
        .map_err(ApiError::internal)?
    {
        demo
    } else {
        let index_path: Vec<usize> = query
            .index
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<usize>())
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| ApiError::bad_request("invalid `index` query parameter"))?;

        read_media_from_lance(&trial.dataset_uri, field_id, row_address, &index_path)
            .await
            .map_err(ApiError::internal)?
    };

    let mut resp = media.bytes.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(media.content_type),
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );
    Ok(resp)
}
