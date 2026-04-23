use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::UNIX_EPOCH,
};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use reqwest::Client;
use telemetry_common::{
    IngestBatch, LogEvent, MetricEvent, PanicEvent, TelemetryEnvelope, TelemetryKind, TelemetryPayload, TraceEvent,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{broadcast, mpsc},
    time::{interval, sleep, Duration},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkerBackend {
    Synthetic,
    Hcsn,
    External,
}

#[derive(Debug)]
struct HcsnMeta {
    omega: f32,
    knots: u32,
    max_coh: f32,
    coordination: f32,
    chain_length: u32,
}

impl WorkerBackend {
    fn from_env() -> Self {
        match std::env::var("WORKER_BACKEND")
            .unwrap_or_else(|_| "synthetic".to_string())
            .to_ascii_lowercase()
            .as_str()
        {
            "hcsn" => Self::Hcsn,
            "external" | "watch" => Self::External,
            _ => Self::Synthetic,
        }
    }
}

#[derive(Clone)]
struct TelemetryPusher {
    worker_id: String,
    trace_id: String,
    seq: Arc<AtomicU64>,
    tx: mpsc::Sender<TelemetryEnvelope>,
}

impl TelemetryPusher {
    fn new(worker_id: String, ingest_url: String) -> Self {
        let (tx, rx) = mpsc::channel(2048);
        let trace_id = Uuid::new_v4().to_string();
        tokio::spawn(export_loop(worker_id.clone(), ingest_url, rx));

        Self {
            worker_id,
            trace_id,
            seq: Arc::new(AtomicU64::new(1)),
            tx,
        }
    }

    async fn log_line(&self, span_id: &str, level: &str, message: impl Into<String>, module: &str) {
        let event = self.envelope(
            span_id,
            TelemetryKind::Log,
            TelemetryPayload::Log(LogEvent {
                level: level.to_string(),
                message: message.into(),
                module: module.to_string(),
            }),
        );
        let _ = self.tx.send(event).await;
    }

    async fn trace(&self, span_id: &str, stage: impl Into<String>, detail: impl Into<String>) {
        let event = self.envelope(
            span_id,
            TelemetryKind::Trace,
            TelemetryPayload::Trace(TraceEvent {
                stage: stage.into(),
                detail: detail.into(),
            }),
        );
        let _ = self.tx.send(event).await;
    }

    async fn metric(
        &self,
        span_id: &str,
        cpu_pct: f32,
        ram_mb: f32,
        progress_pct: f32,
        hcsn_meta: Option<HcsnMeta>,
    ) {
        let event = self.envelope(
            span_id,
            TelemetryKind::Metric,
            TelemetryPayload::Metric(MetricEvent {
                cpu_pct,
                ram_mb,
                progress_pct,
                omega: hcsn_meta.as_ref().map(|m| m.omega),
                knots: hcsn_meta.as_ref().map(|m| m.knots),
                max_coh: hcsn_meta.as_ref().map(|m| m.max_coh),
                coordination: hcsn_meta.as_ref().map(|m| m.coordination),
                chain_length: hcsn_meta.as_ref().map(|m| m.chain_length),
            }),
        );
        let _ = self.tx.send(event).await;
    }

    async fn panic(&self, span_id: &str, reason: impl Into<String>, last_state: impl Into<String>) {
        let event = self.envelope(
            span_id,
            TelemetryKind::Panic,
            TelemetryPayload::Panic(PanicEvent {
                reason: reason.into(),
                last_state: last_state.into(),
            }),
        );
        let _ = self.tx.send(event).await;
    }

    fn envelope(&self, span_id: &str, kind: TelemetryKind, payload: TelemetryPayload) -> TelemetryEnvelope {
        TelemetryEnvelope {
            event_id: Uuid::new_v4(),
            worker_id: self.worker_id.clone(),
            span_id: span_id.to_string(),
            trace_id: self.trace_id.clone(),
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            ts: Utc::now(),
            kind,
            payload,
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "gantry_supervisor=info".to_string()))
        .json()
        .init();

    let backend = WorkerBackend::from_env();
    let worker_count = env_u16("WORKER_COUNT", 5) as usize;
    let worker_prefix = std::env::var("WORKER_PREFIX").unwrap_or_else(|_| "worker".to_string());
    let panic_step = env_u32_opt("PANIC_AT_STEP");
    let restart_workers = env_bool("RESTART_WORKERS", true);
    let ingest_url = std::env::var("INGEST_URL").unwrap_or_else(|_| "http://127.0.0.1:8080/ingest/json".to_string());
    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        let path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("observer.db");
        format!("sqlite://{}?mode=rwc", path.display())
    });

    let hcsn_bin = std::env::var("HCSN_BIN").unwrap_or_else(|_| "run_simulation".to_string());
    let hcsn_steps = env_u32("HCSN_STEPS", 60_000);
    let hcsn_p_create = env_f64("HCSN_P_CREATE", 0.64);
    let seed_start = env_u64("SEED_START", 1);
    let hcsn_root = PathBuf::from(
        std::env::var("HCSN_ROOT").unwrap_or_else(|_| "/home/saif/antigravity/hcsn-rust".to_string()),
    );
    let hcsn_exports_dir = PathBuf::from(
        std::env::var("HCSN_EXPORTS_DIR")
            .unwrap_or_else(|_| hcsn_root.join("exports").display().to_string()),
    );

    ensure_binaries_built(backend, &hcsn_root, &hcsn_bin).await?;

    let mut observer = spawn_observer(&bind_addr, &db_url).await?;
    tracing::info!(%bind_addr, worker_count, ?backend, "gantry stack started");
    sleep(Duration::from_secs(1)).await;

    let (shutdown_tx, _) = broadcast::channel::<()>(8);
    let mut handles = Vec::with_capacity(worker_count);

    if backend == WorkerBackend::External {
        let mut rx = shutdown_tx.subscribe();
        let ingest_url = ingest_url.clone();
        let exports_dir = hcsn_exports_dir.clone();
        handles.push(tokio::spawn(async move {
            watch_hcsn_exports(exports_dir, ingest_url, &mut rx).await
        }));
    } else {
        for idx in 1..=worker_count {
            let worker_id = format!("{worker_prefix}-{idx}");
            let mut rx = shutdown_tx.subscribe();
            let ingest_url = ingest_url.clone();
            let worker_panic_step = panic_step.filter(|_| idx == 1);
            let hcsn_root = hcsn_root.clone();
            let hcsn_bin = hcsn_bin.clone();
            let worker_seed = seed_start + (idx as u64) - 1;

            handles.push(tokio::spawn(async move {
                let pusher = TelemetryPusher::new(worker_id.clone(), ingest_url.clone());

                loop {
                    let mut child = match backend {
                        WorkerBackend::Synthetic => {
                            spawn_synthetic_agent(&worker_id, &ingest_url, worker_panic_step).await?
                        }
                        WorkerBackend::Hcsn => {
                            spawn_hcsn_worker(&hcsn_root, &hcsn_bin, hcsn_steps, hcsn_p_create, worker_seed).await?
                        }
                        WorkerBackend::External => unreachable!(),
                    };

                    let span_id = Uuid::new_v4().to_string();
                    pusher
                        .trace(&span_id, "worker_start", format!("backend={backend:?}"))
                        .await;
                    tracing::info!(worker_id = %worker_id, ?backend, "worker launched");

                    let stdout_task = if backend == WorkerBackend::Hcsn {
                        if let Some(stdout) = child.stdout.take() {
                            let pusher = pusher.clone();
                            let worker_id = worker_id.clone();
                            Some(tokio::spawn(async move {
                                let mut lines = BufReader::new(stdout).lines();
                                while let Ok(Some(line)) = lines.next_line().await {
                                    handle_hcsn_line(&pusher, &worker_id, &line, hcsn_steps).await;
                                }
                            }))
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let stderr_task = if backend == WorkerBackend::Hcsn {
                        if let Some(stderr) = child.stderr.take() {
                            let pusher = pusher.clone();
                            let span_id = Uuid::new_v4().to_string();
                            Some(tokio::spawn(async move {
                                let mut lines = BufReader::new(stderr).lines();
                                while let Ok(Some(line)) = lines.next_line().await {
                                    pusher.log_line(&span_id, "ERROR", line, "hcsn-rust.stderr").await;
                                }
                            }))
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    tokio::select! {
                        _ = rx.recv() => {
                            terminate_child(&mut child, &format!("worker:{worker_id}")).await;
                            break;
                        }
                        status = child.wait() => {
                            if let Some(t) = stdout_task {
                                let _ = t.await;
                            }
                            if let Some(t) = stderr_task {
                                let _ = t.await;
                            }

                            match status {
                                Ok(s) if s.success() => {
                                    tracing::info!(worker_id = %worker_id, status = %s, "worker exited normally");
                                }
                                Ok(s) => {
                                    let msg = format!("worker exited with status {s}");
                                    tracing::warn!(worker_id = %worker_id, "{msg}");
                                    pusher.panic(&span_id, "worker_exit_nonzero", msg).await;
                                }
                                Err(e) => {
                                    let msg = format!("worker wait failed: {e}");
                                    tracing::error!(worker_id = %worker_id, "{msg}");
                                    pusher.panic(&span_id, "worker_wait_failed", msg).await;
                                }
                            }

                            if !restart_workers {
                                break;
                            }
                            sleep(Duration::from_secs(1)).await;
                        }
                    }
                }

                Ok::<(), anyhow::Error>(())
            }));
        }
    }

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("received ctrl-c, shutting down gantry stack");
        }
        status = observer.wait() => {
            match status {
                Ok(s) => tracing::error!(status = %s, "observer exited unexpectedly"),
                Err(e) => tracing::error!(error = %e, "observer process wait failed"),
            }
        }
    }

    let _ = shutdown_tx.send(());
    for handle in handles {
        if let Err(err) = handle.await {
            tracing::error!(error = %err, "worker supervisor task join failed");
        }
    }

    terminate_child(&mut observer, "observer").await;
    Ok(())
}

async fn handle_hcsn_line(pusher: &TelemetryPusher, worker_id: &str, line: &str, total_steps: u32) {
    let span_id = Uuid::new_v4().to_string();
    let level = if line.contains("[ERROR]") || line.to_ascii_lowercase().contains("panic") {
        "ERROR"
    } else {
        "INFO"
    };

    pusher.log_line(&span_id, level, line.to_string(), "hcsn-rust").await;

    if line.contains("RUN STARTED") {
        pusher
            .trace(&span_id, "hcsn_run_started", format!("worker_id={worker_id}"))
            .await;
    }
    if line.contains("FINISHED") {
        pusher.trace(&span_id, "hcsn_finished", "run completed").await;
    }
    if level == "ERROR" {
        pusher
            .panic(&span_id, "hcsn_error_line", line.to_string())
            .await;
    }

    if let Some(meta) = parse_progress_row(line) {
        let progress_pct = if total_steps > 0 {
            ((meta.time as f32 / total_steps as f32) * 100.0).min(100.0)
        } else {
            0.0
        };
        let ram_mb_proxy = meta.vertices as f32;
        let cpu_proxy = if meta.step_ms > 0.0 {
            ((1000.0 / meta.step_ms) * 10.0).min(100.0)
        } else {
            meta.acc_pct.clamp(0.0, 100.0)
        };
        pusher
            .metric(
                &span_id,
                cpu_proxy,
                ram_mb_proxy,
                progress_pct,
                Some(HcsnMeta {
                    omega: meta.omega,
                    knots: meta.knots,
                    max_coh: meta.max_coh,
                    coordination: meta.coordination,
                    chain_length: meta.chain_length,
                }),
            )
            .await;
        pusher
            .trace(
                &span_id,
                "hcsn_progress",
                format!("vertices={} knots={} acc_pct={:.1}", meta.vertices, meta.knots, meta.acc_pct),
            )
            .await;
    }
}

#[derive(Debug)]
struct RawProgress {
    time: u32,
    vertices: u32,
    acc_pct: f32,
    knots: u32,
    step_ms: f32,
    omega: f32,
    max_coh: f32,
    coordination: f32,
    chain_length: u32,
}

fn parse_progress_row(line: &str) -> Option<RawProgress> {
    if !line.contains('|') || !line.chars().next()?.is_ascii_digit() && !line.starts_with(' ') {
        return None;
    }

    let cols = line.split('|').map(|s| s.trim()).collect::<Vec<_>>();
    if cols.len() < 12 {
        return None;
    }

    let time = cols[0].parse::<u32>().ok()?;
    let vertices = cols[1].parse::<u32>().ok()?;
    let coordination = cols[2].parse::<f32>().ok()?;
    let chain_length = cols[4].parse::<u32>().ok()?;
    let acc_pct = cols[6].trim_end_matches('%').parse::<f32>().ok()?;
    let omega = cols[7].parse::<f32>().ok()?;
    let knots = cols[8].parse::<u32>().ok()?; // valid_knots
    let max_coh = cols[10].parse::<f32>().ok()?;
    let step_ms = cols[11].parse::<f32>().ok()?;

    Some(RawProgress {
        time,
        vertices,
        acc_pct,
        knots,
        step_ms,
        omega,
        max_coh,
        coordination,
        chain_length,
    })
}

async fn export_loop(worker_id: String, ingest_url: String, mut rx: mpsc::Receiver<TelemetryEnvelope>) {
    let client = Client::builder()
        .pool_max_idle_per_host(16)
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .expect("http client");

    let mut ticker = interval(Duration::from_millis(250));
    let mut buffer = Vec::with_capacity(64);

    loop {
        tokio::select! {
            maybe = rx.recv() => {
                match maybe {
                    Some(ev) => {
                        buffer.push(ev);
                        if buffer.len() >= 64 {
                            flush_batch(&client, &ingest_url, &worker_id, &mut buffer).await;
                        }
                    }
                    None => {
                        if !buffer.is_empty() {
                            flush_batch(&client, &ingest_url, &worker_id, &mut buffer).await;
                        }
                        return;
                    }
                }
            }
            _ = ticker.tick() => {
                if !buffer.is_empty() {
                    flush_batch(&client, &ingest_url, &worker_id, &mut buffer).await;
                }
            }
        }
    }
}

async fn flush_batch(client: &Client, ingest_url: &str, worker_id: &str, buffer: &mut Vec<TelemetryEnvelope>) {
    let batch = IngestBatch {
        worker_id: worker_id.to_string(),
        events: std::mem::take(buffer),
    };

    let res = client.post(ingest_url).json(&batch).send().await;
    if let Err(err) = res.and_then(|r| r.error_for_status()) {
        tracing::error!(worker_id = %worker_id, error = %err, "failed to send telemetry batch");
    }
}

async fn ensure_binaries_built(backend: WorkerBackend, hcsn_root: &Path, hcsn_bin: &str) -> Result<()> {
    let mut args = vec!["build", "-p", "observer-server", "-p", "gantry-supervisor"];
    if backend == WorkerBackend::Synthetic {
        args.extend(["-p", "agent-producer"]);
    }

    let status = Command::new("cargo")
        .args(args)
        .status()
        .await
        .context("failed to launch cargo build")?;
    if !status.success() {
        bail!("cargo build failed with status {status}");
    }

    if backend == WorkerBackend::Hcsn {
        let status = Command::new("cargo")
            .args([
                "build",
                "--release",
                "--manifest-path",
                &format!("{}/Cargo.toml", hcsn_root.display()),
                "--bin",
                hcsn_bin,
            ])
            .status()
            .await
            .context("failed to build hcsn-rust release binary")?;
        if !status.success() {
            bail!("hcsn-rust release build failed with status {status}");
        }
    }

    Ok(())
}

async fn watch_hcsn_exports(
    exports_dir: PathBuf,
    ingest_url: String,
    shutdown_rx: &mut broadcast::Receiver<()>,
) -> Result<()> {
    tracing::info!(path = %exports_dir.display(), "watching hcsn exports directory");
    let mut tick = interval(Duration::from_secs(2));
    let mut seen: HashMap<PathBuf, (u64, u64)> = HashMap::new();
    let mut pushers: HashMap<String, TelemetryPusher> = HashMap::new();

    loop {
        tokio::select! {
            _ = shutdown_rx.recv() => {
                tracing::info!("stopping hcsn exports watcher");
                break;
            }
            _ = tick.tick() => {
                let Ok(entries) = fs::read_dir(&exports_dir) else { continue; };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|v| v.to_str()) != Some("json") {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue; };
                    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                    let sig = (mtime, meta.len());
                    if seen.get(&path) == Some(&sig) {
                        continue;
                    }
                    seen.insert(path.clone(), sig);

                    let Ok(raw) = fs::read_to_string(&path) else { continue; };
                    let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else { continue; };
                    let worker_id = worker_from_export_path(&path);
                    let pusher = pushers
                        .entry(worker_id.clone())
                        .or_insert_with(|| TelemetryPusher::new(worker_id.clone(), ingest_url.clone()))
                        .clone();
                    emit_export_telemetry(&pusher, &path, &json).await;
                }
            }
        }
    }

    Ok(())
}

fn worker_from_export_path(path: &Path) -> String {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return "hcsn-external".to_string();
    };
    if let Some(idx) = name.rfind("_s") {
        let tail = &name[idx + 2..];
        let seed = tail
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>();
        if !seed.is_empty() {
            return format!("seed-{seed}");
        }
    }
    "hcsn-external".to_string()
}

async fn emit_export_telemetry(pusher: &TelemetryPusher, path: &Path, json: &serde_json::Value) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("unknown.json");
    let span_id = Uuid::new_v4().to_string();

    if name.starts_with("particle_lifetimes") {
        if let Some(items) = json.as_array() {
            let total = items.len();
            let candidates = items
                .iter()
                .filter(|v| v.get("particle_candidate").and_then(|x| x.as_bool()) == Some(true))
                .count();
            let max_age = items
                .iter()
                .filter_map(|v| v.get("age").and_then(|x| x.as_u64()))
                .max()
                .unwrap_or(0);
            let progress = if total > 0 {
                (candidates as f32 / total as f32) * 100.0
            } else {
                0.0
            };

            pusher
                .log_line(
                    &span_id,
                    "INFO",
                    format!("imported {name}: total={total} candidates={candidates} max_age={max_age}"),
                    "hcsn-export",
                )
                .await;
            pusher.metric(&span_id, 0.0, total as f32, progress, None).await;
            pusher
                .trace(&span_id, "export_particle_lifetimes", format!("file={name}"))
                .await;
            return;
        }
    }

    if name.starts_with("interaction_events") {
        if let Some(items) = json.as_array() {
            let total = items.len();
            pusher
                .log_line(
                    &span_id,
                    "INFO",
                    format!("imported {name}: interaction_events={total}"),
                    "hcsn-export",
                )
                .await;
            pusher.metric(&span_id, 0.0, total as f32, 0.0, None).await;
            pusher
                .trace(&span_id, "export_interaction_events", format!("file={name}"))
                .await;
            return;
        }
    }

    if name == "phase_detection_summary.json" {
        let alpha = json.get("alpha").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let mean_lifetime = json
            .get("mean_lifetime")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let regime = json
            .get("regime")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let alpha_pct = ((alpha / 3.0) * 100.0).clamp(0.0, 100.0) as f32;

        pusher
            .log_line(
                &span_id,
                "INFO",
                format!("phase summary: alpha={alpha:.3} regime={regime} mean_lifetime={mean_lifetime:.1}"),
                "hcsn-export",
            )
            .await;
        pusher.metric(&span_id, alpha_pct, mean_lifetime as f32, 100.0, None).await;
        pusher
            .trace(&span_id, "export_phase_summary", format!("file={name}"))
            .await;
        return;
    }

    pusher
        .log_line(&span_id, "INFO", format!("observed export file: {name}"), "hcsn-export")
        .await;
}

async fn spawn_observer(bind_addr: &str, db_url: &str) -> Result<Child> {
    let child = Command::new("target/debug/observer-server")
        .env("BIND_ADDR", bind_addr)
        .env("DATABASE_URL", db_url)
        .spawn()
        .context("failed to start observer-server")?;
    Ok(child)
}

async fn spawn_synthetic_agent(worker_id: &str, ingest_url: &str, panic_step: Option<u32>) -> Result<Child> {
    let mut cmd = Command::new("target/debug/agent-producer");
    cmd.env("WORKER_ID", worker_id).env("INGEST_URL", ingest_url);
    if let Some(step) = panic_step {
        cmd.env("PANIC_AT_STEP", step.to_string());
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to start synthetic agent for {worker_id}"))?;
    Ok(child)
}

async fn spawn_hcsn_worker(
    hcsn_root: &Path,
    hcsn_bin: &str,
    steps: u32,
    p_create: f64,
    seed: u64,
) -> Result<Child> {
    let release_bin = hcsn_root.join("target").join("release").join(hcsn_bin);
    let mut cmd = if release_bin.exists() {
        Command::new(release_bin)
    } else {
        let mut c = Command::new("cargo");
        c.current_dir(hcsn_root).args(["run", "--release", "--bin", hcsn_bin, "--"]);
        c
    };

    cmd.arg("--steps")
        .arg(steps.to_string())
        .arg("--p_create")
        .arg(format!("{p_create:.3}"))
        .arg("--seed")
        .arg(seed.to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to start hcsn worker bin={hcsn_bin} seed={seed}"))?;
    Ok(child)
}

async fn terminate_child(child: &mut Child, label: &str) {
    if let Some(pid) = child.id() {
        tracing::info!(label, pid, "terminating child process");
    }

    if let Err(err) = child.kill().await {
        tracing::debug!(label, error = %err, "child already exited or kill failed");
    }
    let _ = child.wait().await;
}

fn env_bool(name: &str, default: bool) -> bool {
    std::env::var(name)
        .ok()
        .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(default)
}

fn env_u16(name: &str, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(default)
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(default)
}

fn env_u32_opt(name: &str) -> Option<u32> {
    std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok())
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(default)
}

fn env_f64(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(default)
}
