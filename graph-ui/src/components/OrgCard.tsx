/* 组织管理卡片（V1.1）— 部门主管（部门主管）创建/管理部门工作空间：
 *   - 在归属部门下创建工作空间
 *   - 将本部门用户拉入工作空间（跨部门在服务端强校验）
 *   - 查看/移除成员、删除工作空间
 * 普通成员在此看到自己加入的工作空间（只读）。
 */

import { useCallback, useEffect, useState } from "react";
import type { UserInfo } from "../api/account";
import {
  addWorkspaceMembers,
  createWorkspace,
  deleteWorkspace,
  departmentUsers,
  orgCreateInvitation,
  orgListInvitations,
  orgMe,
  removeWorkspaceMember,
  workspaceMembers,
  type DeptSummary,
  type InvitationInfo,
  type WorkspaceInfo,
} from "../api/org";
import { StatusPill } from "./ui/feedback";

export function OrgCard({ onError }: { onError: (m: string) => void }) {
  const [managed, setManaged] = useState<DeptSummary[]>([]);
  const [workspaces, setWorkspaces] = useState<WorkspaceInfo[]>([]);
  const [busy, setBusy] = useState(false);
  // 创建工作空间表单
  const [deptId, setDeptId] = useState("");
  const [wsName, setWsName] = useState("");
  const [wsDesc, setWsDesc] = useState("");
  // 展开的工作空间 + 成员
  const [openWs, setOpenWs] = useState<number | null>(null);
  const [members, setMembers] = useState<Record<number, UserInfo[]>>({});
  const [deptUsers, setDeptUsers] = useState<UserInfo[]>([]);
  const [invitePick, setInvitePick] = useState<Set<number>>(new Set());
  // 邀请码（V1.2，仅主管）
  const [invitations, setInvitations] = useState<InvitationInfo[]>([]);
  const [invDept, setInvDept] = useState("");
  const [invDays, setInvDays] = useState("");
  const [newCode, setNewCode] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const me = await orgMe();
      setManaged(me.managed_departments);
      setWorkspaces(me.workspaces);
      if (me.managed_departments.length > 0) {
        setInvitations(await orgListInvitations());
      }
    } catch (e) {
      onError(String(e));
    }
  }, [onError]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const reloadMembers = async (ws: WorkspaceInfo) => {
    try {
      const ms = await workspaceMembers(ws.id);
      setMembers((m) => ({ ...m, [ws.id]: ms }));
      const dept = await departmentUsers(ws.department_id);
      setDeptUsers(dept);
    } catch (e) {
      onError(String(e));
    }
  };

  const toggleOpen = (ws: WorkspaceInfo) => {
    if (openWs === ws.id) {
      setOpenWs(null);
      return;
    }
    setOpenWs(ws.id);
    void reloadMembers(ws);
  };

  const doCreate = async () => {
    if (!deptId || !wsName.trim()) return;
    setBusy(true);
    try {
      await createWorkspace(Number(deptId), wsName.trim(), wsDesc);
      setWsName("");
      setWsDesc("");
      await refresh();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const doInvite = async (ws: WorkspaceInfo) => {
    if (invitePick.size === 0) return;
    setBusy(true);
    try {
      await addWorkspaceMembers(ws.id, [...invitePick]);
      setInvitePick(new Set());
      await reloadMembers(ws);
      await refresh();
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const doRemove = async (ws: WorkspaceInfo, userId: number) => {
    try {
      await removeWorkspaceMember(ws.id, userId);
      await reloadMembers(ws);
      await refresh();
    } catch (e) {
      onError(String(e));
    }
  };

  const doDelete = async (ws: WorkspaceInfo) => {
    if (!confirm(`删除工作空间「${ws.name}」？其成员关系将一并删除。`)) return;
    try {
      await deleteWorkspace(ws.id);
      setOpenWs(null);
      await refresh();
    } catch (e) {
      onError(String(e));
    }
  };

  const doInviteCode = async () => {
    if (!invDept) return;
    try {
      const inv = await orgCreateInvitation(Number(invDept), invDays ? Number(invDays) : undefined);
      setNewCode(inv.code);
      setInvDays("");
      setInvitations(await orgListInvitations());
    } catch (e) {
      onError(String(e));
    }
  };

  const isManager = managed.length > 0;

  return (
    <section className="rounded-xl border border-border/60 bg-card p-4 space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="text-[13px] font-semibold" style={{ fontFamily: "var(--font-display)" }}>组织管理 · 部门工作空间</h2>
        <button
          onClick={() => void refresh()}
          className="px-2.5 py-1 rounded-md bg-white/[0.04] text-[12px] text-muted-foreground hover:text-foreground"
        >
          刷新
        </button>
      </div>

      {!isManager && (
        <p className="text-[12px] text-muted-foreground/60">
          你是普通成员 — 这里显示你加入的工作空间；只有部门主管可以创建/管理它们。
        </p>
      )}

      {/* 主管：创建工作空间 */}
      {isManager && (
        <div className="flex items-end gap-1.5 flex-wrap">
          <select
            value={deptId}
            onChange={(e) => setDeptId(e.target.value)}
            className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
          >
            <option value="">管理部门…</option>
            {managed.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
          </select>
          <input
            placeholder="工作空间名称（如：平台组）"
            value={wsName}
            onChange={(e) => setWsName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && void doCreate()}
            className="flex-1 min-w-[180px] rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
          />
          <input
            placeholder="描述（可选）"
            value={wsDesc}
            onChange={(e) => setWsDesc(e.target.value)}
            className="flex-1 min-w-[140px] rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
          />
          <button
            onClick={() => void doCreate()}
            disabled={busy || !deptId || !wsName.trim()}
            className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
          >
            创建工作空间
          </button>
        </div>
      )}

      {/* 工作空间列表 */}
      {workspaces.length === 0 ? (
        <p className="text-[12px] text-muted-foreground/60">
          {isManager
            ? "还没有工作空间。选择你的部门并创建第一个工作空间，然后把本部门成员拉进来。"
            : "你尚未加入任何工作空间。"}
        </p>
      ) : (
        <div className="space-y-2">
          {workspaces.map((ws) => {
            const open = openWs === ws.id;
            const wsMembers = members[ws.id] ?? [];
            const pickable = deptUsers.filter((u) => !wsMembers.some((m) => m.id === u.id));
            return (
              <div key={ws.id} className="relative rounded-xl border border-border/40 bg-surface p-3 transition-all hover:border-primary/40 pl-5">
                {/* 左强调轨 */}
                <span className="absolute left-0 top-3 bottom-3 w-[3px] rounded-r-full" style={{ background: "var(--color-primary)" }} />
                <div className="flex items-center gap-2">
                  <button
                    onClick={() => toggleOpen(ws)}
                    className="flex-1 text-left flex items-center gap-2 min-w-0"
                  >
                    <span className={`text-[11px] transition-transform ${open ? "rotate-90" : ""}`}>▶</span>
                    <span className="text-[12px] font-medium truncate">{ws.name}</span>
                    <span className="text-[10px] text-muted-foreground shrink-0">#{ws.id}</span>
                    <StatusPill tone="info" dot={false}>{ws.member_count} 名成员</StatusPill>
                    {ws.description && (
                      <span className="text-[11px] text-muted-foreground truncate">{ws.description}</span>
                    )}
                  </button>
                  {isManager && (
                    <button
                      onClick={() => void doDelete(ws)}
                      className="text-[11px] px-2 py-0.5 rounded-lg bg-[var(--color-danger-soft)] text-[var(--color-danger)] hover:opacity-80 shrink-0"
                    >
                      删除
                    </button>
                  )}
                </div>

                {open && (
                  <div className="mt-2 pl-5 space-y-2">
                    {/* 成员列表 */}
                    <div className="flex flex-wrap gap-1.5">
                      {wsMembers.length === 0 && (
                        <span className="text-[11px] text-muted-foreground/60">暂无成员</span>
                      )}
                      {wsMembers.map((m) => (
                        <span
                          key={m.id}
                          className="flex items-center gap-1.5 px-2 py-0.5 rounded-md bg-white/[0.04] border border-border/40 text-[11px]"
                        >
                          {m.username}
                          {m.display_name && <span className="text-foreground/30">({m.display_name})</span>}
                          {isManager && (
                            <button
                              onClick={() => void doRemove(ws, m.id)}
                              className="text-[var(--color-danger)]/70 hover:text-[var(--color-danger)] ml-0.5"
                              title="移出工作空间"
                            >
                              ×
                            </button>
                          )}
                        </span>
                      ))}
                    </div>

                    {/* 主管：拉入本部门成员 */}
                    {isManager && (
                      <div className="space-y-1.5">
                        <div className="flex items-center gap-1.5 flex-wrap">
                          {pickable.length === 0 ? (
                            <span className="text-[11px] text-muted-foreground/50">
                              本部门没有可加入的用户（成员须同属该部门）
                            </span>
                          ) : (
                            pickable.map((u) => (
                              <label key={u.id} className="flex items-center gap-1 text-[11px] cursor-pointer">
                                <input
                                  type="checkbox"
                                  checked={invitePick.has(u.id)}
                                  onChange={(e) => {
                                    const next = new Set(invitePick);
                                    if (e.target.checked) next.add(u.id);
                                    else next.delete(u.id);
                                    setInvitePick(next);
                                  }}
                                />
                                {u.username}
                                {u.department_id === ws.department_id && (
                                  <span className="text-[9px] text-primary/60">本部门</span>
                                )}
                              </label>
                            ))
                          )}
                          {pickable.length > 0 && (
                            <button
                              onClick={() => void doInvite(ws)}
                              disabled={busy || invitePick.size === 0}
                              className="px-2 py-0.5 rounded bg-primary/15 text-primary text-[11px] hover:bg-primary/25 disabled:opacity-40"
                            >
                              加入工作空间
                            </button>
                          )}
                        </div>
                        <p className="text-[10px] text-foreground/30">
                          仅可拉入与工作空间同部门的用户 — 跨部门拉人由服务端拒绝。
                        </p>
                      </div>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      {/* 主管：部门邀请码（V1.2） */}
      {isManager && (
        <div className="rounded-lg border border-border/30 bg-surface px-3 py-2 space-y-2">
          <h3 className="text-[11px] uppercase tracking-widest text-muted-foreground">
            部门邀请码（注册即激活并归属本部门）
          </h3>
          <div className="flex items-end gap-1.5 flex-wrap">
            <select
              value={invDept}
              onChange={(e) => setInvDept(e.target.value)}
              className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
            >
              <option value="">管理部门…</option>
              {managed.map((d) => (
                <option key={d.id} value={d.id}>
                  {d.name}
                </option>
              ))}
            </select>
            <input
              type="number"
              min={1}
              placeholder="有效期（天，可空）"
              value={invDays}
              onChange={(e) => setInvDays(e.target.value)}
              className="w-32 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
            />
            <button
              onClick={() => void doInviteCode()}
              disabled={!invDept}
              className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
            >
              生成邀请码
            </button>
          </div>
          {newCode && (
            <div className="flex items-center gap-2 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-3 py-2">
              <span className="text-[11px] text-emerald-400">新邀请码：</span>
              <code className="font-mono text-[11px] text-emerald-300 flex-1 break-all">{newCode}</code>
              <button
                onClick={() => navigator.clipboard?.writeText(newCode)}
                className="px-2 py-0.5 rounded bg-emerald-500/15 text-emerald-400 text-[11px]"
              >
                复制
              </button>
              <button onClick={() => setNewCode(null)} className="text-emerald-400/50 hover:text-emerald-300 text-[12px]">
                ×
              </button>
            </div>
          )}
          {invitations.length > 0 && (
            <div className="space-y-1">
              {invitations.map((inv) => (
                <div key={inv.id} className="flex items-center gap-2 rounded-md bg-white/[0.02] border border-border/30 px-2 py-1">
                  <code className="font-mono text-[10px] flex-1 truncate">{inv.code}</code>
                  <StatusPill tone={inv.state === "used" ? "muted" : inv.state === "expired" ? "danger" : "success"} dot={false}>
                    {inv.state === "used" ? "已使用" : inv.state === "expired" ? "已过期" : "未使用"}
                  </StatusPill>
                  <button
                    onClick={() => navigator.clipboard?.writeText(inv.code)}
                    className="text-[10px] px-1.5 py-0.5 rounded bg-white/[0.04] text-muted-foreground hover:text-foreground shrink-0"
                  >
                    复制
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
