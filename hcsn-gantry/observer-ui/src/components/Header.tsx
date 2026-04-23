"use client";

import React from "react";
import { cn } from "@/lib/utils";
import { Search, Bell, User, Clock, Terminal, Activity, Zap, Cpu } from "lucide-react";

export const Header = () => {
  const [time, setTime] = React.useState<string>("");

  React.useEffect(() => {
    setTime(new Date().toISOString());
    const interval = setInterval(() => {
      setTime(new Date().toISOString());
    }, 1000);
    return () => clearInterval(interval);
  }, []);

  return (
    <header className="h-16 flex items-center justify-between px-10 bg-black border-b border-[#222] sticky top-0 z-20">
      <div className="flex items-center gap-10">
        <div className="flex items-baseline gap-2">
          <span className="text-[10px] font-bold text-[#666] tracking-[0.2em]">OBSERVER</span>
          <div className="w-1.5 h-1.5 bg-[#444]" />
          <span className="text-xs font-mono tracking-tighter text-white uppercase italic opacity-40">Science Research Pipeline v1.2</span>
        </div>

        <div className="flex items-center gap-8 border-l border-[#222] pl-8 h-8">
           <StatItem label="Discovery-Service" value="TICK_0ms" />
           <StatItem label="Shared-Logs" value="RAW_JS1" />
           <StatItem label="Ingestion-Queue" value="0_OP" />
        </div>
      </div>

      <div className="flex items-center gap-6">
        <div className="flex items-center gap-2 border border-[#333] px-3 py-1.5">
           <Clock className="w-3 h-3 text-[#666]" />
           <span className="text-[10px] font-mono text-white tabular-nums">{time || "INITIALIZING..."}</span>
        </div>
        <div className="w-8 h-8 bg-white flex items-center justify-center">
          <Terminal className="w-4 h-4 text-black" />
        </div>
      </div>
    </header>
  );
};

const StatItem = ({ label, value }: { label: string, value: string }) => (
  <div className="flex flex-col">
    <span className="text-[8px] uppercase font-bold text-[#444] tracking-widest">{label}</span>
    <span className="text-[11px] font-mono font-bold text-white tracking-tight">{value}</span>
  </div>
);
