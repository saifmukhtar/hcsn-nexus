"use client";

import React from "react";
import { cn } from "@/lib/utils";
import { AreaChart, Area, XAxis, YAxis, ResponsiveContainer } from "recharts";

interface MetricData {
  ts: string;
  value: number;
}

interface MetricsPanelProps {
  title: string;
  data: MetricData[];
  color?: string;
  unit?: string;
  className?: string;
}

export const MetricsPanel = ({ title, data, color = "#fff", unit, className }: MetricsPanelProps) => {
  const latestValue = data.length > 0 ? data[data.length - 1].value : 0;

  return (
    <div className={cn("p-8 border border-[#222] bg-black flex flex-col group transition-all hover:border-[#444]", className)}>
      <div className="flex justify-between items-start mb-10">
        <div className="space-y-4">
          <div className="flex items-center gap-3">
             <div className="w-1 h-3 bg-white" />
             <h3 className="text-[10px] uppercase font-bold text-[#666] tracking-[0.3em] font-sans">{title}</h3>
          </div>
          <div className="flex items-baseline gap-2">
            <span className="text-4xl font-mono tracking-tighter text-white tabular-nums">
              {latestValue.toLocaleString(undefined, { minimumFractionDigits: 1, maximumFractionDigits: 3 })}
            </span>
            {unit && <span className="text-[10px] font-bold text-[#444] uppercase tracking-widest">{unit}</span>}
          </div>
        </div>
      </div>

      <div className="h-44 w-full -mx-2">
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart data={data}>
            <Area 
              type="step" 
              dataKey="value" 
              stroke={color} 
              strokeWidth={1}
              fillOpacity={0.05} 
              fill={color} 
              isAnimationActive={false}
            />
            <XAxis dataKey="ts" hide />
            <YAxis hide />
          </AreaChart>
        </ResponsiveContainer>
      </div>
    </div>
  );
};
