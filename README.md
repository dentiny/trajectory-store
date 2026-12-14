# trajectory-store

Agent trajectory storage, ingestion, and Harbor-style web viewer built on [`duckdb-objserver`](https://github.com/dentiny/duckdb-objserver), [`duckdb-objclient`](https://crates.io/crates/duckdb-objclient), [`duckdb_agent_runs`](https://github.com/dentiny/duckdb_agent_runs), and Lance ATIF datasets.

## Workspace Layout

| Path | Package | Purpose |
| --- | --- | --- |
| `crates/client` | `trajectory-store-client` | Rust client library wrapping `duckdb-objclient` to ingest agent trajectories (`duckdb_agent_runs`) into DuckDB metadata and object storage / local filesystem Lance datasets. |
| `crates/cli` | `trajectory-store-cli` | CLI for importing local or remote (`s3://`, `gs://`) trajectory directories into a running `duckdb-objserver`. |
| `crates/viewer` | `trajectory-store-viewer` | Axum API + static frontend server (`lib` + `bin`) that queries `agent_runs.jobs` / `agent_runs.trials` and renders ATIF trajectories and embedded Lance Blob V2 multimodal media. |
| `crates/server` | `trajectory-store-server` | Unified server entrypoint that runs the web viewer and will optionally launch and manage `duckdb-objserver`. |
| `frontend` | `trajectory-store-frontend` | React + TypeScript + Vite web UI for Harbor Catalog and ATIF Trajectory Viewer. |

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
Agent Harness / Ingestor
  └── trajectory-store-client ──quack──► duckdb-objserver (duckdb_agent_runs)
                                           ├── Metadata (agent_runs.jobs / trials)
                                           └── ATIF Lance datasets (FS / S3)

Browser (React + TypeScript)
  │  Harbor Catalog (Jobs / Tasks / Trials) + ATIF Trajectory Viewer
  ▼  HTTP JSON & Media
trajectory-store-server / trajectory-store-viewer (Rust + Axum)
  ├── Metadata Queries ──► duckdb-objclient (AsyncQuackClient) ──quack──► duckdb-objserver
  └── ATIF & Media     ──► lance crate ─────────────────────────FS/S3───► <dataset_uri>.lance
```

- **Zero-copy trajectory storage**: DuckDB holds queryable Harbor job/trial metadata and each trial's `dataset_uri`; steps, `raw_json`, and Blob V2 images/audio are loaded on demand from the referenced `.lance` dataset.

## Usage

### Local mode (zero-config embedded `duckdb-objserver` + web viewer)

```bash
# Default data directory: ./.trajectory-store
cargo run -p trajectory-store-server -- local

# Or pass a custom directory path
cargo run -p trajectory-store-server -- local /tmp/my-trajectory-store
```

Starts an embedded `duckdb-objserver` backed by `./.trajectory-store` (or the given `DATA_DIR` / `--data-dir`), listening on `quack:127.0.0.1:9494` (default token `local-dev-token`), alongside the web viewer on `http://127.0.0.1:8080`. The resolved data path, Quack endpoint, token, and viewer URL are printed on startup.

### Object-storage mode (embedded `duckdb-objserver` + optional web viewer)

```bash
cargo run -p trajectory-store-server -- objstore \
  --objfs-backend s3 \
  --s3-bucket my-bucket \
  --s3-region us-east-1 \
  --quack-listen-uri quack:127.0.0.1:9494 \
  --quack-token dev-token \
  --listen 127.0.0.1:8080
```

Pass `--no-viewer` to run only the embedded `duckdb-objserver`.

### Viewer-only mode (external `duckdb-objserver` or `--demo`)

```bash
# Demo mode (no duckdb-objserver required)
cargo run -p trajectory-store-server -- viewer --demo --listen 127.0.0.1:8080

# Connect to an existing duckdb-objserver
cargo run -p trajectory-store-server -- viewer \
  --listen 127.0.0.1:8080 \
  --catalog objdb \
  --schema agent_runs \
  --quack-endpoint quack:127.0.0.1:9494 \
  --quack-token dev-token
```

Run `cargo run -p trajectory-store-server -- <local|objstore|viewer> --help` to inspect all available flags for each mode.

### Importing trajectories via CLI (`trajectory-store-cli`)

With `duckdb-objserver` (or `trajectory-store-server local` / `objstore`) already running, import one or more local Harbor job directories or remote prefixes (`s3://`, `gs://`):

```bash
# Import a local trajectory directory into a local server
cargo run -p trajectory-store-cli -- import /path/to/my-job \
  --destination /path/to/datasets \
  --quack-endpoint quack:127.0.0.1:9494 \
  --quack-token local-dev-token

# Import from S3 with JSON output
cargo run -p trajectory-store-cli -- import s3://my-bucket/jobs/run-1 \
  --destination s3://my-bucket/datasets \
  --quack-endpoint quack:127.0.0.1:9494 \
  --quack-token dev-token \
  --json
```

### Single-binary release (embedded frontend + DuckDB server + web viewer)

Build the frontend once and compile `trajectory-store-server` with `--features embed-frontend` to bundle the React UI (`crates/viewer/frontend-dist`), the Axum viewer API / Lance reader, and the embedded `duckdb-objserver` orchestration into a single executable:

```bash
(cd frontend && npm ci && npm run build)
cargo build --release -p trajectory-store-server --features embed-frontend
```

You can then copy and run `./target/release/trajectory-store-server` anywhere on its own — no Node.js, no external `frontend-dist` directory, and no separate `duckdb-objserver` binary required:

```bash
# Start embedded duckdb-objserver + web viewer in local mode (defaults to ./.trajectory-store)
./target/release/trajectory-store-server local [/path/to/data-dir]

# Or with S3 object-storage backend
./target/release/trajectory-store-server objstore \
  --objfs-backend s3 --s3-bucket my-bucket --s3-region us-east-1 --quack-token dev-token
```

**Runtime requirement**: only the `duckdb` CLI (`v2.0.1`) needs to be available on `PATH` (or passed via `--duckdb-bin`).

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
