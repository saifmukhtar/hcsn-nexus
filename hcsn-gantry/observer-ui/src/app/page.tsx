"use client";

import React, { useState, useMemo } from "react";
import { Sidebar } from "@/components/Sidebar";
import { Header } from "@/components/Header";
import { MetricsPanel } from "@/components/MetricsPanel";
import { LogTerminal, LogEntry } from "@/components/LogTerminal";
import { useObserver } from "@/lib/hooks";
import { motion, AnimatePresence } from "framer-motion";
import { Binary, Activity, Zap, Cpu, Gauge, Layers, Info } from "lucide-react";
import { cn } from "@/lib/utils";

export default function Home() {
  const [selectedWorker, setSelectedWorker] = useState<string | null>(null);
  const { logs, health, workers, isConnected } = useObserver(selectedWorker);

  // Transform logs to LogEntry format
  const logEntries = useMemo((): LogEntry[] => {
    return logs.map(l => ({
      ts: l.ts.split('T')[1].split('.')[0], // HH:MM:SS
      level: l.kind.toUpperCase() as any,
      message: l.message,
      module: "HCSN",
    }));
  }, [logs]);

  // Transform health to chart data
  const charts = useMemo(() => {
    return {
      cpu: health.map(h => ({ ts: h.ts, value: h.cpu_pct })),
      ram: health.map(h => ({ ts: h.ts, value: h.ram_mb })),
      omega: health.map(h => ({ ts: h.ts, value: h.omega ?? 0 })),
      knots: health.map(h => ({ ts: h.ts, value: h.knots ?? 0 })),
    };
  }, [health]);

  return (
    <div className="flex h-screen bg-black text-white overflow-hidden font-sans selection:bg-white selection:text-black">
      <Sidebar 
        workers={workers} 
        selectedWorker={selectedWorker} 
        onWorkerSelect={setSelectedWorker} 
      />
      
      <div className="flex-1 flex flex-col min-w-0 overflow-y-auto">
        <Header />
        
        <main className="flex-1 p-10 space-y-10 scroll-smooth">
          {/* Status Bar */}
          <div className="flex items-center justify-between border-b border-[#111] pb-6">
            <div className="flex items-center gap-6">
               <div className="flex flex-col">
                  <span className="text-[9px] font-bold text-[#444] uppercase tracking-widest">Active Stream</span>
                  <span className="text-sm font-mono font-bold text-white tracking-tighter">{selectedWorker || "NO_SOURCE"}</span>
               </div>
               <div className="w-1 h-8 bg-[#111]" />
               <div className="flex flex-col">
                  <span className="text-[9px] font-bold text-[#444] uppercase tracking-widest">Connectivity</span>
                  <span className={cn(
                    "text-[11px] font-mono font-bold uppercase tracking-tight",
                    isConnected ? "text-white" : "text-red-500"
                  )}>
                    {isConnected ? "LINK_ESTABLISHED" : "LINK_FAIL"}
                  </span>
               </div>
            </div>
            
            <div className="flex items-center gap-3">
               <div className="px-2 py-1 bg-white text-black text-[9px] font-bold uppercase tracking-widest">
                  Live Mode
               </div>
            </div>
          </div>

          {!selectedWorker ? (
            <div className="flex-1 flex flex-col items-center justify-center space-y-6 opacity-20 py-40 bg-[#020202] border border-dashed border-[#111]">
               <Activity className="w-16 h-16" />
               <div className="text-center space-y-1">
                  <p className="text-xs font-bold uppercase tracking-[0.4em]">Awaiting Source Selection</p>
                  <p className="text-[10px] font-mono text-[#666]">Discovering HCSN processes in gantry/logs/...</p>
               </div>
            </div>
          ) : (
            <motion.div 
              initial={{ opacity: 0, y: 10 }}
              animate={{ opacity: 1, y: 0 }}
              className="space-y-10 pb-20"
            >
              {/* Top Metrics Grid */}
              <section className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-4 gap-4">
                <MetricsPanel title="CPU Usage" data={charts.cpu} unit="%" />
                <MetricsPanel title="Memory" data={charts.ram} unit="MB" />
                <MetricsPanel title="Ω Closure" data={charts.omega} unit="RATIO" />
                <MetricsPanel title="Topological Knots" data={charts.knots} unit="COUNT" />
              </section>

              {/* Central Observation Deck */}
              <section className="h-[600px] flex flex-col space-y-4">
                <div className="flex items-center justify-between px-2">
                   <div className="flex items-center gap-3">
                      <Binary className="w-4 h-4 text-white" />
                      <h2 className="text-[11px] font-bold uppercase tracking-[0.3em] text-[#666]">Log Sequential Analysis</h2>
                   </div>
                   <div className="text-[9px] font-mono text-[#444] uppercase">
                      Stream_Latency: ~2ms
                   </div>
                </div>
                <LogTerminal logs={logEntries} className="flex-1" />
              </section>

              {/* Detailed Specs Reveal */}
              <section className="grid grid-cols-1 lg:grid-cols-3 gap-6 pt-10 border-t border-[#111]">
                 <div className="space-y-4">
                    <h3 className="text-[9px] font-bold uppercase tracking-widest text-[#444]">System Context</h3>
                    <div className="p-6 bg-[#050505] border border-[#222] space-y-2">
                       <SpecRow label="Architecture" value="x86_64_AVX2" />
                       <SpecRow label="Runtime" value="Rust_v1.75" />
                       <SpecRow label="PID" value={selectedWorker.split('_').pop() || "N/A"} />
                    </div>
                 </div>
                 <div className="space-y-4">
                    <h3 className="text-[9px] font-bold uppercase tracking-widest text-[#444]">Pipeline Metadata</h3>
                    <div className="p-6 bg-[#050505] border border-[#222] space-y-2">
                       <SpecRow label="Source" value="Local_Process" />
                       <SpecRow label="Priority" value="High_Performance" />
                       <SpecRow label="Transport" value="JSONL_Tail" />
                    </div>
                 </div>
                 <div className="space-y-4">
                    <h3 className="text-[9px] font-bold uppercase tracking-widest text-[#444]">Security Policy</h3>
                    <div className="p-6 bg-[#050505] border border-[#222] space-y-2">
                       <SpecRow label="Status" value="Linked_Verified" />
                       <SpecRow label="Environment" value="Gantry_Sandboxed" />
                       <SpecRow label="Access" value="Full_Read_Write" />
                    </div>
                 </div>
              </section>
            </motion.div>
          )}
        </main>
      </div>
    </div>
  );
}

const SpecRow = ({ label, value }: { label: string, value: string }) => (
  <div className="flex items-center justify-between">
    <span className="text-[10px] font-mono text-[#666]">{label}:</span>
    <span className="text-[10px] font-mono font-bold text-white uppercase tracking-tighter">{value}</span>
  </div>
);
