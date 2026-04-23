use hcsn_rust::hypergraph::{Hypergraph};
use hcsn_rust::rewrite_engine::RewriteEngine;
use hcsn_rust::observables::compute_omega;
use warp::Filter;
use tokio::sync::{broadcast, RwLock};
use std::sync::Arc;
use serde_json::json;
use std::collections::{HashSet, HashMap};
use fixedbitset::FixedBitSet;

const MAX_VERTICES: usize = 350;
const MAX_EDGES: usize = 700;
const STREAM_HZ: u64 = 15;

#[tokio::main]
async fn main() {
    println!("======================================================");
    println!("  HCSN Live Visualizer  -  Automated Emergence Node");
    println!("======================================================");
    println!("  WebSocket : ws://0.0.0.0:8765");
    println!("  Stream    : {} fps", STREAM_HZ);
    println!("  Open index.html in your browser");
    println!("======================================================");

    let (tx, _rx) = broadcast::channel(16);
    let state_tx = tx.clone();
    
    // Spawn simulation thread
    tokio::task::spawn_blocking(move || {
        run_simulation_loop(state_tx);
    });

    let ws_route = warp::path::end()
        .and(warp::ws())
        .map(move |ws: warp::ws::Ws| {
            let rx = tx.subscribe();
            ws.on_upgrade(move |socket| handle_client(socket, rx))
        });

    let index_route = warp::path::end()
        .and(warp::fs::file("index.html"));

    let routes = ws_route.or(index_route);

    println!("  HTTP      : http://localhost:8765");
    warp::serve(routes).run(([0, 0, 0, 0], 8765)).await;
}

async fn handle_client(mut ws: warp::ws::WebSocket, mut rx: broadcast::Receiver<String>) {
    use futures_util::StreamExt;
    use futures_util::SinkExt;
    
    loop {
        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    Ok(text) => {
                        if ws.send(warp::ws::Message::text(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            // Also need to consume from ws so it doesn't close
            msg = ws.next() => {
                if msg.is_none() { break; }
            }
        }
    }
}

fn run_simulation_loop(tx: broadcast::Sender<String>) {
    let mut h = Hypergraph::new();
    let v1 = h.add_vertex();
    let v2 = h.add_vertex();
    h.add_causal_relation(v1.id, v2.id);
    h.add_hyperedge(vec![v1.id, v2.id]);

    let p_create = std::env::var("HCSN_P_CREATE")
        .unwrap_or_else(|_| "0.60".to_string())
        .parse::<f64>()
        .unwrap_or(0.60);

    let mut engine = RewriteEngine::new(h, p_create, Some(1));
    engine.params.noise_bias = 0.0;
    engine.params.defect_injection = 0.0;
    engine.distance_memory_decay = 0.9;
    engine.verbose = false;

    let broadcast_interval = std::time::Duration::from_millis(1000 / STREAM_HZ);
    let mut last_broadcast = std::time::Instant::now();

    loop {
        engine.step();
        
        let now = std::time::Instant::now();
        if now.duration_since(last_broadcast) >= broadcast_interval {
            last_broadcast = now;
            
            let inter = match engine.cached_inter.as_ref() {
                Some(i) => i,
                None => continue,
            };

            if tx.receiver_count() > 0 {
                let omega = compute_omega(inter);
                
                // Purely bind to new Rust engine definitions
                let mut knot_mapping: HashMap<u64, u64> = HashMap::new();
                let mut knots_out = Vec::new();
                
                let mut max_coherence: f64 = 0.0;
                let mut total_mass: f64 = 0.0;

                for knot in engine.active_knots.values() {
                    for &vid in &knot.vertices {
                        knot_mapping.insert(vid, knot.id);
                    }
                    if knot.coherence > max_coherence { max_coherence = knot.coherence; }
                    total_mass += knot.mass;
                    
                    knots_out.push(json!({
                        "id": knot.id,
                        "coherence": ((knot.coherence * 1000.0).round() / 1000.0),
                        "mass": ((knot.mass * 1000.0).round() / 1000.0),
                        "age": knot.age
                    }));
                }

                let mut active_verts = Vec::new();
                let mut inactive_verts = Vec::new();

                for (id, v) in &engine.h.vertices {
                    let stability_val = engine.stability.get(id).copied().unwrap_or(0.0);
                    if knot_mapping.contains_key(id) {
                        active_verts.push((v, stability_val));
                    } else {
                        inactive_verts.push((v, stability_val));
                    }
                }
                
                let mut send_verts = active_verts;
                let remaining = MAX_VERTICES.saturating_sub(send_verts.len());
                
                if remaining > 0 && !inactive_verts.is_empty() {
                    let take = remaining.min(inactive_verts.len());
                    let skip = inactive_verts.len() - take;
                    send_verts.extend(inactive_verts.into_iter().skip(skip).take(take));
                }
                
                let mut send_ids = HashSet::new();
                let mut stab_max = 1.0_f64;
                
                let mut json_verts = Vec::new();
                for (v, val) in send_verts {
                    send_ids.insert(v.id);
                    if val > stab_max && val.is_finite() { stab_max = val; }
                    let cl = knot_mapping.get(&v.id).copied().unwrap_or(0); // 0 means inactive
                    
                    json_verts.push(json!({
                        "id": v.id,
                        "depth": v.depth,
                        "label": 0,
                        "xi": ((val * 1000000.0).round() / 1000000.0), // Mapping stability to frontend glow
                        "cluster": cl
                    }));
                }
                
                let mut edges_out = Vec::new();
                for edge in engine.h.hyperedges.values() {
                    if edge.vertices.len() >= 2 && edge.vertices.iter().all(|id| send_ids.contains(id)) {
                        edges_out.push(edge.vertices.clone());
                    }
                    if edges_out.len() >= MAX_EDGES { break; }
                }
                
                let state = json!({
                    "t": engine.time,
                    "phase": 1,
                    "phase_label": "OBSERVING SPONTANEOUS KNOTS",
                    "omega": ((omega * 1000000.0).round() / 1000000.0),
                    "xi_max": ((max_coherence * 1000.0).round() / 1000.0), // Repurposing ui field for max coherence
                    "vertices": json_verts,
                    "edges": edges_out,
                    "knots": knots_out,
                    "stats": {
                        "total_vertices": engine.h.vertices.len(),
                        "total_edges": engine.h.hyperedges.len(),
                        "xi_count": knot_mapping.len(),
                        "xi_clusters": engine.active_knots.len(),
                        "total_mass": ((total_mass * 10.0).round() / 10.0)
                    }
                });
                
                let _ = tx.send(state.to_string());
            }
        }
    }
}
