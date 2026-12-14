use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use duckdb_objclient::config::{DuckdbArgs, LogLevel, QuackClientArgs};
use serde_json::Value;
use tempfile::TempDir;
use trajectory_store_client::{
    ClientConfig, ImportTrajectoryRequest, QuackPoolConfig, TrajectoryStoreClient,
    TrajectoryStoreClientConfig,
};

struct ChildGuard(Child);

impl ChildGuard {
    fn terminate_gracefully(mut self) -> Result<()> {
        #[cfg(unix)]
        {
            let pid = self.0.id().to_string();
            let _ = Command::new("kill").args(["-INT", &pid]).status();
        }
        #[cfg(not(unix))]
        {
            let _ = self.0.kill();
        }

        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.0.try_wait()? {
                if !status.success() {
                    bail!("trajectory-store-server exited with non-zero status: {status}");
                }
                return Ok(());
            }
            if Instant::now() >= deadline {
                let _ = self.0.kill();
                let _ = self.0.wait();
                bail!("timed out waiting for trajectory-store-server graceful shutdown");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    let resp = http.get(url).send().await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("GET {url} failed with {status}: {text}");
    }
    serde_json::from_str(&text).with_context(|| format!("invalid JSON from {url}: {text}"))
}
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

async fn wait_for_health(base_url: &str, child: &mut Child, timeout: Duration) -> Result<()> {
    let http = reqwest::Client::new();
    let url = format!("{base_url}/api/health");
    let deadline = Instant::now() + timeout;

    loop {
        if let Some(status) = child.try_wait()? {
            bail!("trajectory-store-server exited early with status {status}");
        }
        if let Ok(resp) = http.get(&url).send().await
            && resp.status().is_success()
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("timed out waiting for {url}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn write_sample_harbor_job(job_dir: &Path) -> Result<()> {
    let agent_dir = job_dir.join("fix-git__trial001").join("agent");
    fs::create_dir_all(&agent_dir)?;

    let trajectory = serde_json::json!({
        "schema_version": "ATIF-v1.8",
        "session_id": "11111111-1111-4111-8111-111111111111",
        "agent": {
            "name": "cody",
            "version": "0.1.0",
            "model_name": "claude-opus-5-5"
        },
        "steps": [
            {
                "step_id": 1,
                "timestamp": "2026-12-14T00:00:00.000Z",
                "source": "user",
                "message": "Fix the git repository state."
            },
            {
                "step_id": 2,
                "timestamp": "2026-12-14T00:00:01.000Z",
                "source": "agent",
                "model_name": "claude-opus-5-5",
                "message": "Repository repaired and verified."
            }
        ],
        "final_metrics": {
            "total_prompt_tokens": 120,
            "total_completion_tokens": 45,
            "total_cached_tokens": 20,
            "total_cost_usd": 0.002,
            "total_steps": 2
        }
    });

    fs::write(
        agent_dir.join("trajectory.json"),
        serde_json::to_string_pretty(&trajectory)?,
    )?;
    Ok(())
}

/// Fast end-to-end smoke test of `trajectory-store-server viewer --demo` (no DuckDB binary required).
#[tokio::test]
async fn viewer_demo_mode_e2e() -> Result<()> {
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let base_url = format!("http://{listen}");

    let bin = env!("CARGO_BIN_EXE_trajectory-store-server");
    let mut guard = ChildGuard(
        Command::new(bin)
            .args(["viewer", "--demo", "--listen", &listen])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .context("failed to spawn trajectory-store-server")?,
    );

    wait_for_health(&base_url, &mut guard.0, Duration::from_secs(15)).await?;

    let http = reqwest::Client::new();

    let cfg: Value = http
        .get(format!("{base_url}/api/config"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(cfg["mode"], "demo");

    let jobs: Value = http
        .get(format!("{base_url}/api/jobs"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert!(
        jobs["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "expected non-empty demo jobs: {jobs}"
    );

    guard.terminate_gracefully()?;
    Ok(())
}

/// Full end-to-end test:
/// `trajectory-store-server local` -> `TrajectoryStoreClient::import_trajectory`
/// -> Viewer HTTP API (`/api/jobs`, `/api/trials`, `/api/trials/:id/trajectory`, `/api/trials/:id/json`).
#[tokio::test]
#[ignore = "requires duckdb v2.0.1 CLI with community extensions (agent_runs, duck_schema, cache_httpfs, duckdb_object_storage, quack)"]
async fn local_ingest_and_view_e2e() -> Result<()> {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("store");
    let job_dir = tmp.path().join("sample-job");
    let datasets_dir = tmp.path().join("datasets");
    fs::create_dir_all(&datasets_dir)?;
    write_sample_harbor_job(&job_dir)?;

    let viewer_port = free_port();
    let quack_port = free_port();
    let listen = format!("127.0.0.1:{viewer_port}");
    let base_url = format!("http://{listen}");
    let quack_uri = format!("quack:127.0.0.1:{quack_port}");
    let token = "e2e-test-token";

    let bin = env!("CARGO_BIN_EXE_trajectory-store-server");
    let mut guard = ChildGuard(
        Command::new(bin)
            .args([
                "local",
                "--data-dir",
                data_dir.to_str().expect("utf8 data_dir"),
                "--listen",
                &listen,
                "--quack-listen-uri",
                &quack_uri,
                "--quack-token",
                token,
                "--catalog",
                "",
                "--install-extensions",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .context("failed to spawn trajectory-store-server local")?,
    );

    wait_for_health(&base_url, &mut guard.0, Duration::from_secs(90)).await?;

    // 1. Ingest the sample Harbor job via TrajectoryStoreClient.
    let quack_cfg = ClientConfig {
        log_level: LogLevel::Warn.into(),
        session: DuckdbArgs {
            duckdb_bin: "duckdb".into(),
            extension_dir: None,
            install_extensions: true,
        }
        .into_session_config(),
        install_extensions: true,
        quack: QuackClientArgs {
            quack_endpoint: quack_uri.clone(),
            quack_alias: "remote".to_owned(),
            quack_token: Some(token.to_owned()),
            quack_token_file: None,
            quack_disable_ssl: true,
            quack_connect: true,
            quack_heartbeat_timeout: None,
        }
        .into_attach_config()?,
    };
    let store_cfg = TrajectoryStoreClientConfig::new(quack_cfg)
        .with_pool(QuackPoolConfig::default().with_max_size(1))
        .without_catalog();
    let client = TrajectoryStoreClient::connect(store_cfg).await?;

    let imported = client
        .import_trajectory(
            &ImportTrajectoryRequest::new(job_dir.to_string_lossy().into_owned())
                .with_destination(datasets_dir.to_string_lossy().into_owned()),
        )
        .await?;
    assert_eq!(imported.trials_ingested, 1);
    assert_eq!(imported.job_name, "sample-job");
    client.close().await?;

    // 2. Verify metadata and ATIF trajectory through the Viewer HTTP API.
    let http = reqwest::Client::new();

    let jobs = get_json(&http, &format!("{base_url}/api/jobs")).await?;
    let job_items = jobs["items"].as_array().context("missing jobs items")?;
    assert!(
        job_items.iter().any(|j| j["job_id"] == imported.job_id),
        "ingested job {} not found in /api/jobs: {jobs}",
        imported.job_id
    );

    let trials = get_json(
        &http,
        &format!("{base_url}/api/trials?job_id={}", imported.job_id),
    )
    .await?;
    let trial_id = trials["items"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|t| t["trial_id"].as_str())
        .context("missing ingested trial in /api/trials")?
        .to_owned();

    let traj = get_json(
        &http,
        &format!("{base_url}/api/trials/{trial_id}/trajectory"),
    )
    .await?;
    assert_eq!(
        traj["steps"].as_array().map(Vec::len),
        Some(2),
        "expected 2 ATIF steps: {traj}"
    );

    let raw_json = get_json(&http, &format!("{base_url}/api/trials/{trial_id}/json")).await?;
    assert!(
        raw_json.as_str().is_some_and(|s| s.contains("ATIF-v1.8")),
        "expected ATIF-v1.8 in raw_json: {raw_json}"
    );

    guard.terminate_gracefully()?;
    Ok(())
}
