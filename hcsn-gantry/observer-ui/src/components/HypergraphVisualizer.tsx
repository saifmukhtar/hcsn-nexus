"use client";

import React, { useRef, useMemo, useState, useEffect } from "react";
import { Canvas, useFrame } from "@react-three/fiber";
import { OrbitControls, PerspectiveCamera, Outlines, Float, Text } from "@react-three/drei";
import * as THREE from "three";

// ── Types for Hypergraph ──────────────────────────────────────────
interface Vertex {
  id: string;
  depth: number;
  xi: number;
  cluster: number;
  pos?: [number, number, number];
  vel?: [number, number, number];
}

interface HypergraphProps {
  vertices: Vertex[];
  edges: string[][];
  xiMax: number;
}

// ── Vertex Points ──────────────────────────────────────────────────
const Vertices = ({ vertices, xiMax }: { vertices: Vertex[], xiMax: number }) => {
  const meshRef = useRef<THREE.Points>(null);
  
  const { positions, colors, sizes } = useMemo(() => {
    const posArr = new Float32Array(vertices.length * 3);
    const colArr = new Float32Array(vertices.length * 3);
    const sizeArr = new Float32Array(vertices.length);
    
    vertices.forEach((v, i) => {
      posArr[i * 3] = v.pos?.[0] || 0;
      posArr[i * 3 + 1] = v.pos?.[1] || 0;
      posArr[i * 3 + 2] = v.pos?.[2] || 0;
      
      // Compute color based on xi and cluster (amber/magenta/cyan)
      const t = Math.min(v.xi / Math.max(xiMax, 1e-9), 1.0);
      if (t < 0.005) {
        // Inactive: steel blue
        colArr[i * 3] = 0.10; colArr[i * 3 + 1] = 0.22; colArr[i * 3 + 2] = 0.42;
      } else if (v.cluster === 0) {
        // P1: Amber
        colArr[i * 3] = 1.0; colArr[i * 3 + 1] = 0.58; colArr[i * 3 + 2] = 0.0;
      } else if (v.cluster === 1) {
        // P2: Magenta
        colArr[i * 3] = 1.0; colArr[i * 3 + 1] = 0.0; colArr[i * 3 + 2] = 0.67;
      } else {
        // Others: Cyan-ish
        colArr[i * 3] = 0.0; colArr[i * 3 + 1] = 0.6 + t * 0.4; colArr[i * 3 + 2] = 0.8 + t * 0.2;
      }
      
      sizeArr[i] = 1.5 + t * 6.0;
    });
    
    return { positions: posArr, colors: colArr, sizes: sizeArr };
  }, [vertices, xiMax]);

  return (
    <points ref={meshRef}>
      <bufferGeometry>
        <bufferAttribute 
          attach="attributes-position" 
          count={positions.length / 3} 
          array={positions} 
          itemSize={3}
          args={[positions, 3]} 
        />
        <bufferAttribute 
          attach="attributes-color" 
          count={colors.length / 3} 
          array={colors} 
          itemSize={3}
          args={[colors, 3]} 
        />
        <bufferAttribute 
          attach="attributes-size" 
          count={sizes.length} 
          array={sizes} 
          itemSize={1}
          args={[sizes, 1]} 
        />
      </bufferGeometry>
      <shaderMaterial
        vertexColors
        transparent
        depthWrite={false}
        vertexShader={`
          attribute float size;
          varying vec3 vColor;
          void main() {
            vColor = color;
            vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
            gl_PointSize = size * (300.0 / -mvPosition.z);
            gl_Position = projectionMatrix * mvPosition;
          }
        `}
        fragmentShader={`
          varying vec3 vColor;
          void main() {
            vec2 uv = gl_PointCoord * 2.0 - 1.0;
            float d = dot(uv, uv);
            if (d > 1.0) discard;
            float core = exp(-d * 4.0);
            float halo = exp(-d * 1.2) * 0.4;
            gl_FragColor = vec4(vColor + vColor * core * 0.8, (core + halo));
          }
        `}
      />
    </points>
  );
};

// ── Edge Lines ────────────────────────────────────────────────────
const Edges = ({ vertices, edges }: { vertices: Map<string, Vertex>, edges: string[][] }) => {
  const { positions, colors } = useMemo(() => {
    const posArr: number[] = [];
    const colArr: number[] = [];
    
    edges.forEach(edge => {
      for (let i = 0; i < edge.length - 1; i++) {
        const vA = vertices.get(edge[i]);
        const vB = vertices.get(edge[i+1]);
        if (vA && vB && vA.pos && vB.pos) {
          posArr.push(...vA.pos, ...vB.pos);
          
          const act = (vA.xi + vB.xi) > 0.01;
          const sameCl = act && vA.cluster === vB.cluster && vA.cluster >= 0;
          
          let color: [number, number, number] = [0.1, 0.2, 0.4];
          if (sameCl) {
            color = vA.cluster === 0 ? [1, 0.58, 0] : [1, 0, 0.67];
          } else if (act) {
            color = [1, 0.9, 0]; // Interaction
          }
          colArr.push(...color, ...color);
        }
      }
    });
    
    return { 
      positions: new Float32Array(posArr), 
      colors: new Float32Array(colArr) 
    };
  }, [vertices, edges]);

  if (positions.length === 0) return null;

  return (
    <lineSegments>
      <bufferGeometry>
        <bufferAttribute 
          attach="attributes-position" 
          count={positions.length / 3} 
          array={positions} 
          itemSize={3}
          args={[positions, 3]} 
        />
        <bufferAttribute 
          attach="attributes-color" 
          count={colors.length / 3} 
          array={colors} 
          itemSize={3}
          args={[colors, 3]} 
        />
      </bufferGeometry>
      <lineBasicMaterial vertexColors transparent opacity={0.6} depthWrite={false} />
    </lineSegments>
  );
};

// ── Main Scene ────────────────────────────────────────────────────
export const HypergraphVisualizer = ({ vertices, edges, xiMax }: HypergraphProps) => {
  const vMap = useMemo(() => new Map(vertices.map(v => [v.id, v])), [vertices]);

  return (
    <div className="w-full h-full bg-black/40 rounded-xl overflow-hidden relative group border border-border/50">
      <div className="absolute top-4 left-4 z-10 pointer-events-none">
        <div className="flex items-center gap-2 mb-1">
          <div className="w-2 h-2 rounded-full bg-accent animate-pulse shadow-[0_0_8px_rgba(102,217,182,0.6)]" />
          <span className="text-[10px] font-bold tracking-widest text-accent uppercase">Live Rendering</span>
        </div>
        <h3 className="text-xs font-mono text-muted/60 lowercase tracking-tighter">hypergraph::instanced_mesh_v2</h3>
      </div>

      <div className="absolute bottom-4 right-4 z-10 flex gap-2">
        <LegendItem color="#FF9500" label="P1 (Amber)" />
        <LegendItem color="#FF00AA" label="P2 (Magenta)" />
        <LegendItem color="#00d4ff" label="Defect" />
      </div>

      <Canvas dpr={[1, 2]}>
        <PerspectiveCamera makeDefault position={[0, 40, 140]} fov={55} />
        <OrbitControls makeDefault enableDamping dampingFactor={0.05} />
        
        <ambientLight intensity={0.4} />
        <pointLight position={[0, 60, 80]} intensity={2.2} color="#FF9500" />
        <pointLight position={[-80, -40, -60]} intensity={1.4} color="#FF00AA" />
        <pointLight position={[100, 80, 0]} intensity={0.7} color="#0055cc" />
        
        <Vertices vertices={vertices} xiMax={xiMax} />
        <Edges vertices={vMap} edges={edges} />
        
        <fogExp2 attach="fog" args={["#000000", 0.0018]} />
      </Canvas>
    </div>
  );
};

const LegendItem = ({ color, label }: { color: string, label: string }) => (
  <div className="flex items-center gap-1.5 px-2 py-1 glass rounded-full opacity-60 group-hover:opacity-100 transition-opacity">
    <div className="w-1.5 h-1.5 rounded-full" style={{ backgroundColor: color, boxShadow: `0 0 6px ${color}` }} />
    <span className="text-[9px] font-mono font-bold tracking-tight text-white uppercase">{label}</span>
  </div>
);
