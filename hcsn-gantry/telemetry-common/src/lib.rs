use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryKind {
    Log,
    Metric,
    Trace,
    Panic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryEnvelope {
    pub event_id: Uuid,
    pub worker_id: String,
    pub span_id: String,
    pub trace_id: String,
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub kind: TelemetryKind,
    pub payload: TelemetryPayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TelemetryPayload {
    Log(LogEvent),
    Metric(MetricEvent),
    Trace(TraceEvent),
    Panic(PanicEvent),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEvent {
    pub level: String,
    pub message: String,
    pub module: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricEvent {
    pub cpu_pct: f32,
    pub ram_mb: f32,
    pub progress_pct: f32,
    pub omega: Option<f32>,
    pub knots: Option<u32>,
    pub max_coh: Option<f32>,
    pub coordination: Option<f32>,
    pub chain_length: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceEvent {
    pub stage: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanicEvent {
    pub reason: String,
    pub last_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestBatch {
    pub worker_id: String,
    pub events: Vec<TelemetryEnvelope>,
}
