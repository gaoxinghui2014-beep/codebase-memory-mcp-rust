/* P1 通用组件（F2.5）—— 对齐 testhub 设计语言的可复用视觉构件。 */
import type { ReactNode } from "react";

/* ── GradientStatCard: 渐变图标底的统计卡 ────────────────────────────────── */

const GRADIENTS = [
  "linear-gradient(135deg, var(--color-primary), var(--color-primary-strong))",
  "linear-gradient(135deg, #11998e, #38ef7d)",
  "linear-gradient(135deg, #f093fb, #f5576c)",
  "linear-gradient(135deg, #fa709a, #fee140)",
];

export function GradientStatCard({
  label,
  value,
  unit,
  icon,
  gradientIndex = 0,
}: {
  label: string;
  value: string | number;
  unit?: string;
  icon: ReactNode;
  gradientIndex?: number;
}) {
  return (
    <div className="flex-1 rounded-xl border border-border/40 bg-card p-5 flex items-center gap-4">
      <div
        className="w-12 h-12 rounded-xl flex items-center justify-center text-white shrink-0"
        style={{ background: GRADIENTS[gradientIndex % GRADIENTS.length] }}
      >
        {icon}
      </div>
      <div className="min-w-0">
        <p className="text-[10px] uppercase tracking-widest text-muted-foreground mb-1">{label}</p>
        <p className="text-[24px] font-semibold tabular-nums leading-none">
          {value}
          {unit && <span className="text-[12px] text-muted-foreground ml-1">{unit}</span>}
        </p>
      </div>
    </div>
  );
}

/* ── StatusPill: 状态药丸（圆点 + 文案）─────────────────────────────────── */

type PillTone = "success" | "warning" | "danger" | "info" | "muted";

const PILL_TONES: Record<PillTone, { bg: string; fg: string; dot: string }> = {
  success: { bg: "var(--color-success-soft)", fg: "var(--color-success)", dot: "var(--color-success)" },
  warning: { bg: "var(--color-warning-soft)", fg: "var(--color-warning)", dot: "var(--color-warning)" },
  danger: { bg: "var(--color-danger-soft)", fg: "var(--color-danger)", dot: "var(--color-danger)" },
  info: { bg: "var(--color-info-soft)", fg: "var(--color-info)", dot: "var(--color-info)" },
  muted: { bg: "var(--color-surface-muted)", fg: "var(--color-text-muted)", dot: "var(--color-text-muted)" },
};

export function StatusPill({
  tone = "muted",
  children,
  dot = true,
}: {
  tone?: PillTone;
  children: ReactNode;
  dot?: boolean;
}) {
  const c = PILL_TONES[tone];
  return (
    <span
      className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[11px] font-medium"
      style={{ background: c.bg, color: c.fg }}
    >
      {dot && <span className="w-1.5 h-1.5 rounded-full" style={{ background: c.dot }} />}
      {children}
    </span>
  );
}

/* ── Empty: 空状态（图标 + 标题 + 说明 + 引导）───────────────────────────── */

export function Empty({
  icon,
  title,
  description,
  action,
}: {
  icon?: ReactNode;
  title: string;
  description?: string;
  action?: ReactNode;
}) {
  return (
    <div className="text-center py-16">
      {icon && (
        <div className="w-16 h-16 rounded-2xl bg-surface-muted mx-auto mb-4 flex items-center justify-center text-muted-foreground">
          {icon}
        </div>
      )}
      <p className="text-[13px] text-foreground/60 mb-1">{title}</p>
      {description && <p className="text-[12px] text-muted-foreground mb-4 max-w-sm mx-auto">{description}</p>}
      {action}
    </div>
  );
}

/* ── CardRail: 左强调轨卡片（testhub .th-card 风格）──────────────────────── */

export function CardRail({
  active,
  children,
  className = "",
}: {
  active?: boolean;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={`relative rounded-xl border bg-card p-4 transition-all hover:shadow-sm ${className}`}
      style={{
        borderColor: active ? "var(--color-primary)" : "var(--color-border)",
      }}
    >
      <span
        className="absolute left-0 top-3 bottom-3 w-[3px] rounded-r-full"
        style={{ background: active ? "var(--color-primary)" : "transparent" }}
      />
      {children}
    </div>
  );
}
