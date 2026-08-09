/* ControlTab (F2.3 重构) — 运行控制：进程状态药丸卡 + 日志着色。
 * 视觉对齐 testhub 设计语言（语义色、圆角卡片、细滚动条）。
 */
import { useState, useEffect, useCallback } from "react";
import { Activity, Cpu, HardDrive, ScrollText } from "lucide-react";
import { ScrollArea } from "@/components/ui/scroll-area";
import { GradientStatCard, StatusPill } from "./ui/feedback";
import type { ProcessInfo } from "../lib/types";
import { useUiMessages } from "../lib/i18n";

function ProcessCard({ proc, selected, onSelect }: { proc: ProcessInfo; selected: boolean; onSelect: () => void }) {
  const t = useUiMessages();
  return (
    <button
      onClick={onSelect}
      className="w-full text-left relative rounded-xl border bg-card p-4 transition-all pl-5"
      style={{ borderColor: selected ? "var(--color-primary)" : "var(--color-border)" }}
    >
      {selected && (
        <span className="absolute left-0 top-4 bottom-4 w-[3px] rounded-r-full" style={{ background: "var(--color-primary)" }} />
      )}
      <div className="flex items-center gap-2 mb-2">
        <StatusPill tone={proc.is_self ? "info" : "success"}>
          {proc.is_self ? t.control.thisProcess : "运行中"}
        </StatusPill>
        <span className="text-[12px] font-semibold font-mono">PID {proc.pid}</span>
      </div>
      <div className="grid grid-cols-3 gap-3 mb-2">
        <div>
          <p className="text-[9px] uppercase text-muted-foreground">CPU</p>
          <p className="text-[13px] font-semibold tabular-nums">{proc.cpu.toFixed(1)}%</p>
        </div>
        <div>
          <p className="text-[9px] uppercase text-muted-foreground">RAM</p>
          <p className="text-[13px] font-semibold tabular-nums">{proc.rss_mb.toFixed(0)} MB</p>
        </div>
        <div>
          <p className="text-[9px] uppercase text-muted-foreground">{t.control.uptime}</p>
          <p className="text-[13px] font-semibold tabular-nums">{proc.elapsed}</p>
        </div>
      </div>
      <p className="text-[10px] text-muted-foreground font-mono truncate">{proc.command}</p>
    </button>
  );
}

function LogViewer() {
  const t = useUiMessages();
  const [lines, setLines] = useState<string[]>([]);

  useEffect(() => {
    const poll = setInterval(async () => {
      try {
        const res = await fetch("/api/logs?lines=200");
        const data = await res.json();
        setLines(data.lines ?? []);
      } catch { /* ignore */ }
    }, 2000);
    fetch("/api/logs?lines=200").then((r) => r.json()).then((d) => setLines(d.lines ?? [])).catch(() => {});
    return () => clearInterval(poll);
  }, []);

  return (
    <div className="rounded-xl border border-border/40 bg-black/30 overflow-hidden">
      <div className="px-4 py-2 border-b border-border/20 flex items-center gap-2">
        <ScrollText className="w-3.5 h-3.5 text-muted-foreground" />
        <span className="text-[11px] font-medium text-muted-foreground">{t.control.processLogs}</span>
        <span className="text-[10px] text-muted-foreground/60 ml-auto">{lines.length} 行</span>
      </div>
      <ScrollArea className="h-[400px]">
        <div className="p-3 font-mono text-[10px] leading-relaxed">
          {lines.length === 0 ? (
            <p className="text-muted-foreground/50 text-center py-8">{t.control.noLogs}</p>
          ) : (
            lines.map((line, i) => {
              const isErr = line.includes("level=error");
              const isWarn = line.includes("level=warn");
              return (
                <div
                  key={i}
                  className="py-[1px]"
                  style={{ color: isErr ? "var(--color-danger)" : isWarn ? "var(--color-warning)" : "var(--color-text-muted)" }}
                >
                  {line}
                </div>
              );
            })
          )}
        </div>
      </ScrollArea>
    </div>
  );
}

export function ControlTab() {
  const t = useUiMessages();
  const [processes, setProcesses] = useState<ProcessInfo[]>([]);
  const [selfMetrics, setSelfMetrics] = useState({ rss_mb: 0, user_cpu: 0, sys_cpu: 0 });
  const [selectedPid, setSelectedPid] = useState<number | null>(null);

  const fetchProcesses = useCallback(async () => {
    try {
      const res = await fetch("/api/processes");
      const data = await res.json();
      setProcesses(data.processes ?? []);
      setSelfMetrics({
        rss_mb: data.self_rss_mb ?? 0,
        user_cpu: data.self_user_cpu_s ?? 0,
        sys_cpu: data.self_sys_cpu_s ?? 0,
      });
    } catch { /* ignore */ }
  }, []);

  useEffect(() => {
    fetchProcesses();
    const interval = setInterval(fetchProcesses, 3000);
    return () => clearInterval(interval);
  }, [fetchProcesses]);

  const totalCpu = processes.reduce((s, p) => s + p.cpu, 0);
  const totalRam = processes.reduce((s, p) => s + p.rss_mb, 0);

  return (
    <ScrollArea className="h-full">
      <div className="p-8 max-w-4xl mx-auto">
        <h2 className="text-[15px] font-semibold mb-6" style={{ fontFamily: "var(--font-display)" }}>{t.control.panel}</h2>

        {/* 统计卡（渐变图标底） */}
        <div className="flex gap-4 mb-8 flex-wrap">
          <GradientStatCard label={t.control.totalCpu} value={totalCpu.toFixed(1)} unit="%" icon={<Cpu className="w-5 h-5" />} gradientIndex={0} />
          <GradientStatCard label={t.control.totalRam} value={totalRam.toFixed(0)} unit="MB" icon={<HardDrive className="w-5 h-5" />} gradientIndex={2} />
          <GradientStatCard label={t.control.processes} value={processes.length} icon={<Activity className="w-5 h-5" />} gradientIndex={1} />
          <GradientStatCard label={t.control.selfRam} value={selfMetrics.rss_mb.toFixed(0)} unit="MB" icon={<HardDrive className="w-5 h-5" />} gradientIndex={3} />
        </div>

        {/* 进程列表 */}
        <div className="mb-8">
          <div className="flex items-center justify-between mb-4">
            <h3 className="text-[13px] font-medium text-muted-foreground">{t.control.activeProcesses}</h3>
            <button onClick={fetchProcesses} className="text-[11px] text-primary/70 hover:text-primary transition-colors">{t.common.refresh}</button>
          </div>
          {processes.length === 0 ? (
            <p className="text-muted-foreground/50 text-[12px] text-center py-8">{t.control.noProcesses}</p>
          ) : (
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-3">
              {processes.map((p) => (
                <ProcessCard key={p.pid} proc={p} selected={selectedPid === p.pid} onSelect={() => setSelectedPid(selectedPid === p.pid ? null : p.pid)} />
              ))}
            </div>
          )}
        </div>

        {/* 日志 */}
        <LogViewer />
      </div>
    </ScrollArea>
  );
}

export default ControlTab;
