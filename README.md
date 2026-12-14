# trajectory-viewer

A Harbor-style Agent Trajectory Viewer that connects to [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver) via [`duckdb-objclient`](https://crates.io/crates/duckdb-objclient) to browse [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs) metadata (`agent_runs.jobs` / `agent_runs.trials`) and renders each trial's ATIF trajectory and embedded multimodal media directly from its Lance dataset (`dataset_uri`).

## UI Overview

### Harbor Catalog — Jobs

Browse all ingested Harbor jobs with status pills, multi-select filters (agent, provider, model, time range), column visibility control, sorting, and pagination.

![Harbor Catalog Jobs list](docs/images/harbor-jobs.png)

### Harbor Catalog — Job Detail

Inspect job-level metrics (completed/total trials, errors, cost USD, weighted cache hit rate), trial progress, evaluation cards, task-level aggregations (`Results`), per-trial outcomes (`Trials`), and raw `config`/`result` JSON (`Config`).

![Harbor Catalog Job Detail](docs/images/harbor-job-detail.png)

### ATIF / Lance Trajectory Viewer

Clicking any trial opens its ATIF trajectory loaded directly from the trial's `.lance` dataset (`dataset_uri`), with `Previous`/`Next` trial navigation, `Trajectory`/`JSON` tabs, horizontal step jump bar, collapsible reasoning/system prompt/tool calls/observations, and inline Lance Blob V2 media.

![ATIF Trajectory Viewer header and step navigation](docs/images/atif-viewer-multimodal.png)

![ATIF Trajectory Viewer multimodal step with inline screenshot](docs/images/atif-viewer-steps.png)

## Architecture

```text
Browser (React + TypeScript)
  │  Harbor Catalog (Jobs / Tasks / Trials) + ATIF Trajectory Viewer
  ▼  HTTP JSON & Media
trajectory-viewer (Rust + Axum)
  ├── Metadata Queries ──► duckdb-objclient (AsyncQuackClient) ──quack──► duckdb-objserver
  └── ATIF & Media     ──► lance crate ─────────────────────────FS/S3───► <dataset_uri>.lance
```

- **Client-only**: `trajectory-viewer` does not manage or host `duckdb-objserver`. Point it at an existing `duckdb-objserver` Quack endpoint using CLI flags.
- **Zero-copy trajectory storage**: DuckDB holds queryable Harbor job/trial metadata and each trial's `dataset_uri`; steps, `raw_json`, and Blob V2 images/audio are loaded on demand from the referenced `.lance` dataset.

## Usage

### Demo mode (no `duckdb-objserver` required)

```bash
trajectory-viewer --demo --listen 127.0.0.1:8080
```

### Connect to `duckdb-objserver`

All configuration is passed via CLI flags (grouped under `Server`, `Catalog`, and `DuckDB Client`):

```bash
trajectory-viewer \
  --listen 127.0.0.1:8080 \
  --catalog objdb \
  --schema agent_runs \
  --quack-endpoint quack:127.0.0.1:9494 \
  --quack-token dev-token
```

Run `trajectory-viewer --help` to inspect all available flags (`--quack-token-file`, `--quack-pool-size`, `--duckdb-bin`, `--static-dir`, etc.).

## API Endpoints

| Endpoint | Description |
| --- | --- |
| `GET /api/health` | Health check |
| `GET /api/config` | Active viewer mode (`demo` or `quack`), catalog, schema, and endpoint |
| `GET /api/jobs` | Paginated, filterable, sortable job summaries |
| `GET /api/jobs/filters` | Distinct agent, provider, and model filter options |
| `GET /api/jobs/:job_id` | Job detail including raw `config` and `result` JSON |
| `GET /api/jobs/:job_id/tasks` | Task-level aggregations within a job |
| `GET /api/jobs/:job_id/tasks/filters` | Filter options scoped to a job |
| `GET /api/trials` | Paginated, filterable, sortable trial summaries |
| `GET /api/trials/:trial_id/trajectory` | ATIF trajectory document, decoded steps, and job-neighbor trial IDs |
| `GET /api/trials/:trial_id/json` | Raw ATIF `raw_json` string (loaded lazily) |
| `GET /api/trials/:trial_id/media/:field_id/:row_address?index=...` | Stream embedded Lance Blob V2 image/audio media |
