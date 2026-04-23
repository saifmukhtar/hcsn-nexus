use anyhow::Result;
use chrono::Utc;
use serde::Serialize;
use sqlx::{sqlite::SqlitePoolOptions, Row, SqlitePool};
use telemetry_common::{IngestBatch, TelemetryEnvelope, TelemetryPayload};

#[derive(Debug, Clone, Serialize)]
pub struct HealthPoint {
    pub ts: String,
    pub cpu_pct: f32,
    pub ram_mb: f32,
    pub progress_pct: f32,
    pub omega: Option<f32>,
    pub knots: Option<u32>,
    pub max_coh: Option<f32>,
    pub coordination: Option<f32>,
    pub chain_length: Option<u32>,
}

pub async fn init_pool(db_url: &str) -> Result<SqlitePool> {
    let pool = SqlitePoolOptions::new()
        .max_connections(24)
        .connect(db_url)
        .await?;

    sqlx::query("PRAGMA journal_mode=WAL;").execute(&pool).await?;
    sqlx::query("PRAGMA synchronous=NORMAL;").execute(&pool).await?;
    sqlx::query("PRAGMA temp_store=MEMORY;").execute(&pool).await?;
    sqlx::query("PRAGMA cache_size=-20000;").execute(&pool).await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS telemetry_events (
            event_id TEXT PRIMARY KEY,
            worker_id TEXT NOT NULL,
            span_id TEXT NOT NULL,
            trace_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            kind TEXT NOT NULL,
            payload_json TEXT NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_worker_ts ON telemetry_events(worker_id, ts DESC)")
        .execute(&pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_kind_worker_ts ON telemetry_events(kind, worker_id, ts DESC)")
        .execute(&pool)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS raw_ingest (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            received_at TEXT NOT NULL,
            content_type TEXT NOT NULL,
            payload BLOB NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await?;

    Ok(pool)
}

pub async fn insert_batch(pool: &SqlitePool, batch: &IngestBatch) -> Result<()> {
    let mut tx = pool.begin().await?;
    for event in &batch.events {
        let payload_json = serde_json::to_string(&event.payload)?;
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO telemetry_events
            (event_id, worker_id, span_id, trace_id, seq, ts, kind, payload_json)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            "#,
        )
        .bind(event.event_id.to_string())
        .bind(&event.worker_id)
        .bind(&event.span_id)
        .bind(&event.trace_id)
        .bind(event.seq as i64)
        .bind(event.ts.to_rfc3339())
        .bind(format!("{:?}", event.kind).to_lowercase())
        .bind(payload_json)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn insert_raw(pool: &SqlitePool, content_type: &str, payload: &[u8]) -> Result<()> {
    sqlx::query(
        "INSERT INTO raw_ingest(received_at, content_type, payload) VALUES (?1, ?2, ?3)",
    )
    .bind(Utc::now().to_rfc3339())
    .bind(content_type)
    .bind(payload)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn workers(pool: &SqlitePool) -> Result<Vec<String>> {
    let rows = sqlx::query("SELECT DISTINCT worker_id FROM telemetry_events ORDER BY worker_id")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|r| r.get::<String, _>("worker_id")).collect())
}

pub async fn latest_logs(pool: &SqlitePool, worker_id: &str, limit: i64) -> Result<Vec<String>> {
    let rows = sqlx::query(
        r#"
        SELECT ts, payload_json
        FROM telemetry_events
        WHERE worker_id = ?1 AND kind = 'log'
        ORDER BY ts DESC
        LIMIT ?2
        "#,
    )
    .bind(worker_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let ts: String = row.get("ts");
        let payload_json: String = row.get("payload_json");
        let payload: TelemetryPayload = serde_json::from_str(&payload_json)?;
        if let TelemetryPayload::Log(log) = payload {
            out.push(format!("[{ts}] [{}] {}", log.level, log.message));
        }
    }

    out.reverse();
    Ok(out)
}

pub async fn latest_panic(pool: &SqlitePool, worker_id: &str) -> Result<Option<String>> {
    let row = sqlx::query(
        r#"
        SELECT payload_json
        FROM telemetry_events
        WHERE worker_id = ?1 AND kind = 'panic'
        ORDER BY ts DESC
        LIMIT 1
        "#,
    )
    .bind(worker_id)
    .fetch_optional(pool)
    .await?;

    if let Some(row) = row {
        let payload_json: String = row.get("payload_json");
        let payload: TelemetryPayload = serde_json::from_str(&payload_json)?;
        if let TelemetryPayload::Panic(p) = payload {
            return Ok(Some(format!("{} | {}", p.reason, p.last_state)));
        }
    }

    Ok(None)
}

pub async fn metric_points(pool: &SqlitePool, worker_id: &str, limit: i64) -> Result<Vec<HealthPoint>> {
    let rows = sqlx::query(
        r#"
        SELECT ts, payload_json
        FROM telemetry_events
        WHERE worker_id = ?1 AND kind = 'metric'
        ORDER BY ts DESC
        LIMIT ?2
        "#,
    )
    .bind(worker_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut points = Vec::with_capacity(rows.len());
    for row in rows {
        let ts: String = row.get("ts");
        let payload_json: String = row.get("payload_json");
        let payload: TelemetryPayload = serde_json::from_str(&payload_json)?;
        if let TelemetryPayload::Metric(m) = payload {
            points.push(HealthPoint {
                ts,
                cpu_pct: m.cpu_pct,
                ram_mb: m.ram_mb,
                progress_pct: m.progress_pct,
                omega: m.omega,
                knots: m.knots,
                max_coh: m.max_coh,
                coordination: m.coordination,
                chain_length: m.chain_length,
            });
        }
    }

    points.reverse();
    Ok(points)
}

pub async fn recent_events(pool: &SqlitePool, worker_id: &str, limit: i64) -> Result<Vec<TelemetryEnvelope>> {
    let rows = sqlx::query(
        r#"
        SELECT event_id, worker_id, span_id, trace_id, seq, ts, kind, payload_json
        FROM telemetry_events
        WHERE worker_id = ?1
        ORDER BY ts DESC
        LIMIT ?2
        "#,
    )
    .bind(worker_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let payload_json: String = row.get("payload_json");
        let payload: TelemetryPayload = serde_json::from_str(&payload_json)?;
        events.push(TelemetryEnvelope {
            event_id: row.get::<String, _>("event_id").parse()?,
            worker_id: row.get("worker_id"),
            span_id: row.get("span_id"),
            trace_id: row.get("trace_id"),
            seq: row.get::<i64, _>("seq") as u64,
            ts: chrono::DateTime::parse_from_rfc3339(&row.get::<String, _>("ts"))?.with_timezone(&Utc),
            kind: match row.get::<String, _>("kind").as_str() {
                "log" => telemetry_common::TelemetryKind::Log,
                "metric" => telemetry_common::TelemetryKind::Metric,
                "trace" => telemetry_common::TelemetryKind::Trace,
                "panic" => telemetry_common::TelemetryKind::Panic,
                _ => telemetry_common::TelemetryKind::Log,
            },
            payload,
        });
    }

    events.reverse();
    Ok(events)
}
