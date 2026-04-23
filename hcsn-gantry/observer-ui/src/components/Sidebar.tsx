"use client";

import React, { useState, useEffect } from "react";
import { cn } from "@/lib/utils";
import { Activity, Play, Plus, Trash2, Database, Shield, Zap, Search, ChevronRight, Binary, Cpu } from "lucide-react";
import { motion, AnimatePresence } from "framer-motion";

interface SidebarProps {
  workers: string[];
  selectedWorker: string | null;
  onWorkerSelect: (id: string) => void;
}

export const Sidebar = ({ workers, selectedWorker, onWorkerSelect }: SidebarProps) => {
  const [isLaunching, setIsLaunching] = useState(false);
  const [params, setParams] = useState({ seed: 1, p_create: 0.6, steps: 5000 });

  const handleLaunch = async () => {
    try {
      const res = await fetch("/api/launch", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(params),
      });
      if (res.ok) {
        setIsLaunching(false);
      }
    } catch (err) {
      console.error("Launch failed:", err);
    }
  };

  return (
    <aside className="w-72 flex flex-col h-screen border-r border-[#222] bg-black sticky top-0">
      <div className="p-6 flex flex-col h-full space-y-8">
        {/* Logo / Header */}
        <div className="flex items-center gap-3">
          <div className="w-1.5 h-10 bg-white" />
          <div>
            <h1 className="text-xl font-bold tracking-tighter text-white">GANTRY</h1>
            <p className="text-[10px] uppercase tracking-widest text-[#666] font-bold">Scientific Observer</p>
          </div>
        </div>

        {/* Navigation / Discovery */}
        <nav className="flex-1 space-y-1 overflow-y-auto custom-scrollbar">
          <div className="flex items-center justify-between mb-4 px-2">
            <p className="text-[10px] uppercase font-bold text-[#666] tracking-widest">Active Instances</p>
            <button 
              onClick={() => setIsLaunching(!isLaunching)}
              className="p-1 hover:bg-[#111] transition-colors rounded text-white group"
            >
              <Plus className={cn("w-3.5 h-3.5 transition-transform", isLaunching && "rotate-45")} />
            </button>
          </div>

          <AnimatePresence>
            {isLaunching && (
              <motion.div 
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: "auto" }}
                exit={{ opacity: 0, height: 0 }}
                className="mb-6 px-2 space-y-3 overflow-hidden"
              >
                <div className="p-4 bg-[#0a0a0a] border border-[#222] rounded space-y-3">
                  <div className="space-y-1">
                    <label className="text-[9px] uppercase font-bold text-[#666]">Seed</label>
                    <input 
                      type="number" 
                      value={params.seed}
                      onChange={e => setParams({...params, seed: parseInt(e.target.value) || 1})}
                      className="w-full bg-black border border-[#333] p-2 text-xs text-white outline-none focus:border-white transition-colors"
                    />
                  </div>
                  <div className="space-y-1">
                    <label className="text-[9px] uppercase font-bold text-[#666]">P(Create)</label>
                    <input 
                      type="number" 
                      step="0.01" 
                      value={params.p_create}
                      onChange={e => setParams({...params, p_create: parseFloat(e.target.value) || 0.6})}
                      className="w-full bg-black border border-[#333] p-2 text-xs text-white outline-none focus:border-white transition-colors"
                    />
                  </div>
                  <button 
                    onClick={handleLaunch}
                    className="w-full bg-white text-black py-2 text-[10px] uppercase font-bold tracking-widest hover:bg-[#eee] transition-colors"
                  >
                    Launch Simulation
                  </button>
                </div>
              </motion.div>
            )}
          </AnimatePresence>
          
          <div className="space-y-1">
            {workers.map((worker) => (
              <button
                key={worker}
                onClick={() => onWorkerSelect(worker)}
                className={cn(
                  "flex items-center gap-3 w-full px-4 py-3 border transition-all duration-150 text-[11px] font-mono",
                  selectedWorker === worker
                    ? "bg-white text-black border-white"
                    : "text-[#666] hover:bg-[#111] hover:text-white border-transparent"
                )}
              >
                <Binary className={cn("w-3.5 h-3.5", selectedWorker === worker ? "text-black" : "text-[#444]")} />
                <span className="truncate">{worker}</span>
                {selectedWorker === worker && (
                  <div className="ml-auto w-1 h-1 bg-black rounded-full" />
                )}
              </button>
            ))}
            {workers.length === 0 && (
              <p className="text-[10px] italic text-[#444] px-4 py-8 text-center bg-[#050505] border border-dashed border-[#222]">
                No discovered simulations.
              </p>
            )}
          </div>
        </nav>

        {/* Status / Footer */}
        <div className="pt-6 space-y-4">
          <div className="flex items-center justify-between px-2">
             <div className="flex items-center gap-2">
                <div className="w-1.5 h-1.5 bg-[#333]" />
                <span className="text-[10px] font-mono text-[#666]">SYSTEM READY</span>
             </div>
             <Shield className="w-3.5 h-3.5 text-[#333]" />
          </div>
        </div>
      </div>
    </aside>
  );
};
