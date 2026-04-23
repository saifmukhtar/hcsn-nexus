"use client";

import { useState, useEffect, useCallback } from "react";

export interface TelemetryMessage {
  worker_id: string;
  ts: string;
  kind: string;
  message: string;
}

export interface HealthPoint {
  ts: string;
  cpu_pct: number;
  ram_mb: number;
  progress_pct: number;
  omega?: number;
  knots?: number;
  max_coh?: number;
  coordination?: number;
  chain_length?: number;
}

export function useObserver(worker_id: string | null) {
  const [logs, setLogs] = useState<TelemetryMessage[]>([]);
  const [health, setHealth] = useState<HealthPoint[]>([]);
  const [workers, setWorkers] = useState<string[]>([]);
  const [isConnected, setIsConnected] = useState(false);

  // Fetch workers list
  useEffect(() => {
    const fetchWorkers = async () => {
      try {
        const res = await fetch("/api/workers");
        if (!res.ok) {
          console.warn(`Workers API returned ${res.status}`);
          return;
        }
        const text = await res.text();
        try {
          const data = JSON.parse(text);
          setWorkers(data);
        } catch (parseErr) {
          console.error("Failed to parse workers JSON. Received:", text.slice(0, 100));
        }
      } catch (err) {
        console.error("Failed to fetch workers:", err);
      }
    };
    fetchWorkers();
    const interval = setInterval(fetchWorkers, 5000);
    return () => clearInterval(interval);
  }, []);

  // Connect to SSE feed
  useEffect(() => {
    if (!worker_id) return;

    setIsConnected(false);
    setLogs([]);
    
    const source = new EventSource(`/api/feed/${encodeURIComponent(worker_id)}`);
    
    source.onopen = () => setIsConnected(true);
    
    source.addEventListener("telemetry", (ev) => {
      if (!ev.data) return;
      try {
        const msg = JSON.parse(ev.data) as TelemetryMessage;
        setLogs(prev => [...prev.slice(-299), msg]);
      } catch (err) {
        console.error("Failed to parse telemetry event data. Received:", ev.data.slice(0, 100));
      }
    });

    source.onerror = () => {
      setIsConnected(false);
      source.close();
    };

    return () => source.close();
  }, [worker_id]);

  // Poll for health metrics
  useEffect(() => {
    if (!worker_id) return;

    const fetchHealth = async () => {
      try {
        const res = await fetch(`/api/health/${encodeURIComponent(worker_id)}`);
        if (!res.ok) return;
        const text = await res.text();
        try {
          const data = JSON.parse(text);
          setHealth(data);
        } catch (parseErr) {
          console.error("Failed to parse health JSON. Received:", text.slice(0, 100));
        }
      } catch (err) {
        console.error("Failed to fetch health:", err);
      }
    };

    fetchHealth();
    const interval = setInterval(fetchHealth, 2000);
    return () => clearInterval(interval);
  }, [worker_id]);

  return { logs, health, workers, isConnected };
}
