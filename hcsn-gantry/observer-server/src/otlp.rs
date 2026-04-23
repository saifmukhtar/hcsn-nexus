use std::fmt::Write;

use anyhow::{anyhow, Result};
use chrono::{TimeZone, Utc};
use opentelemetry_proto::tonic::{
    collector::{
        logs::v1::ExportLogsServiceRequest,
        metrics::v1::ExportMetricsServiceRequest,
        trace::v1::ExportTraceServiceRequest,
    },
    common::v1::{any_value, AnyValue, KeyValue},
    logs::v1::SeverityNumber,
    metrics::v1::{metric::Data as MetricData, number_data_point, Metric},
};
use prost::Message;
use telemetry_common::{
    LogEvent, MetricEvent, PanicEvent, TelemetryEnvelope, TelemetryKind, TelemetryPayload, TraceEvent,
};
use uuid::Uuid;

pub fn decode_envelopes(body: &[u8]) -> Result<Vec<TelemetryEnvelope>> {
    if let Ok(req) = ExportTraceServiceRequest::decode(body) {
        if !req.resource_spans.is_empty() {
            return Ok(decode_traces(req));
        }
    }

    if let Ok(req) = ExportMetricsServiceRequest::decode(body) {
        if !req.resource_metrics.is_empty() {
            return Ok(decode_metrics(req));
        }
    }

    if let Ok(req) = ExportLogsServiceRequest::decode(body) {
        if !req.resource_logs.is_empty() {
            return Ok(decode_logs(req));
        }
    }

    Err(anyhow!("unsupported OTLP protobuf payload"))
}

fn decode_traces(req: ExportTraceServiceRequest) -> Vec<TelemetryEnvelope> {
    let mut out = Vec::new();
    let mut seq = 1_u64;

    for resource_spans in req.resource_spans {
        let worker_id = worker_id_from_attrs(resource_spans.resource.as_ref().map(|r| r.attributes.as_slice()));

        for scope_spans in resource_spans.scope_spans {
            for span in scope_spans.spans {
                let trace_id = bytes_to_hex(&span.trace_id);
                let span_id = bytes_to_hex(&span.span_id);
                let duration_ms = if span.end_time_unix_nano >= span.start_time_unix_nano {
                    (span.end_time_unix_nano - span.start_time_unix_nano) as f64 / 1_000_000.0
                } else {
                    0.0
                };
                let stage = if span.name.is_empty() {
                    "unnamed-span".to_string()
                } else {
                    span.name.clone()
                };

                out.push(TelemetryEnvelope {
                    event_id: Uuid::new_v4(),
                    worker_id: worker_id.clone(),
                    span_id: span_id.clone(),
                    trace_id: trace_id.clone(),
                    seq,
                    ts: nanos_to_ts(span.end_time_unix_nano),
                    kind: TelemetryKind::Trace,
                    payload: TelemetryPayload::Trace(TraceEvent {
                        stage: stage.clone(),
                        detail: format!("span duration_ms={duration_ms:.3}"),
                    }),
                });
                seq += 1;

                for event in span.events {
                    out.push(TelemetryEnvelope {
                        event_id: Uuid::new_v4(),
                        worker_id: worker_id.clone(),
                        span_id: span_id.clone(),
                        trace_id: trace_id.clone(),
                        seq,
                        ts: nanos_to_ts(event.time_unix_nano),
                        kind: TelemetryKind::Trace,
                        payload: TelemetryPayload::Trace(TraceEvent {
                            stage: format!("{stage}.event"),
                            detail: event.name,
                        }),
                    });
                    seq += 1;
                }
            }
        }
    }

    out
}

fn decode_metrics(req: ExportMetricsServiceRequest) -> Vec<TelemetryEnvelope> {
    let mut out = Vec::new();
    let mut seq = 1_u64;

    for resource_metrics in req.resource_metrics {
        let worker_id = worker_id_from_attrs(resource_metrics.resource.as_ref().map(|r| r.attributes.as_slice()));

        for scope_metrics in resource_metrics.scope_metrics {
            for metric in scope_metrics.metrics {
                match &metric.data {
                    Some(MetricData::Gauge(g)) => {
                        for dp in &g.data_points {
                            push_metric_or_trace(&mut out, &mut seq, &worker_id, &metric, number_point_value(dp.value), dp.time_unix_nano);
                        }
                    }
                    Some(MetricData::Sum(s)) => {
                        for dp in &s.data_points {
                            push_metric_or_trace(&mut out, &mut seq, &worker_id, &metric, number_point_value(dp.value), dp.time_unix_nano);
                        }
                    }
                    Some(MetricData::Histogram(h)) => {
                        for dp in &h.data_points {
                            let value = dp
                                .sum
                                .map(|sum| if dp.count > 0 { sum / dp.count as f64 } else { sum })
                                .unwrap_or(dp.count as f64);
                            push_metric_or_trace(&mut out, &mut seq, &worker_id, &metric, Some(value), dp.time_unix_nano);
                        }
                    }
                    Some(MetricData::ExponentialHistogram(h)) => {
                        for dp in &h.data_points {
                            let value = dp
                                .sum
                                .map(|sum| if dp.count > 0 { sum / dp.count as f64 } else { sum })
                                .unwrap_or(dp.count as f64);
                            push_metric_or_trace(&mut out, &mut seq, &worker_id, &metric, Some(value), dp.time_unix_nano);
                        }
                    }
                    Some(MetricData::Summary(s)) => {
                        for dp in &s.data_points {
                            let value = if dp.count > 0 { dp.sum / dp.count as f64 } else { dp.sum };
                            push_metric_or_trace(&mut out, &mut seq, &worker_id, &metric, Some(value), dp.time_unix_nano);
                        }
                    }
                    None => {}
                }
            }
        }
    }

    out
}

fn decode_logs(req: ExportLogsServiceRequest) -> Vec<TelemetryEnvelope> {
    let mut out = Vec::new();
    let mut seq = 1_u64;

    for resource_logs in req.resource_logs {
        let worker_id = worker_id_from_attrs(resource_logs.resource.as_ref().map(|r| r.attributes.as_slice()));

        for scope_logs in resource_logs.scope_logs {
            for record in scope_logs.log_records {
                let trace_id = bytes_to_hex(&record.trace_id);
                let span_id = bytes_to_hex(&record.span_id);
                let level = if !record.severity_text.is_empty() {
                    record.severity_text
                } else {
                    SeverityNumber::try_from(record.severity_number)
                        .map(|s| format!("{s:?}"))
                        .unwrap_or_else(|_| "INFO".to_string())
                };
                let message = record.body.as_ref().map(any_value_to_string).unwrap_or_else(|| "(empty log body)".to_string());

                out.push(TelemetryEnvelope {
                    event_id: Uuid::new_v4(),
                    worker_id: worker_id.clone(),
                    span_id: span_id.clone(),
                    trace_id: trace_id.clone(),
                    seq,
                    ts: nanos_to_ts(record.time_unix_nano.max(record.observed_time_unix_nano)),
                    kind: TelemetryKind::Log,
                    payload: TelemetryPayload::Log(LogEvent {
                        level: level.clone(),
                        message: message.clone(),
                        module: "otlp".to_string(),
                    }),
                });
                seq += 1;

                let level_lower = level.to_ascii_lowercase();
                if level_lower.contains("fatal") || level_lower.contains("error") || message.to_ascii_lowercase().contains("panic") {
                    out.push(TelemetryEnvelope {
                        event_id: Uuid::new_v4(),
                        worker_id: worker_id.clone(),
                        span_id,
                        trace_id,
                        seq,
                        ts: Utc::now(),
                        kind: TelemetryKind::Panic,
                        payload: TelemetryPayload::Panic(PanicEvent {
                            reason: format!("log severity={level}"),
                            last_state: message,
                        }),
                    });
                    seq += 1;
                }
            }
        }
    }

    out
}

fn push_metric_or_trace(
    out: &mut Vec<TelemetryEnvelope>,
    seq: &mut u64,
    worker_id: &str,
    metric: &Metric,
    value: Option<f64>,
    ts_nanos: u64,
) {
    let value = value.unwrap_or(0.0) as f32;
    let name = metric.name.to_ascii_lowercase();

    let payload_and_kind = if name.contains("cpu") {
        (
            TelemetryKind::Metric,
            TelemetryPayload::Metric(MetricEvent {
                cpu_pct: value,
                ram_mb: 0.0,
                progress_pct: 0.0,
                omega: None,
                knots: None,
                max_coh: None,
                coordination: None,
                chain_length: None,
            }),
        )
    } else if name.contains("ram") || name.contains("memory") || name.contains("rss") {
        (
            TelemetryKind::Metric,
            TelemetryPayload::Metric(MetricEvent {
                cpu_pct: 0.0,
                ram_mb: value,
                progress_pct: 0.0,
                omega: None,
                knots: None,
                max_coh: None,
                coordination: None,
                chain_length: None,
            }),
        )
    } else if name.contains("progress") || name.contains("complete") {
        (
            TelemetryKind::Metric,
            TelemetryPayload::Metric(MetricEvent {
                cpu_pct: 0.0,
                ram_mb: 0.0,
                progress_pct: value,
                omega: None,
                knots: None,
                max_coh: None,
                coordination: None,
                chain_length: None,
            }),
        )
    } else {
        (
            TelemetryKind::Trace,
            TelemetryPayload::Trace(TraceEvent {
                stage: format!("metric:{}", metric.name),
                detail: format!("value={value} unit={}", metric.unit),
            }),
        )
    };

    out.push(TelemetryEnvelope {
        event_id: Uuid::new_v4(),
        worker_id: worker_id.to_string(),
        span_id: format!("metric-{}", Uuid::new_v4()),
        trace_id: format!("metric-trace-{}", Uuid::new_v4()),
        seq: *seq,
        ts: nanos_to_ts(ts_nanos),
        kind: payload_and_kind.0,
        payload: payload_and_kind.1,
    });
    *seq += 1;
}

fn number_point_value(value: Option<number_data_point::Value>) -> Option<f64> {
    match value {
        Some(number_data_point::Value::AsDouble(v)) => Some(v),
        Some(number_data_point::Value::AsInt(v)) => Some(v as f64),
        None => None,
    }
}

fn worker_id_from_attrs(attrs: Option<&[KeyValue]>) -> String {
    if let Some(attrs) = attrs {
        if let Some(v) = find_attr(attrs, "worker.id") {
            return v;
        }
        if let Some(v) = find_attr(attrs, "service.instance.id") {
            return v;
        }
        if let Some(v) = find_attr(attrs, "service.name") {
            return format!("{v}-otlp");
        }
    }

    "otlp-worker-unknown".to_string()
}

fn find_attr(attrs: &[KeyValue], key: &str) -> Option<String> {
    attrs
        .iter()
        .find(|kv| kv.key == key)
        .and_then(|kv| kv.value.as_ref())
        .map(any_value_to_string)
}

fn any_value_to_string(value: &AnyValue) -> String {
    match &value.value {
        Some(any_value::Value::StringValue(v)) => v.clone(),
        Some(any_value::Value::BoolValue(v)) => v.to_string(),
        Some(any_value::Value::IntValue(v)) => v.to_string(),
        Some(any_value::Value::DoubleValue(v)) => format!("{v}"),
        Some(any_value::Value::BytesValue(v)) => format!("0x{}", bytes_to_hex(v)),
        Some(any_value::Value::ArrayValue(v)) => {
            let items = v.values.iter().map(any_value_to_string).collect::<Vec<_>>();
            format!("[{}]", items.join(", "))
        }
        Some(any_value::Value::KvlistValue(v)) => {
            let pairs = v
                .values
                .iter()
                .map(|kv| {
                    let rendered = kv
                        .value
                        .as_ref()
                        .map(any_value_to_string)
                        .unwrap_or_else(|| "null".to_string());
                    format!("{}={rendered}", kv.key)
                })
                .collect::<Vec<_>>();
            format!("{{{}}}", pairs.join(", "))
        }
        None => "null".to_string(),
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "unknown".to_string();
    }

    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn nanos_to_ts(nanos: u64) -> chrono::DateTime<Utc> {
    if nanos == 0 {
        return Utc::now();
    }

    let secs = (nanos / 1_000_000_000) as i64;
    let nsec = (nanos % 1_000_000_000) as u32;
    Utc.timestamp_opt(secs, nsec).single().unwrap_or_else(Utc::now)
}
