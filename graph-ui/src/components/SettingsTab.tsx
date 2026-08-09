/* SettingsTab (F1.5) — 主题 / 语言 / 色彩主题 + 管理员 API key。
 * F4.1：新增"开发者"区（OpenAPI 契约 / SDK / 错误码）。
 */
import { useUiSettings, type ColorTheme, type ThemeMode } from "../stores/ui-settings";
import { loadSettings, saveSettings } from "../api/auth";
import { useState } from "react";
import { BookOpen, Copy, ExternalLink } from "lucide-react";

const COLOR_SWATCHES: { id: ColorTheme; label: string; color: string }[] = [
  { id: "emerald", label: "翡翠", color: "#10b981" },
  { id: "indigo", label: "靛蓝", color: "#5b5bd6" },
];

const SCOPE_TABLE = [
  { scope: "graph:read", desc: "项目列表 / 索引状态 / 图布局" },
  { scope: "graph:search", desc: "search / search_code / get_code_snippet / trace_path" },
  { scope: "graph:query", desc: "Cypher 查询（query_graph）" },
];

const ERROR_TABLE = [
  { code: "401", desc: "缺失 / 无效 app key" },
  { code: "403", desc: "scope 不足 / 项目越界" },
  { code: "429", desc: "限流（默认 60 req/min）" },
];

const PYTHON_EXAMPLE = `from cbm_client import CbmClient
c = CbmClient("http://localhost:9749", "cbm_app_…")
print(c.list_projects())
print(c.search("my-graph", query="login handler"))`;

function CodeBlock({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="relative rounded-lg bg-black/40 border border-border/50 p-3 pr-10">
      <pre className="font-mono text-[11px] leading-relaxed text-foreground/80 overflow-x-auto whitespace-pre">{code}</pre>
      <button
        onClick={() => {
          navigator.clipboard?.writeText(code);
          setCopied(true);
          setTimeout(() => setCopied(false), 1200);
        }}
        className="absolute top-2 right-2 p-1.5 rounded-md bg-surface-muted text-muted-foreground hover:text-foreground transition-colors"
        title="复制"
      >
        {copied ? "✓" : <Copy className="w-3.5 h-3.5" />}
      </button>
    </div>
  );
}

function DevSection() {
  return (
    <section className="rounded-xl border border-border/60 bg-card p-5 space-y-4">
      <div className="flex items-center justify-between">
        <h3 className="text-[13px] font-medium flex items-center gap-2">
          <BookOpen className="w-4 h-4 text-primary" /> 开发者 · 开放平台（/api/v1）
        </h3>
        <a
          href="/apidocs"
          target="_blank"
          rel="noreferrer"
          className="flex items-center gap-1.5 px-3 h-8 rounded-lg bg-primary/15 text-primary text-[12px] font-medium hover:bg-primary/25 transition-colors"
        >
          交互式 API 文档 <ExternalLink className="w-3.5 h-3.5" />
        </a>
      </div>

      <div>
        <p className="text-[12px] text-muted-foreground mb-2">
          OpenAPI 3.0 契约：<code className="font-mono text-[11px] text-primary">GET /api/v1/openapi.yaml</code>
          （也可从 <code className="font-mono text-[11px] text-primary">/apidocs</code> 浏览）。
          外部应用先经管理员注册（<code className="font-mono text-[11px]">POST /api/admin/apps</code>），
          凭 <code className="font-mono text-[11px]">cbm_app_…</code> 密钥调用。
        </p>
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <div className="space-y-1.5">
          <h4 className="text-[11px] uppercase tracking-widest text-muted-foreground">Scope（能力范围）</h4>
          {SCOPE_TABLE.map((r) => (
            <div key={r.scope} className="flex items-center gap-2 text-[12px]">
              <code className="font-mono text-[11px] text-primary w-28 shrink-0">{r.scope}</code>
              <span className="text-muted-foreground">{r.desc}</span>
            </div>
          ))}
        </div>
        <div className="space-y-1.5">
          <h4 className="text-[11px] uppercase tracking-widest text-muted-foreground">错误码</h4>
          {ERROR_TABLE.map((r) => (
            <div key={r.code} className="flex items-center gap-2 text-[12px]">
              <code className="font-mono text-[11px] text-[var(--color-warning)] w-10 shrink-0">{r.code}</code>
              <span className="text-muted-foreground">{r.desc}</span>
            </div>
          ))}
          <p className="text-[10px] text-muted-foreground/70 pt-1">完整文档见 docs/开发者指南.md</p>
        </div>
      </div>

      <div>
        <h4 className="text-[11px] uppercase tracking-widest text-muted-foreground mb-2">Python SDK 快速开始</h4>
        <CodeBlock code={PYTHON_EXAMPLE} />
      </div>
    </section>
  );
}

export function SettingsTab() {
  const { theme, setTheme, colorTheme, setColorTheme, language, setLanguage } = useUiSettings();
  const [adminKey, setAdminKey] = useState(loadSettings().adminKey);

  return (
    <div className="h-full overflow-y-auto p-8 max-w-3xl mx-auto space-y-6">
      <h2 className="text-[15px] font-semibold" style={{ fontFamily: "var(--font-display)" }}>设置</h2>

      {/* 外观 */}
      <section className="rounded-xl border border-border/60 bg-card p-5 space-y-4">
        <h3 className="text-[13px] font-medium">外观</h3>
        <div className="flex items-center gap-2">
          <span className="text-[12px] text-muted-foreground w-20">明暗主题</span>
          {(["dark", "light"] as ThemeMode[]).map((m) => (
            <button
              key={m}
              onClick={() => setTheme(m)}
              className={`px-3 h-8 rounded-lg text-[12px] transition-all ${
                theme === m ? "bg-primary/15 text-primary font-medium" : "bg-white/[0.04] text-muted-foreground hover:text-foreground"
              }`}
            >
              {m === "dark" ? "深色" : "浅色"}
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <span className="text-[12px] text-muted-foreground w-20">色彩主题</span>
          {COLOR_SWATCHES.map((c) => (
            <button
              key={c.id}
              onClick={() => setColorTheme(c.id)}
              className={`flex items-center gap-1.5 px-3 h-8 rounded-lg text-[12px] transition-all border ${
                colorTheme === c.id ? "border-primary/40 bg-primary/10 text-foreground" : "border-border/40 text-muted-foreground hover:text-foreground"
              }`}
            >
              <span className="w-3 h-3 rounded-full" style={{ background: c.color }} />
              {c.label}
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <span className="text-[12px] text-muted-foreground w-20">语言</span>
          {(["zh", "en"] as const).map((l) => (
            <button
              key={l}
              onClick={() => setLanguage(l)}
              className={`px-3 h-8 rounded-lg text-[12px] transition-all ${
                language === l ? "bg-primary/15 text-primary font-medium" : "bg-white/[0.04] text-muted-foreground hover:text-foreground"
              }`}
            >
              {l === "zh" ? "中文" : "English"}
            </button>
          ))}
        </div>
      </section>

      {/* 连接 */}
      <section className="rounded-xl border border-border/60 bg-card p-5 space-y-3">
        <h3 className="text-[13px] font-medium">连接</h3>
        <label className="block text-[12px] text-muted-foreground">
          管理员 API Key（CBM_ADMIN_API_KEY）
          <input
            type="password"
            value={adminKey}
            onChange={(e) => {
              setAdminKey(e.target.value);
              saveSettings({ ...loadSettings(), adminKey: e.target.value });
            }}
            className="mt-1 w-full rounded-lg bg-input border border-border/60 px-3 py-2 text-[12px] font-mono"
            placeholder="用于部门/用户/角色/应用管理"
          />
        </label>
      </section>

      {/* 开发者（F4.1） */}
      <DevSection />

      <p className="text-[10px] text-foreground/30">
        偏好保存在浏览器本地（localStorage）。主题切换实时生效；切换明暗不会丢失数据。
      </p>
    </div>
  );
}

export default SettingsTab;
