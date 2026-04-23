use std::{sync::atomic::{AtomicU64, Ordering}, sync::Arc, time::Duration};

use anyhow::Context;
use chrono::Utc;
use reqwest::Client;
use telemetry_common::{IngestBatch, LogEvent, MetricEvent, PanicEvent, TelemetryEnvelope, TelemetryKind, TelemetryPayload, TraceEvent};
use tokio::{sync::mpsc, time::interval};
use tracing::{error, warn};
use uuid::Uuid;

#[derive(Clone)]
pub struct TelemetryClient {
    worker_id: String,
    trace_id: String,
    seq: Arc<AtomicU64>,
    tx: mpsc::Sender<TelemetryEnvelope>,
}

impl TelemetryClient {
    pub fn new(worker_id: String, ingest_url: String) -> Self {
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

    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }

    fn next_envelope(&self, span_id: &str, kind: TelemetryKind, payload: TelemetryPayload) -> TelemetryEnvelope {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        TelemetryEnvelope {
            event_id: Uuid::new_v4(),
            worker_id: self.worker_id.clone(),
            span_id: span_id.to_owned(),
            trace_id: self.trace_id.clone(),
            seq,
            ts: Utc::now(),
            kind,
            payload,
        }
    }

    pub async fn log(&self, span_id: &str, level: &str, message: impl Into<String>, module: &str) {
        let event = self.next_envelope(
            span_id,
            TelemetryKind::Log,
            TelemetryPayload::Log(LogEvent {
                level: level.to_owned(),
                message: message.into(),
                module: module.to_owned(),
            }),
        );
        if let Err(err) = self.tx.send(event).await {
            warn!("failed to queue log event: {err}");
        }
    }

    pub async fn metric(&self, span_id: &str, cpu_pct: f32, ram_mb: f32, progress_pct: f32) {
        let event = self.next_envelope(
            span_id,
            TelemetryKind::Metric,
            TelemetryPayload::Metric(MetricEvent {
                cpu_pct,
                ram_mb,
                progress_pct,
                omega: None,
                knots: None,
                max_coh: None,
                coordination: None,
                chain_length: None,
            }),
        );
        if let Err(err) = self.tx.send(event).await {
            warn!("failed to queue metric event: {err}");
        }
    }

    pub async fn trace(&self, span_id: &str, stage: impl Into<String>, detail: impl Into<String>) {
        let event = self.next_envelope(
            span_id,
            TelemetryKind::Trace,
            TelemetryPayload::Trace(TraceEvent {
                stage: stage.into(),
                detail: detail.into(),
            }),
        );
        if let Err(err) = self.tx.send(event).await {
            warn!("failed to queue trace event: {err}");
        }
    }

    pub async fn panic(&self, span_id: &str, reason: impl Into<String>, last_state: impl Into<String>) {
        let event = self.next_envelope(
            span_id,
            TelemetryKind::Panic,
            TelemetryPayload::Panic(PanicEvent {
                reason: reason.into(),
                last_state: last_state.into(),
            }),
        );
        if let Err(err) = self.tx.send(event).await {
            warn!("failed to queue panic event: {err}");
        }
    }
}

async fn export_loop(worker_id: String, ingest_url: String, mut rx: mpsc::Receiver<TelemetryEnvelope>) {
    let client = Client::builder()
        .pool_max_idle_per_host(16)
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .expect("http client");

    let mut ticker = interval(Duration::from_millis(200));
    let mut buffer = Vec::with_capacity(128);

    loop {
        tokio::select! {
            maybe = rx.recv() => {
                match maybe {
                    Some(ev) => {
                        buffer.push(ev);
                        if buffer.len() >= 128 {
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
        worker_id: worker_id.to_owned(),
        events: std::mem::take(buffer),
    };

    let send_result = client
        .post(ingest_url)
        .json(&batch)
        .send()
        .await
        .and_then(|resp| resp.error_for_status())
        .context("failed to post telemetry batch");

    if let Err(err) = send_result {
        error!("{err}");
    }
}
