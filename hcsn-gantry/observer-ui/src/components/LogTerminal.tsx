"use client";

import React, { useRef, useEffect } from "react";
import { cn } from "@/lib/utils";
import { Terminal, ShieldCheck, AlertCircle, Info, Bug, ChevronRight } from "lucide-react";

export interface LogEntry {
  ts: string;
  level: "INFO" | "WARN" | "ERROR" | "DEBUG" | "PANIC";
  message: string;
  module: string;
}

interface LogTerminalProps {
  logs: LogEntry[];
  className?: string;
}

export const LogTerminal = ({ logs, className }: LogTerminalProps) => {
  const terminalRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (terminalRef.current) {
      terminalRef.current.scrollTop = terminalRef.current.scrollHeight;
    }
  }, [logs]);

  return (
    <div className={cn("overflow-hidden flex flex-col h-full bg-black border border-[#222] font-mono group transition-colors hover:border-[#444]", className)}>
      <div className="flex items-center justify-between px-6 py-4 border-b border-[#222] bg-[#050505]">
        <div className="flex items-center gap-4">
          <div className="flex items-center gap-2">
             <div className="w-1.5 h-1.5 bg-white" />
             <span className="text-[10px] uppercase font-bold text-[#666] tracking-[0.2em]">Live Stream :: HCSN_RUST</span>
          </div>
          <div className="text-[9px] text-white/40 border border-[#222] px-2 py-0.5 uppercase tracking-tighter">
             BUFFER::300_LIMIT
          </div>
        </div>
        <div className="flex items-center gap-10">
           <div className="flex items-center gap-2">
              <span className="text-[10px] font-bold text-[#444]">STATE: </span>
              <span className="text-[10px] font-bold text-white uppercase tracking-widest">ACTIVE_MONITOR</span>
           </div>
        </div>
      </div>

      <div 
        ref={terminalRef}
        className="flex-1 overflow-auto p-6 text-[12px] leading-relaxed space-y-1.5 scroll-smooth custom-scrollbar"
      >
        {logs.map((log, i) => (
          <div key={i} className="flex gap-4 group/line transition-colors">
            <span className="text-[#333] select-none w-20 shrink-0 font-bold tracking-tighter">
               {log.ts}
            </span>
            <span className={cn(
              "font-bold shrink-0 text-[10px] uppercase tracking-widest",
              log.level === "PANIC" ? "text-red-500 animate-pulse" : "text-[#555]"
            )}>
              {log.level.padEnd(5)}
            </span>
            <span className="text-[#999] whitespace-pre-wrap flex-1">{log.message}</span>
            <div className="opacity-0 group-hover/line:opacity-100 transition-opacity">
               <ChevronRight className="w-3.5 h-3.5 text-[#333]" />
            </div>
          </div>
        ))}
        {logs.length === 0 && (
          <div className="h-full flex flex-col items-center justify-center space-y-4 opacity-5">
            <Terminal className="w-16 h-16" />
            <p className="text-xs uppercase font-bold tracking-[0.4em]">Listening for telemetry...</p>
          </div>
        )}
      </div>
    </div>
  );
};
