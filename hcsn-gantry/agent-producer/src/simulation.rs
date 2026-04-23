use std::time::Duration;

use anyhow::{bail, Result};
use rand::Rng;
use tokio::time::sleep;
use tracing::info;
use uuid::Uuid;

use crate::telemetry::TelemetryClient;

pub struct SimulationConfig {
    pub total_steps: u32,
    pub panic_step: Option<u32>,
}

pub async fn run_simulation(client: TelemetryClient, cfg: SimulationConfig) -> Result<()> {
    for step in 1..=cfg.total_steps {
        let stage_id = Uuid::new_v4().to_string();
        let stage_name = format!("tick_{step}");

        let stage_span = tracing::info_span!(
            "simulation_tick",
            worker_id = %client.worker_id(),
            span_id = %stage_id,
            stage = %stage_name,
            step = step
        );

        let _guard = stage_span.enter();
        let progress_pct = (step as f32 / cfg.total_steps as f32) * 100.0;

        client.trace(&stage_id, &stage_name, "step started").await;
        client.log(&stage_id, "INFO", format!("processing step {step}"), module_path!()).await;

        let mut rng = rand::rng();
        let cpu = rng.random_range(35.0..93.0);
        let ram = rng.random_range(128.0..2048.0);
        client.metric(&stage_id, cpu, ram, progress_pct).await;

        info!(progress_pct, cpu, ram, "simulation tick complete");

        if cfg.panic_step == Some(step) {
            client
                .panic(&stage_id, "simulated panic for recovery testing", format!("failed at step {step}"))
                .await;
            bail!("worker panic simulated at step {step}");
        }

        sleep(Duration::from_millis(350)).await;
    }

    Ok(())
}
