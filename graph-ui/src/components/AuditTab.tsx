/* AuditTab (V1.3) — 审计日志检索：管理员全局视图 + 主管/个人视图切换。
 * 字段映射到 audit_logs 行：actor_type/action/target_type/ip/created_at/detail。
 */

import { useEffect, useState } from "react";
import { ScrollText } from "lucide-react";
import { ScrollArea } from "@/components/ui/scroll-area";
import { adminAudit, myAudit, orgAudit, type AuditFilter, type AuditLogInfo } from "../api/audit";
import { loadSettings } from "../api/auth";
import { Empty, StatusPill } from "./ui/feedback";

const ACTION_LABELS: Record<string, string> = {
  login_ok: "登录成功",
  login_fail: "登录失败",
  register: "注册",
  key_create: "创建密钥",
  key_reset: "重置密钥",
  key_revoke: "吊销密钥",
  grant_add: "新增授权",
  workspace_create: "创建工作空间",
  workspace_delete: "删除工作空间",
  workspace_members_add: "拉入成员",
  workspace_member_remove: "移除成员",
  invitation_create: "生成邀请码",
  user_approve: "审批通过",
  user_reject: "拒绝注册",
  user_disable: "禁用用户",
  user_enable: "启用用户",
  department_set_managers: "指派主管",
  audit_search: "检索审计",
};

function actionLabel(a: string): string {
  return ACTION_LABELS[a] ?? a;
}

function actionTone(a: string): "success" | "warning" | "danger" | "info" | "muted" {
  if (a.startsWith("login_fail") || a === "key_revoke" || a === "user_disable" || a === "user_reject" || a === "app_revoke") {
    return "danger";
  }
  if (a === "key_reset" || a === "workspace_delete" || a === "workspace_member_remove") {
    return "warning";
  }
  if (a === "login_ok" || a === "key_create" || a === "register" || a === "user_approve" || a === "user_enable" || a === "app_create") {
    return "success";
  }
  if (a === "grant_add" || a === "workspace_create" || a === "workspace_members_add" || a === "invitation_create" || a === "department_set_managers") {
    return "info";
  }
  return "muted";
}

function Row({ a }: { a: AuditLogInfo }) {
  const t = useUi();
  return (
    <div className="relative px-4 py-2 border-b border-border/20 hover:bg-surface-muted/50 pl-5">
      {/* 左强调轨（按动作色调色） */}
      <span
        className="absolute left-0 top-3 bottom-3 w-[3px] rounded-r-full"
        style={{
          background:
            actionTone(a.action) === "danger"
              ? "var(--color-danger)"
              : actionTone(a.action) === "warning"
                ? "var(--color-warning)"
                : actionTone(a.action) === "success"
                  ? "var(--color-success)"
                  : actionTone(a.action) === "info"
                    ? "var(--color-info)"
                    : "var(--color-border)",
        }}
      />
      <div className="flex items-center gap-2 mb-0.5">
        <StatusPill tone={actionTone(a.action)}>{actionLabel(a.action)}</StatusPill>
        <span className="text-[10px] px-1.5 py-0.5 rounded bg-surface-muted text-muted-foreground font-mono">
          {a.target_type}#{a.target_id}
        </span>
        <span className="text-[10px] text-muted-foreground ml-auto font-mono">
          {new Date(a.created_at).toLocaleString()}
        </span>
      </div>
      <div className="flex items-center gap-3 text-[10px] text-muted-foreground font-mono">
        <span>
          {t.audit.actor}: {a.actor_type}#{a.actor_id}
        </span>
        {a.ip && <span>IP: {a.ip}</span>}
      </div>
      {a.detail && (
        <div className="mt-1 text-[10px] text-muted-foreground font-mono break-all">{a.detail}</div>
      )}
    </div>
  );
}

// Reuse the shared UI message hook (declared in lib/i18n).
import { useUiMessages as useUi } from "../lib/i18n";

function FilterPicker({ value, onChange }: { value: AuditFilter; onChange: (f: AuditFilter) => void }) {
  const actions = [
    "", "login_ok", "login_fail", "register", "key_create", "key_reset", "key_revoke",
    "grant_add", "workspace_create", "workspace_members_add", "invitation_create",
    "user_approve", "user_disable",
  ];
  return (
    <div className="flex items-center gap-2 flex-wrap">
      <select
        value={value.action ?? ""}
        onChange={(e) => onChange({ ...value, action: e.target.value || undefined })}
        className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
      >
        {actions.map((a) => (
          <option key={a} value={a}>
            {a ? actionLabel(a) : "全部动作"}
          </option>
        ))}
      </select>
      <select
        value={value.actor_type ?? ""}
        onChange={(e) => onChange({ ...value, actor_type: e.target.value || undefined })}
        className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
      >
        <option value="">全部主体</option>
        <option value="user">用户</option>
        <option value="admin">管理员</option>
        <option value="system">系统</option>
      </select>
      <select
        value={value.target_type ?? ""}
        onChange={(e) => onChange({ ...value, target_type: e.target.value || undefined })}
        className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
      >
        <option value="">全部对象</option>
        <option value="user">用户</option>
        <option value="key">密钥</option>
        <option value="workspace">工作空间</option>
        <option value="invitation">邀请码</option>
        <option value="department">部门</option>
        <option value="session">会话</option>
      </select>
    </div>
  );
}

export function AuditTab() {
  const t = useUi();
  const hasAdminKey = Boolean(loadSettings().adminKey);
  const [scope, setScope] = useState<"admin" | "org" | "my">(hasAdminKey ? "admin" : "my");
  const [filter, setFilter] = useState<AuditFilter>({});
  const [rows, setRows] = useState<AuditLogInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const refresh = async () => {
    setLoading(true);
    setError(null);
    try {
      let r: AuditLogInfo[];
      if (scope === "admin") r = await adminAudit({ ...filter, limit: 500 });
      else if (scope === "org") r = await orgAudit();
      else r = await myAudit();
      setRows(r);
    } catch (e) {
      setError(String(e));
      setRows([]);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scope]);

  const scopeOk = scope !== "admin" || hasAdminKey;

  return (
    <ScrollArea className="h-full">
      <div className="p-8 max-w-5xl mx-auto">
        <div className="flex items-center justify-between mb-4">
          <h2 className="text-[15px] font-semibold" style={{ fontFamily: "var(--font-display)" }}>{t.audit.title}</h2>
          <button
            onClick={() => void refresh()}
            className="px-2.5 py-1 rounded-md bg-white/[0.04] text-[12px] text-muted-foreground hover:text-foreground"
          >
            {t.common.refresh}
          </button>
        </div>

        <div className="flex items-center gap-1 mb-3">
          {hasAdminKey && (
            <button
              onClick={() => setScope("admin")}
              className={`px-3 py-1 rounded-md text-[12px] transition-all ${
                scope === "admin" ? "bg-primary/15 text-primary" : "bg-white/[0.03] text-muted-foreground"
              }`}
            >
              全局视图（管理员）
            </button>
          )}
          <button
            onClick={() => setScope("org")}
            className={`px-3 py-1 rounded-md text-[12px] transition-all ${
              scope === "org" ? "bg-primary/15 text-primary" : "bg-white/[0.03] text-muted-foreground"
            }`}
          >
            主管部门
          </button>
          <button
            onClick={() => setScope("my")}
            className={`px-3 py-1 rounded-md text-[12px] transition-all ${
              scope === "my" ? "bg-primary/15 text-primary" : "bg-white/[0.03] text-muted-foreground"
            }`}
          >
            我的操作
          </button>
        </div>

        {scope === "admin" && scopeOk && <FilterPicker value={filter} onChange={setFilter} />}

        {error && <div className="rounded-lg border border-[var(--color-danger)]/30 bg-[var(--color-danger-soft)] px-3 py-2 text-[12px] text-[var(--color-danger)] mb-3">{error}</div>}

        {!scopeOk ? (
          <Empty icon={<ScrollText className="w-7 h-7" />} title="需要管理员密钥才能查看全局审计" />
        ) : rows.length === 0 ? (
          <Empty icon={<ScrollText className="w-7 h-7" />} title={loading ? "加载中…" : "暂无审计记录"} />
        ) : (
          <div className="rounded-xl border border-border/40 overflow-hidden bg-card">
            {rows.map((r) => (
              <Row key={r.id} a={r} />
            ))}
          </div>
        )}

        <p className="mt-4 text-[10px] text-foreground/25">
          审计记录保留期为 180 天；管理员可通过 <code className="font-mono">/api/admin/audit</code> 检索全部事件，
          监控指标见 <code className="font-mono">/metrics</code>。
        </p>
      </div>
    </ScrollArea>
  );
}
