mod simulation;
mod telemetry;

use anyhow::Result;
use opentelemetry::{global, KeyValue};
use opentelemetry::trace::TracerProvider;
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::{trace::SdkTracerProvider, Resource};
use simulation::{run_simulation, SimulationConfig};
use telemetry::TelemetryClient;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<()> {
    let worker_id = std::env::var("WORKER_ID").unwrap_or_else(|_| format!("worker-{}", Uuid::new_v4()));
    let ingest_url = std::env::var("INGEST_URL").unwrap_or_else(|_| "http://127.0.0.1:8080/ingest/json".to_string());
    let otlp_endpoint = std::env::var("OTLP_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:4317".to_string());
    let panic_step = std::env::var("PANIC_AT_STEP").ok().and_then(|v| v.parse::<u32>().ok());

    init_tracing(&worker_id, &otlp_endpoint)?;

    let client = TelemetryClient::new(worker_id.clone(), ingest_url);
    tracing::info!(worker_id = %worker_id, "agent starting");

    let result = run_simulation(
        client.clone(),
        SimulationConfig {
            total_steps: 120,
            panic_step,
        },
    )
    .await;

    match &result {
        Ok(_) => tracing::info!(worker_id = %worker_id, "simulation completed"),
        Err(err) => tracing::error!(worker_id = %worker_id, error = %err, "simulation crashed"),
    }

    result
}

fn init_tracing(worker_id: &str, otlp_endpoint: &str) -> Result<()> {
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .with_endpoint(otlp_endpoint)
        .build()?;

    let provider = SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(
            Resource::builder_empty()
                .with_attributes([
                    KeyValue::new("service.name", "agent-producer"),
                    KeyValue::new("worker.id", worker_id.to_string()),
                ])
                .build(),
        )
        .build();

    let tracer = provider.tracer("agent-tracer");
    global::set_tracer_provider(provider);

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_subscriber::fmt::layer().json())
        .with(tracing_opentelemetry::layer().with_tracer(tracer))
        .init();

    Ok(())
}
