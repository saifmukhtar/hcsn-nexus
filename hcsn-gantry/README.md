# Gantry Observability Pipeline (Rust)

This workspace provides a two-part observability pipeline for agentic simulations.

## Crates

- `telemetry-common`: shared event schema (`Log`, `Metric`, `Trace`, `Panic`)
- `agent-producer`: worker-side instrumentation producer
- `observer-server`: Axum collector + SQLite storage + live dashboard
- `gantry-supervisor`: one-command launcher for observer + multiple workers

## Why this fits your use case

- Every worker has a unique `WorkerID`.
- Every emitted event has a `SpanID` and shared `TraceID`.
- Agents stream telemetry over HTTP to survive process crashes.
- Collector writes immediately to SQLite (WAL mode) for durability.
- `/ingest/protobuf` now decodes OTLP traces/metrics/logs into structured events, then persists them.
- Dashboard unifies:
  - Live feed per worker (SSE)
  - Health chart (CPU/RAM/Progress)
  - Black box recorder (last 50 logs + latest panic)

## Fedora-oriented performance choices

- Tokio async runtime for producer + collector
- SQLite pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, memory temp-store, larger cache
- Batched ingest from agents (`200ms` flush / `128` events)
- HTTP keepalive and pooled connections in producer

## Run

From workspace root (`gantry`), single command for everything:

```bash
cargo run -p gantry-supervisor
```

Key env vars for one-command mode:

```bash
WORKER_COUNT=10 PANIC_AT_STEP=25 RESTART_WORKERS=true cargo run -p gantry-supervisor
```

Run real `hcsn-rust` binaries as workers (recommended for your production scripts):

```bash
WORKER_BACKEND=hcsn \
WORKER_COUNT=5 \
HCSN_BIN=run_simulation \
HCSN_STEPS=60000 \
HCSN_P_CREATE=0.64 \
SEED_START=1 \
INGEST_URL=http://127.0.0.1:8080/ingest/json \
cargo run -p gantry-supervisor
```

Notes for `hcsn-rust` mode:

- Supervisor executes `hcsn-rust` workers and streams stdout/stderr into telemetry events.
- Progress table rows from `run_simulation` are parsed into dashboard metric points.
- Worker IDs are generated as `WORKER_PREFIX-<n>` and mapped to seed sequence from `SEED_START`.
- If you change `BIND_ADDR`, set `INGEST_URL` to the same host/port.

If you already run simulations separately in `hcsn-rust` and only want Gantry to observe script outputs:

```bash
WORKER_BACKEND=external \
HCSN_ROOT=/home/saif/hcsn-nexus/hcsn-rust \
HCSN_EXPORTS_DIR=/home/saif/hcsn-nexus/hcsn-rust/exports \
cargo run -p gantry-supervisor
```

In `external` mode, Gantry does not launch simulation workers. It watches exported JSON files and ingests updates into the dashboard automatically.

Open dashboard: `http://127.0.0.1:8080`

## OTLP trace export

`agent-producer` initializes `tracing` + `opentelemetry` and attempts OTLP export to:

- `OTLP_ENDPOINT` (default: `http://127.0.0.1:4317`)

If you are not running an OTLP receiver yet, HTTP ingest still works for logs/metrics/trace timeline events.

`observer-server` can also accept OTLP protobuf payloads on:

- `POST /ingest/protobuf` (decoded and stored as structured rows)

## Modular simulation hook

Replace `run_simulation(...)` in `agent-producer/src/simulation.rs` with your real simulation logic while reusing:

- `TelemetryClient::log(...)`
- `TelemetryClient::metric(...)`
- `TelemetryClient::trace(...)`
- `TelemetryClient::panic(...)`

This keeps instrumentation stable while you iterate simulation internals.
