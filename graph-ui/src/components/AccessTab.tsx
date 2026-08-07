/* Access 管理 tab — department / access-key / project-binding management.
 *
 * Three cards:
 *   1. 连接设置  — admin key + department access key (stored in localStorage,
 *                  attached as x-admin-key / x-access-key headers)
 *   2. 部门与密钥 — create departments (plaintext key shown once), list keys,
 *                  reset / revoke
 *   3. 项目绑定   — bind knowledge-graph projects to departments
 */

import { useCallback, useEffect, useState } from "react";
import {
  bindProject,
  createDepartment,
  listDepartments,
  listKeys,
  listProjectBindings,
  resetKey,
  revokeKey,
  type AccessKeySummary,
  type Department,
  type ProjectBinding,
} from "../api/admin";
import { loadSettings, saveSettings, type ConsoleSettings } from "../api/auth";
import { callTool } from "../api/rpc";

/* ── SecretKeyModal: plaintext key shown exactly once ───────────────────── */

function SecretKeyModal({
  title,
  secret,
  warning,
  onClose,
}: {
  title: string;
  secret: string;
  warning?: string;
  onClose: () => void;
}) {
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4">
      <div className="w-full max-w-md rounded-xl border border-border bg-background p-5 shadow-2xl">
        <h3 className="text-sm font-semibold mb-1">{title}</h3>
        <p className="text-[11px] text-amber-400/90 mb-3">
          {warning ?? "请立即保存此密钥 — 只显示这一次（数据库仅保存其哈希）。"}
        </p>
        <div className="flex items-center gap-2 mb-4">
          <code className="flex-1 rounded-md bg-white/[0.04] border border-border/50 px-3 py-2 text-[12px] font-mono break-all">
            {secret}
          </code>
          <button
            onClick={() => navigator.clipboard?.writeText(secret)}
            className="px-3 py-2 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25"
          >
            复制
          </button>
        </div>
        <button
          onClick={onClose}
          className="w-full px-3 py-2 rounded-md bg-white/[0.06] hover:bg-white/[0.1] text-[12px]"
        >
          我已保存
        </button>
      </div>
    </div>
  );
}

/* ── key row ────────────────────────────────────────────────────────────── */

function KeyRow({
  deptId,
  keyInfo,
  onChanged,
  onError,
}: {
  deptId: number;
  keyInfo: AccessKeySummary;
  onChanged: (secret: string) => void;
  onError: (msg: string) => void;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="flex items-center gap-3 px-3 py-1.5 rounded-md bg-white/[0.02] border border-border/30">
      <code className="font-mono text-[11px] text-primary/90 flex-1">
        {keyInfo.key_prefix}
      </code>
      <span className="text-[10px] text-muted-foreground/60">
        {new Date(keyInfo.created_at).toLocaleString()}
      </span>
      <span
        className={`text-[10px] px-1.5 py-0.5 rounded ${
          keyInfo.revoked
            ? "bg-red-500/10 text-red-400"
            : "bg-emerald-500/10 text-emerald-400"
        }`}
      >
        {keyInfo.revoked ? "已吊销" : "有效"}
      </span>
      {!keyInfo.revoked && (
        <>
          <button
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                if (
                  !window.confirm(
                    "重置后旧密钥立即失效，新密钥只显示一次。确认重置？",
                  )
                )
                  return;
                const r = await resetKey(deptId);
                onChanged(r.access_key);
              } catch (e) {
                onError(String(e));
              } finally {
                setBusy(false);
              }
            }}
            className="text-[11px] px-2 py-0.5 rounded bg-amber-500/10 text-amber-400 hover:bg-amber-500/20"
          >
            重置
          </button>
          <button
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                if (!window.confirm("吊销后该密钥立即失效。确认吊销？")) return;
                await revokeKey(deptId, keyInfo.id);
                onChanged("");
              } catch (e) {
                onError(String(e));
              } finally {
                setBusy(false);
              }
            }}
            className="text-[11px] px-2 py-0.5 rounded bg-red-500/10 text-red-400 hover:bg-red-500/20"
          >
            吊销
          </button>
        </>
      )}
    </div>
  );
}

/* ── main tab ───────────────────────────────────────────────────────────── */

export function AccessTab() {
  const [settings, setSettings] = useState<ConsoleSettings>(loadSettings);
  const [departments, setDepartments] = useState<Department[]>([]);
  const [keysByDept, setKeysByDept] = useState<Record<number, AccessKeySummary[]>>({});
  const [bindings, setBindings] = useState<ProjectBinding[]>([]);
  const [projects, setProjects] = useState<string[]>([]);
  const [secret, setSecret] = useState<{ title: string; key: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const [depts, binds] = await Promise.all([
        listDepartments(),
        listProjectBindings(),
      ]);
      setDepartments(depts);
      setBindings(binds);
      const keyMap: Record<number, AccessKeySummary[]> = {};
      for (const d of depts) {
        keyMap[d.id] = await listKeys(d.id);
      }
      setKeysByDept(keyMap);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  /* Load data when the admin key is present. */
  useEffect(() => {
    if (loadSettings().adminKey) void refresh();
  }, [refresh]);

  const loadProjects = useCallback(async () => {
    try {
      const r = await callTool<{ projects: { name: string }[] }>("list_projects");
      setProjects((r.projects ?? []).map((p) => p.name));
    } catch {
      /* list_projects may be empty or restricted — keep current list */
    }
  }, []);

  const handleCreate = async () => {
    const name = (document.getElementById("dept-name") as HTMLInputElement)?.value.trim();
    const desc = (document.getElementById("dept-desc") as HTMLInputElement)?.value.trim() ?? "";
    if (!name) return;
    setBusy(true);
    setError(null);
    try {
      const r = await createDepartment(name, desc);
      setSecret({ title: `部门「${name}」的 access_key`, key: r.access_key });
      await refresh();
      (document.getElementById("dept-name") as HTMLInputElement).value = "";
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleBind = async () => {
    const project = (document.getElementById("bind-project") as HTMLSelectElement)?.value;
    const deptId = Number((document.getElementById("bind-dept") as HTMLSelectElement)?.value);
    if (!project || !deptId) return;
    setBusy(true);
    setError(null);
    try {
      await bindProject(project, deptId);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="h-full overflow-y-auto p-5 space-y-5">
      {secret && (
        <SecretKeyModal
          title={secret.title}
          secret={secret.key}
          onClose={() => setSecret(null)}
        />
      )}
      {error && (
        <div className="rounded-md border border-red-500/30 bg-red-500/10 px-3 py-2 text-[12px] text-red-400">
          {error}
          <button className="ml-2 text-red-300/60 hover:text-red-300" onClick={() => setError(null)}>
            ×
          </button>
        </div>
      )}

      {/* 1. Connection settings */}
      <section className="rounded-xl border border-border bg-white/[0.02] p-4">
        <h2 className="text-[13px] font-semibold mb-3">连接设置</h2>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-3 mb-3">
          <label className="text-[11px] text-muted-foreground">
            管理密钥（CBM_ADMIN_API_KEY）
            <input
              type="password"
              defaultValue={settings.adminKey}
              onChange={(e) => setSettings({ ...settings, adminKey: e.target.value })}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="用于部门/密钥管理"
            />
          </label>
          <label className="text-[11px] text-muted-foreground">
            部门 ID（可选）
            <input
              defaultValue={settings.departmentId}
              onChange={(e) => setSettings({ ...settings, departmentId: e.target.value })}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="如 1"
            />
          </label>
          <label className="text-[11px] text-muted-foreground">
            部门 access_key（cbm_…）
            <input
              type="password"
              defaultValue={settings.accessKey}
              onChange={(e) => setSettings({ ...settings, accessKey: e.target.value })}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="数据调用自动携带"
            />
          </label>
        </div>
        <button
          onClick={() => {
            saveSettings(settings);
            void refresh();
          }}
          className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25"
        >
          保存设置
        </button>
      </section>

      {/* 2. Departments & keys */}
      <section className="rounded-xl border border-border bg-white/[0.02] p-4">
        <div className="flex items-center justify-between mb-3">
          <h2 className="text-[13px] font-semibold">部门与密钥</h2>
          <button
            onClick={() => void refresh()}
            className="text-[11px] text-muted-foreground hover:text-foreground"
          >
            刷新
          </button>
        </div>
        <div className="flex items-end gap-2 mb-4">
          <label className="text-[11px] text-muted-foreground flex-1">
            部门名称
            <input
              id="dept-name"
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="如 平台研发部"
            />
          </label>
          <label className="text-[11px] text-muted-foreground flex-1">
            描述（可选）
            <input
              id="dept-desc"
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
            />
          </label>
          <button
            onClick={() => void handleCreate()}
            disabled={busy}
            className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
          >
            创建部门（签发密钥）
          </button>
        </div>
        {departments.length === 0 ? (
          <p className="text-[12px] text-muted-foreground/60">
            暂无部门。设置管理密钥后创建第一个部门即可获得首把 access_key。
          </p>
        ) : (
          <div className="space-y-2">
            {departments.map((d) => (
              <div key={d.id} className="rounded-lg border border-border/40 p-3">
                <div className="flex items-center gap-3 mb-2">
                  <span className="text-[12px] font-medium">
                    {d.name}
                    <span className="ml-2 text-[10px] text-muted-foreground/50">
                      #{d.id}
                    </span>
                  </span>
                  <span className="text-[10px] text-muted-foreground/60 flex-1 truncate">
                    {d.description}
                  </span>
                  <span className="text-[10px] text-muted-foreground/60">
                    {d.key_count} 把密钥
                  </span>
                </div>
                <div className="space-y-1.5">
                  {(keysByDept[d.id] ?? []).map((k) => (
                    <KeyRow
                      key={k.id}
                      deptId={d.id}
                      keyInfo={k}
                      onChanged={(s) => {
                        if (s) setSecret({ title: `部门「${d.name}」的新 access_key`, key: s });
                        void refresh();
                      }}
                      onError={setError}
                    />
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* 3. Project bindings */}
      <section className="rounded-xl border border-border bg-white/[0.02] p-4">
        <h2 className="text-[13px] font-semibold mb-3">项目 → 部门绑定</h2>
        <div className="flex items-end gap-2 mb-3">
          <label className="text-[11px] text-muted-foreground flex-1">
            项目
            <select
              id="bind-project"
              onFocus={() => void loadProjects()}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
            >
              <option value="">选择项目…</option>
              {projects.map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </select>
          </label>
          <label className="text-[11px] text-muted-foreground flex-1">
            部门
            <select
              id="bind-dept"
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
            >
              <option value="">选择部门…</option>
              {departments.map((d) => (
                <option key={d.id} value={d.id}>
                  {d.name}
                </option>
              ))}
            </select>
          </label>
          <button
            onClick={() => void handleBind()}
            disabled={busy}
            className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
          >
            绑定
          </button>
        </div>
        {bindings.length === 0 ? (
          <p className="text-[12px] text-muted-foreground/60">
            暂无绑定。绑定后，项目只对所属部门的 access_key 可见。
          </p>
        ) : (
          <div className="space-y-1">
            {bindings.map((b) => {
              const dept = departments.find((d) => d.id === b.department_id);
              return (
                <div
                  key={b.project}
                  className="flex items-center gap-3 px-3 py-1.5 rounded-md bg-white/[0.02] border border-border/30"
                >
                  <code className="font-mono text-[11px] flex-1">{b.project}</code>
                  <span className="text-[10px] px-1.5 py-0.5 rounded bg-primary/10 text-primary">
                    {dept?.name ?? `部门#${b.department_id}`}
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
