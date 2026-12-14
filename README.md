# trajectory-viewer

A Harbor-style Agent Trajectory Viewer that connects to [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver) via [`duckdb-objclient`](https://crates.io/crates/duckdb-objclient) to browse [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs) metadata (`agent_runs.jobs` / `agent_runs.trials`) and renders each trial's ATIF trajectory and embedded multimodal media directly from its Lance dataset (`dataset_uri`).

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

## Features

- **Harbor Catalog UI**
  - Browse **Jobs**, **Tasks** (aggregated per `(task_name, source, agent, provider, model)`), and **Trials**.
  - Multi-select filters (agent, provider, model, task, time range), keyword search, column visibility toggle, server-side sorting, and pagination.
  - Job detail header with status badge, 5-column metric strip (completed/total trials, imported trials, errors, cost USD, weighted cache hit rate), trial progress breakdown, evaluation cards, and raw `config`/`result` JSON view.
- **ATIF Trajectory Viewer**
  - Navigate between trials in the same job (`← Previous trial` / `Next trial →`).
  - **Trajectory** and lazy-loaded **JSON** (`raw_json`) tabs.
  - Summary header (step count, total cost, input/output tokens, Expand/Collapse all) and horizontal wheel-scrollable step jump bar (`#1 #2 ...`).
  - Per-step cards with collapsible reasoning previews, collapsible system prompts, Markdown + GFM messages, collapsible tool calls & observations, and inline Lance Blob V2 image/audio rendering.
- **Built-in Demo Mode (`--demo`)**
  - Preview the full UI locally with embedded SWE-bench and OSWorld fixtures (including inline screenshot media) without needing a running `duckdb-objserver`.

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
