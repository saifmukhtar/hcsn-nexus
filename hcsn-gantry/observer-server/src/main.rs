mod db;
mod otlp;

use std::{collections::{BTreeMap, HashSet}, convert::Infallible, net::SocketAddr, sync::Arc, time::Duration, path::PathBuf};

use anyhow::Result;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use bytes::Bytes;
use chrono::Utc;
use maud::{html, Markup, PreEscaped, DOCTYPE};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use sysinfo::{Pid, System, ProcessesToUpdate};
use telemetry_common::{IngestBatch, MetricEvent, TelemetryEnvelope, TelemetryPayload};
use tokio::sync::broadcast;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};
use tower_http::trace::TraceLayer;

#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
    live_tx: broadcast::Sender<TelemetryEnvelope>,
    logs_dir: PathBuf,
    hcsn_bin_path: PathBuf,
}

#[derive(Debug, Serialize)]
struct ApiMessage {
    worker_id: String,
    ts: String,
    kind: String,
    message: String,
}

#[derive(Debug, Serialize)]
struct BlackBoxResponse {
    logs: Vec<String>,
    panic: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DashboardQuery {
    worker: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("RUST_LOG")
                .unwrap_or_else(|_| "observer_server=info,tower_http=info".to_string()),
        )
        .json()
        .init();

    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        let path = std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join("observer.db");
        format!("sqlite://{}?mode=rwc", path.display())
    });
    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let pool = db::init_pool(&db_url).await?;
    let (live_tx, _) = broadcast::channel(4096);
    
    let logs_dir = std::env::var("GANTRY_LOGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let mut current = std::env::current_dir().unwrap();
            loop {
                let check = current.join("gantry/logs");
                if check.exists() { return check; }
                let sibling = current.join("logs");
                if sibling.exists() { return sibling; }
                if !current.pop() { break; }
            }
            // Fallback to absolute path known in this environment
            PathBuf::from("/home/saif/antigravity/gantry/logs")
        });
    let hcsn_bin_path = std::env::var("HCSN_BIN_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::current_dir()
                .unwrap()
                .parent()
                .unwrap()
                .join("hcsn-rust/target/release/run_simulation")
        });

    let state = Arc::new(AppState { 
        pool, 
        live_tx: live_tx.clone(), 
        logs_dir: logs_dir.clone(),
        hcsn_bin_path 
    });

    // Start discovery & tailing task
    let discovery_state = state.clone();
    tokio::spawn(async move {
        let mut sys = System::new_all();
        let mut tracked_files: HashSet<PathBuf> = HashSet::new();

        loop {
            sys.refresh_processes(ProcessesToUpdate::All, true);
            let pids: Vec<Pid> = sys.processes().iter()
                .filter(|(_, p)| {
                    let name = p.name().to_string_lossy();
                    name.contains("run_simulation") || name.contains("hcsn-rust")
                })
                .map(|(pid, _)| *pid)
                .collect();
            
            // Scan for new log files
            if let Ok(entries) = std::fs::read_dir(&discovery_state.logs_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().map_or(false, |ex| ex == "jsonl") && !tracked_files.contains(&path) {
                        let discovery_state_clone = discovery_state.clone();
                        let path_clone = path.clone();
                        tracked_files.insert(path.clone());
                        
                        tokio::spawn(async move {
                            if let Err(e) = tail_log_file(path_clone, discovery_state_clone).await {
                                tracing::error!(error = %e, "failed to tail log file");
                            }
                        });
                    }
                }
            }

            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    let app = Router::new()
        .route("/", get(dashboard))
        .route("/ingest/json", post(ingest_json))
        .route("/ingest/protobuf", post(ingest_protobuf))
        .route("/api/workers", get(api_workers))
        .route("/api/discovery", get(api_discovery))
        .route("/api/launch", post(api_launch))
        .route("/api/kill/{pid}", post(api_kill))
        .route("/api/health/{worker_id}", get(api_health))
        .route("/api/blackbox/{worker_id}", get(api_blackbox))
        .route("/api/feed/{worker_id}", get(api_feed))
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let addr: SocketAddr = bind_addr.parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "observer server listening");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn ingest_json(
    State(state): State<Arc<AppState>>,
    Json(batch): Json<IngestBatch>,
) -> Result<StatusCode, (StatusCode, String)> {
    db::insert_batch(&state.pool, &batch)
        .await
        .map_err(internal_error)?;

    for event in batch.events {
        let _ = state.live_tx.send(event);
    }

    Ok(StatusCode::ACCEPTED)
}

async fn ingest_protobuf(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, String)> {
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/x-protobuf");
    db::insert_raw(&state.pool, content_type, &body)
        .await
        .map_err(internal_error)?;

    match otlp::decode_envelopes(&body) {
        Ok(events) if !events.is_empty() => {
            let mut grouped: BTreeMap<String, Vec<TelemetryEnvelope>> = BTreeMap::new();
            for ev in events {
                grouped.entry(ev.worker_id.clone()).or_default().push(ev);
            }

            for (worker_id, events) in grouped {
                db::insert_batch(&state.pool, &IngestBatch { worker_id, events: events.clone() })
                    .await
                    .map_err(internal_error)?;
                for event in events {
                    let _ = state.live_tx.send(event);
                }
            }
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "protobuf payload stored raw but not decoded");
        }
    }

    Ok(StatusCode::ACCEPTED)
}

async fn api_workers(State(state): State<Arc<AppState>>) -> Result<Json<Vec<String>>, (StatusCode, String)> {
    let mut workers = db::workers(&state.pool).await.map_err(internal_error)?;
    
    // Add discovered log files
    if let Ok(entries) = std::fs::read_dir(&state.logs_dir) {
        for entry in entries.flatten() {
            if let Some(n) = entry.file_name().to_str() {
                if n.ends_with(".jsonl") {
                    let id = n.strip_suffix(".jsonl").unwrap().to_string();
                    if !workers.contains(&id) {
                        workers.push(id);
                    }
                }
            }
        }
    }
    
    workers.sort();
    Ok(Json(workers))
}

async fn api_health(
    State(state): State<Arc<AppState>>,
    Path(worker_id): Path<String>,
) -> Result<Json<Vec<db::HealthPoint>>, (StatusCode, String)> {
    let points = db::metric_points(&state.pool, &worker_id, 120)
        .await
        .map_err(internal_error)?;
    Ok(Json(points))
}

async fn api_blackbox(
    State(state): State<Arc<AppState>>,
    Path(worker_id): Path<String>,
) -> Result<Json<BlackBoxResponse>, (StatusCode, String)> {
    let logs = db::latest_logs(&state.pool, &worker_id, 50)
        .await
        .map_err(internal_error)?;
    let panic = db::latest_panic(&state.pool, &worker_id)
        .await
        .map_err(internal_error)?;
    Ok(Json(BlackBoxResponse { logs, panic }))
}

async fn api_feed(
    State(state): State<Arc<AppState>>,
    Path(worker_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let bootstrap = db::recent_events(&state.pool, &worker_id, 50)
        .await
        .map_err(internal_error)?;
    let warmup = bootstrap.into_iter().map(to_message).collect::<Vec<_>>();
    let rx = state.live_tx.subscribe();
    let worker_for_stream = worker_id.clone();

    let stream = BroadcastStream::new(rx)
        .filter_map(move |result| match result {
            Ok(event) if event.worker_id == worker_for_stream => Some(to_message(event)),
            _ => None,
        })
        .map(Ok::<_, Infallible>);

    let bootstrap_stream = tokio_stream::iter(warmup.into_iter().map(Ok::<_, Infallible>));

    let merged = bootstrap_stream.chain(stream).map(|item| {
        item.map(|payload| {
            Event::default()
                .event("telemetry")
                .json_data(payload)
                .expect("serialize telemetry payload")
        })
    });

    Ok(Sse::new(merged).keep_alive(KeepAlive::new().interval(Duration::from_secs(5))))
}

fn to_message(event: TelemetryEnvelope) -> ApiMessage {
    let message = match event.payload {
        TelemetryPayload::Log(l) => format!("{} [{}] {}", l.module, l.level, l.message),
        TelemetryPayload::Metric(m) => {
            format!(
                "cpu={:.1}% ram={:.1}MB progress={:.1}%",
                m.cpu_pct, m.ram_mb, m.progress_pct
            )
        }
        TelemetryPayload::Trace(t) => format!("{} - {}", t.stage, t.detail),
        TelemetryPayload::Panic(p) => format!("PANIC: {} | {}", p.reason, p.last_state),
    };

    ApiMessage {
        worker_id: event.worker_id,
        ts: event.ts.to_rfc3339(),
        kind: format!("{:?}", event.kind).to_lowercase(),
        message,
    }
}

async fn dashboard(
    State(state): State<Arc<AppState>>,
    Query(query): Query<DashboardQuery>,
) -> Result<Html<String>, (StatusCode, String)> {
    let workers = db::workers(&state.pool).await.map_err(internal_error)?;
    let selected = query
        .worker
        .or_else(|| workers.first().cloned())
        .unwrap_or_else(|| "worker-unknown".to_string());
    Ok(Html(render_dashboard(&workers, &selected).into_string()))
}

fn render_dashboard(workers: &[String], selected_worker: &str) -> Markup {
    let workers_json = serde_json::to_string(workers).unwrap_or_else(|_| "[]".to_string());
    let selected_json = serde_json::to_string(selected_worker).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        r##"
const workers = {workers_json};
let currentWorker = {selected_json};
let source = null;

const feedEl = document.getElementById("feed");
const workerEl = document.getElementById("worker");
const panicEl = document.getElementById("panic");
const lastLogsEl = document.getElementById("last-logs");

workerEl.addEventListener("change", function () {{ switchWorker(workerEl.value); }});

function appendLine(msg) {{
  const p = document.createElement("p");
  p.className = "line";
  p.textContent = "[" + msg.ts + "] " + msg.kind + " :: " + msg.message;
  feedEl.appendChild(p);
  if (feedEl.childNodes.length > 300) {{
    feedEl.removeChild(feedEl.firstChild);
  }}
  feedEl.scrollTop = feedEl.scrollHeight;
}}

function connectFeed() {{
  if (source) {{
    source.close();
  }}
  feedEl.innerHTML = "";
  source = new EventSource("/api/feed/" + encodeURIComponent(currentWorker));
  source.addEventListener("telemetry", function (ev) {{
    appendLine(JSON.parse(ev.data));
  }});
}}

async function refreshBlackBox() {{
  const res = await fetch("/api/blackbox/" + encodeURIComponent(currentWorker));
  const data = await res.json();
  panicEl.textContent = data.panic ? "PANIC: " + data.panic : "No panic recorded.";
  lastLogsEl.textContent = data.logs.length ? data.logs.join("\n") : "No logs yet.";
}}

async function refreshHealth() {{
  const res = await fetch("/api/health/" + encodeURIComponent(currentWorker));
  const points = await res.json();
  drawHealth(points);
}}

function drawHealth(points) {{
  const canvas = document.getElementById("health-chart");
  const ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  if (!points.length) return;

  const x = function (i) {{ return (i / Math.max(points.length - 1, 1)) * (canvas.width - 20) + 10; }};
  const y = function (v) {{ return canvas.height - ((v / 100) * (canvas.height - 20) + 10); }};

  ctx.strokeStyle = "#66d9b6";
  ctx.beginPath();
  points.forEach(function (p, i) {{ const px = x(i); const py = y(p.cpu_pct); if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py); }});
  ctx.stroke();

  ctx.strokeStyle = "#ffb26b";
  const maxRam = Math.max.apply(null, points.map(function (p) {{ return p.ram_mb; }}).concat([1]));
  ctx.beginPath();
  points.forEach(function (p, i) {{ const px = x(i); const py = y((p.ram_mb / maxRam) * 100); if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py); }});
  ctx.stroke();

  ctx.strokeStyle = "#63c8ff";
  ctx.beginPath();
  points.forEach(function (p, i) {{ const px = x(i); const py = y(p.progress_pct); if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py); }});
  ctx.stroke();
}}

async function switchWorker(worker) {{
  currentWorker = worker;
  connectFeed();
  await refreshHealth();
  await refreshBlackBox();
}}

if (workers.length && workers.indexOf(currentWorker) === -1) {{
  currentWorker = workers[0];
}}
if (currentWorker) {{
  switchWorker(currentWorker);
}}
setInterval(function () {{
  if (currentWorker) {{
    refreshHealth();
    refreshBlackBox();
  }}
}}, 2000);
"##
    );

    html! {
        (DOCTYPE)
        html {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Gantry Observer" }
                style {
                    r#"
:root {
  --bg: #0c1215;
  --panel: #132026;
  --text: #e5f1ef;
  --muted: #92a9a5;
  --accent: #66d9b6;
  --warn: #ff8a65;
}
body {
  margin: 0;
  font-family: "JetBrains Mono", "IBM Plex Mono", monospace;
  background: radial-gradient(circle at 20% 10%, #18313d, #0b1013 55%);
  color: var(--text);
}
header { padding: 16px 20px; border-bottom: 1px solid #1f2a30; }
.grid { display: grid; grid-template-columns: 2fr 1fr; gap: 14px; padding: 14px; }
.card {
  background: linear-gradient(180deg, #14232a, #101b21);
  border: 1px solid #21323a;
  border-radius: 12px;
  padding: 12px;
}
h1 { margin: 0; font-size: 20px; }
h2 {
  margin: 0 0 10px;
  font-size: 14px;
  color: var(--accent);
  text-transform: uppercase;
  letter-spacing: 0.08em;
}
.feed { height: 56vh; overflow: auto; background: #0d1519; border-radius: 8px; padding: 8px; }
.line { margin: 0; padding: 4px 0; border-bottom: 1px dashed #1b2a2f; }
.muted { color: var(--muted); }
.panic { color: var(--warn); font-weight: 700; }
select {
  background: #0f1a20;
  color: var(--text);
  border: 1px solid #2c4146;
  border-radius: 6px;
  padding: 6px;
}
canvas { width: 100%; height: 220px; background: #0f171b; border-radius: 8px; }
pre { max-height: 220px; overflow: auto; background: #0f1619; border-radius: 8px; padding: 8px; }
@media (max-width: 980px) {
  .grid { grid-template-columns: 1fr; }
  .feed { height: 42vh; }
}
"#
                }
            }
            body {
                header {
                    h1 { "Gantry Unified Observer" }
                    p class="muted" { "Live Logs + Health Metrics + Crash Black Box" }
                    label for="worker" { "Worker: " }
                    select id="worker" {
                        @for worker in workers {
                            @if worker == selected_worker {
                                option selected value=(worker) { (worker) }
                            } @else {
                                option value=(worker) { (worker) }
                            }
                        }
                    }
                }
                main class="grid" {
                    section class="card" {
                        h2 { "Live Feed" }
                        div id="feed" class="feed" {}
                    }
                    section class="card" {
                        h2 { "Health Stats" }
                        canvas id="health-chart" width="560" height="220" {}
                        p class="muted" { "CPU (mint), RAM (orange scaled), Progress (cyan)" }
                    }
                    section class="card" {
                        h2 { "Black Box Recorder" }
                        p id="panic" class="panic" { "No panic recorded." }
                        pre id="last-logs" { "Waiting for worker data..." }
                    }
                }
                script { (PreEscaped(script)) }
            }
        }
    }
}

fn internal_error(err: anyhow::Error) -> (StatusCode, String) {
    tracing::error!(error = %err, "request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}

async fn tail_log_file(path: PathBuf, state: Arc<AppState>) -> Result<()> {
    use std::io::{BufRead, BufReader, Seek, SeekFrom};
    use std::fs::File;

    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("unknown");
    let worker_id = file_name.strip_suffix(".jsonl").unwrap_or(file_name).to_string();
    
    let mut file = File::open(&path)?;
    let mut pos = 0;

    loop {
        if let Ok(metadata) = file.metadata() {
            let len = metadata.len();
            if len < pos {
                pos = 0; // File truncated
            }
            if len > pos {
                file.seek(SeekFrom::Start(pos))?;
                let reader = BufReader::new(&file);
                
                let mut events_to_store = Vec::new();

                for line in reader.lines() {
                    if let Ok(line) = line {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) {
                            let time = val["time"].as_i64().unwrap_or(0) as u32;
                            let ts = Utc::now();
                            
                            let payload = TelemetryPayload::Metric(MetricEvent {
                                cpu_pct: val["step_ms"].as_f64().filter(|&v| v > 0.0).map(|v| (1000.0 / v * 10.0).min(100.0) as f32).unwrap_or(0.0),
                                ram_mb: val["vertices"].as_f64().unwrap_or(0.0) as f32,
                                progress_pct: 0.0,
                                omega: val["omega"].as_f64().filter(|&v| v.is_finite()).map(|v| v as f32),
                                knots: val["knots"].as_f64().filter(|&v| v.is_finite()).map(|v| v as u32),
                                max_coh: val["max_coh"].as_f64().filter(|&v| v.is_finite()).map(|v| v as f32),
                                coordination: val["coordination"].as_f64().filter(|&v| v.is_finite()).map(|v| v as f32),
                                chain_length: val["chain_length"].as_f64().filter(|&v| v.is_finite()).map(|v| v as u32),
                            });

                            let event = TelemetryEnvelope {
                                event_id: uuid::Uuid::new_v4(),
                                worker_id: worker_id.clone(),
                                span_id: "discovery".to_string(),
                                trace_id: "discovery".to_string(),
                                seq: time as u64,
                                ts,
                                kind: telemetry_common::TelemetryKind::Metric,
                                payload,
                            };
                            
                            let _ = state.live_tx.send(event.clone());
                            events_to_store.push(event);
                        }
                    }
                }
                
                if !events_to_store.is_empty() {
                    let _ = db::insert_batch(&state.pool, &IngestBatch { 
                        worker_id: worker_id.clone(), 
                        events: events_to_store 
                    }).await;
                }
                
                pos = len;
            }
        }
        
        if !path.exists() { break; }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

#[derive(Debug, Serialize)]
struct DiscoveryResponse {
    running_pids: Vec<u32>,
    log_files: Vec<String>,
}

async fn api_discovery(State(state): State<Arc<AppState>>) -> Result<Json<DiscoveryResponse>, (StatusCode, String)> {
    let mut sys = System::new_all();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let running_pids: Vec<u32> = sys.processes().iter()
        .filter(|(_, p)| {
            let name = p.name().to_string_lossy();
            name.contains("run_simulation") || name.contains("hcsn-rust")
        })
        .map(|(pid, _)| pid.as_u32())
        .collect();
    
    let log_files = std::fs::read_dir(&state.logs_dir)
        .map_err(|e| internal_error(e.into()))?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".jsonl"))
        .collect();

    Ok(Json(DiscoveryResponse { running_pids, log_files }))
}

#[derive(Debug, Deserialize)]
struct LaunchParams {
    seed: u64,
    p_create: f64,
    steps: u32,
}

async fn api_launch(
    State(state): State<Arc<AppState>>,
    Json(params): Json<LaunchParams>,
) -> Result<StatusCode, (StatusCode, String)> {
    let log_id = format!("sim_{}_{}", Utc::now().timestamp(), params.seed);
    let log_path = state.logs_dir.join(format!("{}.jsonl", log_id));
    
    let mut cmd = tokio::process::Command::new(&state.hcsn_bin_path);
    cmd.arg("--seed").arg(params.seed.to_string());
    cmd.arg("--p_create").arg(params.p_create.to_string());
    cmd.arg("--steps").arg(params.steps.to_string());
    cmd.arg("--log-to").arg(log_path.to_str().unwrap());
    
    cmd.spawn().map_err(|e| internal_error(e.into()))?;
    
    Ok(StatusCode::CREATED)
}

async fn api_kill(Path(pid): Path<u32>) -> Result<StatusCode, (StatusCode, String)> {
    let mut sys = System::new_all();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    if let Some(process) = sys.process(Pid::from(pid as usize)) {
        process.kill();
        Ok(StatusCode::OK)
    } else {
        Err((StatusCode::NOT_FOUND, "process not found".to_string()))
    }
}
