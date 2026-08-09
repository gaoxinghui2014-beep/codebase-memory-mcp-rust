/* Access 管理 tab — 登录态 + 个人知识图谱 + 密钥分享授权 + 系统管理。
 *
 * 三个分区：
 *   1. 登录与连接设置 — 登录/登出/改密；管理密钥与部门 access_key
 *   2. 我的知识图谱与访问密钥 — 索引入口、我的项目、为我的项目签发密钥、
 *      将密钥授权（分享）给部门 / 角色 / 个人、撤销授权、重置/吊销
 *   3. 系统管理（x-admin-key）— 部门（现状）、用户与角色管理
 */

import { useCallback, useEffect, useState } from "react";
import {
  addGrant,
  adminCreateInvitation,
  adminCreateRole,
  adminCreateUser,
  adminDeleteRole,
  adminDeleteUser,
  adminListInvitations,
  adminListRoles,
  adminListUsers,
  adminSetUserRoles,
  adminUserAction,
  changePassword,
  createKey,
  directory,
  logout,
  myKeys,
  myProjects,
  register,
  resetKey,
  revokeKey,
  type Directory,
  type InvitationInfo,
  type PersonalKey,
  type RoleInfo,
  type UserInfo,
} from "../api/account";
import {
  bindProject,
  createDepartment,
  listDepartments,
  listKeys,
  listProjectBindings,
  revokeKey as revokeDeptKey,
  resetKey as resetDeptKey,
  type AccessKeySummary,
  type Department,
  type ProjectBinding,
} from "../api/admin";
import { clearSession, loadSettings, saveSettings, type ConsoleSettings } from "../api/auth";
import { CreateIndexModal } from "./StatsTab";
import { OrgCard } from "./OrgCard";
import { StatusPill } from "./ui/feedback";

/* ── ExpiryBadge: key 过期状态 ───────────────────────────────────────────── */

function ExpiryBadge({ expiresAt }: { expiresAt: string }) {
  const exp = new Date(expiresAt).getTime();
  const expired = exp <= Date.now();
  const days = Math.ceil((exp - Date.now()) / 86_400_000);
  return <StatusPill tone={expired ? "danger" : "warning"}>{expired ? "已过期" : `${days} 天后过期`}</StatusPill>;
}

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
        <p className="text-[11px] text-[var(--color-warning)]/90 mb-3">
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

/* ── 授权对话框 ─────────────────────────────────────────────────────────── */

function GrantModal({
  keyId,
  dir,
  onGranted,
  onClose,
}: {
  keyId: number;
  dir: Directory;
  onGranted: () => void;
  onClose: () => void;
}) {
  const [grantType, setGrantType] = useState<"department" | "role" | "workspace" | "user">("department");
  const [targetId, setTargetId] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const targets =
    grantType === "department"
      ? dir.departments.map((d) => ({ id: d.id, label: `部门：${d.name}` }))
      : grantType === "role"
        ? dir.roles.map((r) => ({ id: r.id, label: `角色：${r.name}` }))
        : grantType === "workspace"
          ? dir.workspaces.map((w) => ({ id: w.id, label: `工作空间：${w.name}` }))
          : dir.users.map((u) => ({ id: u.id, label: `用户：${u.username}` }));

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="w-full max-w-sm rounded-xl border border-border bg-background p-5 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className="text-sm font-semibold mb-3">分享访问密钥 #{keyId}</h3>
        {error && (
          <div className="rounded-md border border-[var(--color-danger)]/30 bg-[var(--color-danger-soft)] px-3 py-2 text-[12px] text-[var(--color-danger)] mb-3">
            {error}
          </div>
        )}
        <div className="flex gap-1 mb-3">
          {(["department", "role", "workspace", "user"] as const).map((t) => (
            <button
              key={t}
              onClick={() => {
                setGrantType(t);
                setTargetId("");
              }}
              className={`px-2.5 py-1 rounded-md text-[12px] transition-all ${
                grantType === t ? "bg-primary/15 text-primary" : "bg-white/[0.03] text-muted-foreground"
              }`}
            >
              {t === "department" ? "部门" : t === "role" ? "角色" : t === "workspace" ? "工作空间" : "个人"}
            </button>
          ))}
        </div>
        <select
          value={targetId}
          onChange={(e) => setTargetId(e.target.value)}
          className="w-full rounded-md bg-background border border-border/60 px-3 py-2 text-[13px] mb-4"
        >
          <option value="">选择授权对象…</option>
          {targets.map((t) => (
            <option key={t.id} value={t.id}>
              {t.label}
            </option>
          ))}
        </select>
        <div className="flex justify-end gap-2">
          <button onClick={onClose} className="px-3 py-2 rounded-md text-[12px] text-muted-foreground">
            取消
          </button>
          <button
            disabled={busy || !targetId}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                await addGrant(keyId, grantType, Number(targetId));
                onGranted();
                onClose();
              } catch (e) {
                setError(e instanceof Error ? e.message : "授权失败");
              } finally {
                setBusy(false);
              }
            }}
            className="px-3 py-2 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
          >
            授权
          </button>
        </div>
      </div>
    </div>
  );
}

/* ── 主组件 ─────────────────────────────────────────────────────────────── */

export function AccessTab() {
  const [settings, setSettings] = useState<ConsoleSettings>(loadSettings);
  // 登录态
  const loggedIn = Boolean(settings.userToken);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [showPwd, setShowPwd] = useState(false);
  const [oldPwd, setOldPwd] = useState("");
  const [newPwd, setNewPwd] = useState("");
  // 我的图谱/密钥
  const [myProjectsList, setMyProjectsList] = useState<string[]>([]);
  const [keys, setKeys] = useState<PersonalKey[]>([]);
  const [dir, setDir] = useState<Directory | null>(null);
  const [secret, setSecret] = useState<{ title: string; key: string } | null>(null);
  const [showIndex, setShowIndex] = useState(false);
  const [grantTarget, setGrantTarget] = useState<PersonalKey | null>(null);
  const [createProjects, setCreateProjects] = useState<Set<string>>(new Set());
  const [expiresInDays, setExpiresInDays] = useState("");
  // 系统管理（admin）
  const [departments, setDepartments] = useState<Department[]>([]);
  const [keysByDept, setKeysByDept] = useState<Record<number, AccessKeySummary[]>>({});
  const [bindings, setBindings] = useState<ProjectBinding[]>([]);
  const [users, setUsers] = useState<UserInfo[]>([]);
  const [roles, setRoles] = useState<RoleInfo[]>([]);
  const [invitations, setInvitations] = useState<InvitationInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // 登录 vs 注册
  const [authMode, setAuthMode] = useState<"login" | "register">("login");

  const refreshMy = useCallback(async () => {
    if (!loadSettings().userToken) return;
    try {
      const [projects, ks, d] = await Promise.all([myProjects(), myKeys(), directory()]);
      setMyProjectsList(projects.map((p) => p.project));
      setKeys(ks);
      setDir(d);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const refreshAdmin = useCallback(async () => {
    if (!loadSettings().adminKey) return;
    try {
      const [depts, binds, us, rs, invs] = await Promise.all([
        listDepartments(),
        listProjectBindings(),
        adminListUsers(),
        adminListRoles(),
        adminListInvitations(),
      ]);
      setDepartments(depts);
      setBindings(binds);
      setUsers(us);
      setRoles(rs);
      setInvitations(invs);
      const keyMap: Record<number, AccessKeySummary[]> = {};
      for (const d of depts) {
        keyMap[d.id] = await listKeys(d.id);
      }
      setKeysByDept(keyMap);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refreshMy();
    void refreshAdmin();
  }, [refreshMy, refreshAdmin]);

  const doLogin = async (username: string, password: string) => {
    const { login } = await import("../api/account");
    setBusy(true);
    setLoginError(null);
    try {
      const r = await login(username.trim(), password);
      const next = { ...loadSettings(), userToken: r.token, username: r.user.display_name || r.user.username };
      saveSettings(next);
      setSettings(next);
      void refreshMy();
    } catch (e) {
      setLoginError(e instanceof Error ? e.message : "登录失败");
    } finally {
      setBusy(false);
    }
  };

  const doLogout = async () => {
    try {
      await logout();
    } catch {
      /* token may already be dead */
    }
    clearSession();
    setSettings(loadSettings());
    setKeys([]);
    setMyProjectsList([]);
  };

  const doChangePassword = async () => {
    setBusy(true);
    setLoginError(null);
    try {
      await changePassword(oldPwd, newPwd);
      setOldPwd("");
      setNewPwd("");
      setShowPwd(false);
      // 改密后所有会话被吊销 → 重新登录
      clearSession();
      setSettings(loadSettings());
    } catch (e) {
      setLoginError(e instanceof Error ? e.message : "修改失败");
    } finally {
      setBusy(false);
    }
  };

  const doRegister = async (
    username: string,
    password: string,
    displayName: string,
    inviteCode: string,
  ): Promise<string | null> => {
    setBusy(true);
    setLoginError(null);
    try {
      const r = await register(username.trim(), password, displayName, inviteCode || undefined);
      if (r.token) {
        const next = { ...loadSettings(), userToken: r.token, username: r.user.display_name || r.user.username };
        saveSettings(next);
        setSettings(next);
        setAuthMode("login");
        void refreshMy();
        return r.message;
      }
      return r.message; // pending — waiting for approval
    } catch (e) {
      setLoginError(e instanceof Error ? e.message : "注册失败");
      return null;
    } finally {
      setBusy(false);
    }
  };

  const doCreateKey = async () => {
    if (createProjects.size === 0) return;
    setBusy(true);
    setError(null);
    try {
      const days = expiresInDays ? Number(expiresInDays) : 0;
      const r = await createKey([...createProjects], days > 0 ? days : undefined);
      setSecret({ title: "新的访问密钥", key: r.access_key });
      setCreateProjects(new Set());
      setExpiresInDays("");
      await refreshMy();
    } catch (e) {
      setError(e instanceof Error ? e.message : "创建失败");
    } finally {
      setBusy(false);
    }
  };

  const grantLabel = (g: { grant_type: string; target_id: number }) => {
    if (!dir) return `${g.grant_type}#${g.target_id}`;
    if (g.grant_type === "department")
      return `部门：${dir.departments.find((d) => d.id === g.target_id)?.name ?? g.target_id}`;
    if (g.grant_type === "role") return `角色：${dir.roles.find((r) => r.id === g.target_id)?.name ?? g.target_id}`;
    if (g.grant_type === "workspace")
      return `工作空间：${dir.workspaces.find((w) => w.id === g.target_id)?.name ?? g.target_id}`;
    return `用户：${dir.users.find((u) => u.id === g.target_id)?.username ?? g.target_id}`;
  };

  return (
    <div className="h-full overflow-y-auto p-5 space-y-5">
      {secret && (
        <SecretKeyModal title={secret.title} secret={secret.key} onClose={() => setSecret(null)} />
      )}
      {grantTarget && dir && (
        <GrantModal
          keyId={grantTarget.id}
          dir={dir}
          onGranted={() => void refreshMy()}
          onClose={() => setGrantTarget(null)}
        />
      )}
      {showIndex && (
        <CreateIndexModal onClose={() => setShowIndex(false)} onCreated={() => void refreshMy()} />
      )}
      {error && (
        <div className="rounded-md border border-[var(--color-danger)]/30 bg-[var(--color-danger-soft)] px-3 py-2 text-[12px] text-[var(--color-danger)]">
          {error}
          <button className="ml-2 text-[var(--color-danger)]/60 hover:text-[var(--color-danger)]" onClick={() => setError(null)}>
            ×
          </button>
        </div>
      )}

      {/* 1. 登录与连接设置 */}
      <section className="rounded-xl border border-border/60 bg-card p-4">
        <h2 className="text-[13px] font-semibold mb-3" style={{ fontFamily: "var(--font-display)" }}>登录与连接</h2>
        {loggedIn ? (
          <div className="flex items-center gap-3 flex-wrap">
            <span className="text-[12px] text-primary">
              ✅ 已登录：{settings.username}
            </span>
            <button
              onClick={() => void refreshMy()}
              className="px-2.5 py-1 rounded-md bg-white/[0.04] text-[12px] text-muted-foreground hover:text-foreground"
            >
              刷新
            </button>
            <button
              onClick={() => setShowPwd(!showPwd)}
              className="px-2.5 py-1 rounded-md bg-white/[0.04] text-[12px] text-muted-foreground hover:text-foreground"
            >
              修改密码
            </button>
            <button
              onClick={() => void doLogout()}
              className="px-2.5 py-1 rounded-md bg-[var(--color-danger-soft)] text-[var(--color-danger)] text-[12px] hover:opacity-80"
            >
              退出登录
            </button>
            {showPwd && (
              <div className="w-full mt-3 flex items-end gap-2">
                <label className="text-[11px] text-muted-foreground flex-1">
                  旧密码
                  <input
                    type="password"
                    value={oldPwd}
                    onChange={(e) => setOldPwd(e.target.value)}
                    className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
                  />
                </label>
                <label className="text-[11px] text-muted-foreground flex-1">
                  新密码（≥8 位）
                  <input
                    type="password"
                    value={newPwd}
                    onChange={(e) => setNewPwd(e.target.value)}
                    className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
                  />
                </label>
                <button
                  onClick={() => void doChangePassword()}
                  disabled={busy || newPwd.length < 8}
                  className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
                >
                  确认修改
                </button>
              </div>
            )}
            {loginError && <div className="w-full text-[12px] text-[var(--color-danger)]">{loginError}</div>}
          </div>
        ) : authMode === "login" ? (
          <LoginForm
            onLogin={doLogin}
            busy={busy}
            error={loginError}
            onSwitch={() => {
              setLoginError(null);
              setAuthMode("register");
            }}
          />
        ) : (
          <RegisterForm
            busy={busy}
            error={loginError}
            onRegister={doRegister}
            onSwitch={() => {
              setLoginError(null);
              setAuthMode("login");
            }}
          />
        )}
        <div className="grid grid-cols-1 md:grid-cols-3 gap-3 mt-4">
          <label className="text-[11px] text-muted-foreground">
            管理密钥（CBM_ADMIN_API_KEY）
            <input
              type="password"
              value={settings.adminKey}
              onChange={(e) => {
                const next = { ...settings, adminKey: e.target.value };
                setSettings(next);
                saveSettings(next);
                void refreshAdmin();
              }}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="用于部门/用户/角色管理"
            />
          </label>
          <label className="text-[11px] text-muted-foreground">
            部门 ID（可选）
            <input
              value={settings.departmentId}
              onChange={(e) => {
                const next = { ...settings, departmentId: e.target.value };
                setSettings(next);
                saveSettings(next);
              }}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="如 1"
            />
          </label>
          <label className="text-[11px] text-muted-foreground">
            部门 access_key（cbm_…）
            <input
              type="password"
              value={settings.accessKey}
              onChange={(e) => {
                const next = { ...settings, accessKey: e.target.value };
                setSettings(next);
                saveSettings(next);
              }}
              className="mt-1 w-full rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
              placeholder="部门图谱访问用"
            />
          </label>
        </div>
      </section>

      {/* 2. 我的知识图谱与访问密钥 */}
      <section className="rounded-xl border border-border/60 bg-card p-4">
        <div className="flex items-center justify-between mb-3">
          <h2 className="text-[13px] font-semibold" style={{ fontFamily: "var(--font-display)" }}>我的知识图谱与访问密钥</h2>
          <button
            onClick={() => setShowIndex(true)}
            className="px-2.5 py-1 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25"
          >
            + 新建索引（选择本地目录）
          </button>
        </div>

        {!loggedIn ? (
          <p className="text-[12px] text-muted-foreground/60">
            创建知识图谱无需登录（access_key 只控制图谱的访问与检索，不控制创建）。
            登录后可查看自己的项目、签发密钥并分享给部门 / 角色 / 个人；未登录创建的图谱
            是未归属的，可由管理员绑定到部门，或由登录用户重新索引认领。
          </p>
        ) : (
          <div className="space-y-4">
            {/* 我的项目 */}
            <div>
              <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                我的项目（{myProjectsList.length}）
              </h3>
              {myProjectsList.length === 0 ? (
                <p className="text-[12px] text-muted-foreground/60">
                  还没有自己的知识图谱。点「+ 新建索引」选择本地目录开始。
                </p>
              ) : (
                <div className="flex flex-wrap gap-1.5">
                  {myProjectsList.map((p) => (
                    <span key={p} className="px-2 py-1 rounded-md bg-primary/10 text-primary text-[11px] font-mono">
                      {p}
                    </span>
                  ))}
                </div>
              )}
            </div>

            {/* 创建密钥 */}
            {myProjectsList.length > 0 && (
              <div>
                <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                  为我的项目签发访问密钥
                </h3>
                <div className="flex flex-wrap gap-2 items-center">
                  {myProjectsList.map((p) => (
                    <label key={p} className="flex items-center gap-1.5 text-[12px] cursor-pointer">
                      <input
                        type="checkbox"
                        checked={createProjects.has(p)}
                        onChange={(e) => {
                          const next = new Set(createProjects);
                          if (e.target.checked) next.add(p);
                          else next.delete(p);
                          setCreateProjects(next);
                        }}
                      />
                      <span className="font-mono">{p}</span>
                    </label>
                  ))}
                  <input
                    type="number"
                    min={1}
                    placeholder="有效期（天，留空=永久）"
                    value={expiresInDays}
                    onChange={(e) => setExpiresInDays(e.target.value)}
                    className="w-40 rounded-md bg-background border border-border/60 px-2 py-1 text-[12px]"
                  />
                  <button
                    onClick={() => void doCreateKey()}
                    disabled={busy || createProjects.size === 0}
                    className="px-3 py-1 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
                  >
                    签发密钥
                  </button>
                </div>
              </div>
            )}

            {/* 我的密钥列表 */}
            <div>
              <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                我的密钥（{keys.length}）
              </h3>
              {keys.length === 0 ? (
                <p className="text-[12px] text-muted-foreground/60">尚未签发任何访问密钥。</p>
              ) : (
                <div className="space-y-2">
                  {keys.map((k) => (
                    <div key={k.id} className="rounded-lg border border-border/40 p-3">
                      <div className="flex items-center gap-3 mb-1.5">
                        <code className="font-mono text-[11px] text-primary/90">
                          #{k.id} {k.key_prefix}
                        </code>
                        <StatusPill tone={k.revoked ? "danger" : "success"}>
                          {k.revoked ? "已吊销" : "有效"}
                        </StatusPill>
                        <span className="text-[10px] text-muted-foreground/50">
                          创建于 {new Date(k.created_at).toLocaleString()}
                        </span>
                        {k.expires_at && <ExpiryBadge expiresAt={k.expires_at} />}
                        <div className="ml-auto flex gap-1.5">
                          {!k.revoked && (
                            <>
                              <button
                                onClick={() => setGrantTarget(k)}
                                className="text-[11px] px-2 py-0.5 rounded bg-primary/15 text-primary hover:bg-primary/25"
                              >
                                分享授权
                              </button>
                              <button
                                onClick={async () => {
                                  if (!confirm(`重置密钥 #${k.id}？旧密钥立即失效，新密钥仅显示一次。`)) return;
                                  try {
                                    const r = await resetKey(k.id);
                                    setSecret({ title: `密钥 #${k.id} 的新值`, key: r.access_key });
                                    await refreshMy();
                                  } catch (e) {
                                    setError(String(e));
                                  }
                                }}
                                className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-warning-soft)] text-[var(--color-warning)] hover:opacity-80"
                              >
                                重置
                              </button>
                              <button
                                onClick={async () => {
                                  if (!confirm(`吊销密钥 #${k.id}？立即失效，不可恢复。`)) return;
                                  try {
                                    await revokeKey(k.id);
                                    await refreshMy();
                                  } catch (e) {
                                    setError(String(e));
                                  }
                                }}
                                className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-danger-soft)] text-[var(--color-danger)] hover:opacity-80"
                              >
                                吊销
                              </button>
                            </>
                          )}
                        </div>
                      </div>
                      <div className="text-[11px] text-foreground/40 flex flex-wrap gap-x-4 gap-y-1">
                        <span>
                          绑定项目：{k.projects.length === 0 ? "（无）" : k.projects.map((p) => ` ${p}`)}
                        </span>
                        <span>
                          授权对象：
                          {k.grants.length === 0
                            ? "（仅自己）"
                            : k.grants.map((g) => ` ${grantLabel(g)}`)}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </section>

      {/* 2.5 组织管理（V1.1）— 部门工作空间 */}
      {loggedIn && <OrgCard onError={setError} />}

      {/* 3. 系统管理（admin） */}
      <section className="rounded-xl border border-border/60 bg-card p-4 space-y-5">
        <div className="flex items-center justify-between">
          <h2 className="text-[13px] font-semibold" style={{ fontFamily: "var(--font-display)" }}>系统管理</h2>
          {!settings.adminKey && (
            <span className="text-[11px] text-foreground/30">需配置管理密钥（上方输入框）</span>
          )}
        </div>

        {/* 用户与角色 */}
        {settings.adminKey && (
          <>
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
              {/* 用户管理 */}
              <div>
                <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                  用户管理（{users.length}
                  {users.some((u) => u.status === "pending") && (
                    <span className="text-[var(--color-warning)]"> · {users.filter((u) => u.status === "pending").length} 待审批</span>
                  )}
                  ）
                </h3>
                <UserAdminCard users={users} roles={roles} onChanged={() => void refreshAdmin()} onError={setError} />
              </div>
              {/* 角色管理 */}
              <div>
                <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                  角色管理（{roles.length}）
                </h3>
                <RoleAdminCard roles={roles} onChanged={() => void refreshAdmin()} onError={setError} />
              </div>
              {/* 邀请码管理（V1.2） */}
              <div className="lg:col-span-2">
                <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
                  邀请码管理（{invitations.length}）
                </h3>
                <InvitationAdminCard
                  departments={departments}
                  invitations={invitations}
                  onChanged={() => void refreshAdmin()}
                  onError={setError}
                />
              </div>
            </div>
          </>
        )}

        {/* 部门与项目绑定（现状） */}
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
          <div>
            <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
              部门（{departments.length}）
            </h3>
            <DepartmentAdminCard
              departments={departments}
              keysByDept={keysByDept}
              onChanged={() => void refreshAdmin()}
              onError={setError}
            />
          </div>
          <div>
            <h3 className="text-[11px] uppercase tracking-widest text-foreground/25 mb-2">
              项目 → 部门绑定（{bindings.length}）
            </h3>
            <BindingAdminCard
              departments={departments}
              bindings={bindings}
              onChanged={() => void refreshAdmin()}
              onError={setError}
            />
          </div>
        </div>
      </section>
    </div>
  );
}

/* ── 子组件：登录表单 ────────────────────────────────────────────────────── */

function LoginForm({
  onLogin,
  busy,
  error,
  onSwitch,
}: {
  onLogin: (u: string, p: string) => Promise<void>;
  busy: boolean;
  error: string | null;
  onSwitch: () => void;
}) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  return (
    <div className="flex items-end gap-2 flex-wrap">
      {error && <div className="w-full text-[12px] text-[var(--color-danger)]">{error}</div>}
      <label className="text-[11px] text-muted-foreground">
        用户名
        <input
          value={username}
          onChange={(e) => setUsername(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && void onLogin(username, password)}
          className="mt-1 w-52 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
        />
      </label>
      <label className="text-[11px] text-muted-foreground">
        密码
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && void onLogin(username, password)}
          className="mt-1 w-52 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
        />
      </label>
      <button
        onClick={() => void onLogin(username, password)}
        disabled={busy || !username.trim() || !password}
        className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
      >
        {busy ? "登录中…" : "登录"}
      </button>
      <button
        onClick={onSwitch}
        className="px-3 py-1.5 rounded-md text-[12px] text-muted-foreground hover:text-foreground"
      >
        注册账号
      </button>
    </div>
  );
}

/* ── 子组件：注册表单（V1.2） ────────────────────────────────────────────── */

function RegisterForm({
  busy,
  error,
  onRegister,
  onSwitch,
}: {
  busy: boolean;
  error: string | null;
  onRegister: (u: string, p: string, dn: string, code: string) => Promise<string | null>;
  onSwitch: () => void;
}) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [inviteCode, setInviteCode] = useState("");
  const [note, setNote] = useState<string | null>(null);

  const submit = async () => {
    const msg = await onRegister(username, password, displayName, inviteCode);
    if (msg) setNote(msg);
  };

  return (
    <div className="flex items-end gap-2 flex-wrap">
      {error && <div className="w-full text-[12px] text-[var(--color-danger)]">{error}</div>}
      {note && <div className="w-full text-[12px] text-[var(--color-success)]">{note}</div>}
      <label className="text-[11px] text-muted-foreground">
        用户名
        <input
          value={username}
          onChange={(e) => setUsername(e.target.value)}
          className="mt-1 w-44 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
        />
      </label>
      <label className="text-[11px] text-muted-foreground">
        密码（≥8 位）
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          className="mt-1 w-44 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
        />
      </label>
      <label className="text-[11px] text-muted-foreground">
        显示名
        <input
          value={displayName}
          onChange={(e) => setDisplayName(e.target.value)}
          className="mt-1 w-36 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px]"
        />
      </label>
      <label className="text-[11px] text-muted-foreground">
        邀请码（可选）
        <input
          value={inviteCode}
          onChange={(e) => setInviteCode(e.target.value)}
          className="mt-1 w-48 rounded-md bg-background border border-border/60 px-3 py-1.5 text-[12px] font-mono"
          placeholder="cbm_inv_…"
        />
      </label>
      <button
        onClick={() => void submit()}
        disabled={busy || !username.trim() || password.length < 8}
        className="px-3 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25 disabled:opacity-40"
      >
        {busy ? "注册中…" : "注册"}
      </button>
      <button
        onClick={onSwitch}
        className="px-3 py-1.5 rounded-md text-[12px] text-muted-foreground hover:text-foreground"
      >
        返回登录
      </button>
      <p className="w-full text-[10px] text-foreground/30">
        持有邀请码注册可立即激活（并自动归属对应部门）；无邀请码提交后需管理员审批。
      </p>
    </div>
  );
}

/* ── 子组件：用户管理 ────────────────────────────────────────────────────── */

function UserAdminCard({
  users,
  roles,
  onChanged,
  onError,
}: {
  users: UserInfo[];
  roles: RoleInfo[];
  onChanged: () => void;
  onError: (m: string) => void;
}) {
  const [creating, setCreating] = useState(false);
  const [u, setU] = useState({ username: "", password: "", display_name: "" });
  const [roleAssign, setRoleAssign] = useState<Record<number, number[]>>({});

  const create = async () => {
    setCreating(true);
    try {
      await adminCreateUser(u.username, u.password, u.display_name);
      setU({ username: "", password: "", display_name: "" });
      onChanged();
    } catch (e) {
      onError(String(e));
    } finally {
      setCreating(false);
    }
  };

  const assign = async (userId: number, roleIds: number[]) => {
    try {
      await adminSetUserRoles(userId, roleIds);
      onChanged();
    } catch (e) {
      onError(String(e));
    }
  };

  return (
    <div className="space-y-2">
      <div className="flex items-end gap-1.5">
        <input
          placeholder="用户名"
          value={u.username}
          onChange={(e) => setU({ ...u, username: e.target.value })}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <input
          placeholder="密码（≥8位）"
          type="password"
          value={u.password}
          onChange={(e) => setU({ ...u, password: e.target.value })}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <input
          placeholder="显示名"
          value={u.display_name}
          onChange={(e) => setU({ ...u, display_name: e.target.value })}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <button
          onClick={() => void create()}
          disabled={creating || !u.username || u.password.length < 8}
          className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] disabled:opacity-40"
        >
          创建
        </button>
      </div>
      {users.map((user) => {
        const pending = user.status === "pending";
        const disabled = user.status === "disabled" || user.status === "rejected";
        return (
          <div key={user.id} className="flex items-center gap-2 rounded-md bg-white/[0.02] border border-border/30 px-3 py-1.5">
            <span
              className={`text-[10px] px-1.5 py-0.5 rounded shrink-0 ${
                pending
                  ? "bg-[var(--color-warning-soft)] text-[var(--color-warning)]"
                  : disabled
                    ? "bg-[var(--color-danger-soft)] text-[var(--color-danger)]"
                    : "bg-[var(--color-success-soft)] text-[var(--color-success)]"
              }`}
            >
              {pending ? "待审批" : disabled ? "已禁用" : "正常"}
            </span>
            <span className="text-[12px] flex-1 min-w-0 truncate">
              {user.username}
              {user.display_name && <span className="text-foreground/30 ml-1">({user.display_name})</span>}
              {user.department_id != null && (
                <span className="text-foreground/30 ml-1">部门#{user.department_id}</span>
              )}
            </span>
            {pending && (
              <>
                <button
                  onClick={async () => {
                    try {
                      await adminUserAction(user.id, "approve");
                      onChanged();
                    } catch (e) {
                      onError(String(e));
                    }
                  }}
                  className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-success-soft)] text-[var(--color-success)] hover:opacity-80"
                >
                  通过
                </button>
                <button
                  onClick={async () => {
                    if (!confirm(`拒绝注册申请 ${user.username}？账号将被标记为已拒绝。`)) return;
                    try {
                      await adminUserAction(user.id, "reject");
                      onChanged();
                    } catch (e) {
                      onError(String(e));
                    }
                  }}
                  className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-warning-soft)] text-[var(--color-warning)] hover:opacity-80"
                >
                  拒绝
                </button>
              </>
            )}
            {!pending && !disabled && (
              <button
                onClick={async () => {
                  if (!confirm(`禁用用户 ${user.username}？其所有会话将立即失效。`)) return;
                  try {
                    await adminUserAction(user.id, "disable");
                    onChanged();
                  } catch (e) {
                    onError(String(e));
                  }
                }}
                className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-warning-soft)] text-[var(--color-warning)] hover:opacity-80"
              >
                禁用
              </button>
            )}
            {disabled && (
              <button
                onClick={async () => {
                  try {
                    await adminUserAction(user.id, "enable");
                    onChanged();
                  } catch (e) {
                    onError(String(e));
                  }
                }}
                className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-success-soft)] text-[var(--color-success)] hover:opacity-80"
              >
                启用
              </button>
            )}
            <select
              multiple
              value={(roleAssign[user.id] ?? []).map(String)}
              onChange={(e) => {
                const ids = Array.from(e.target.selectedOptions, (o) => Number(o.value));
                setRoleAssign({ ...roleAssign, [user.id]: ids });
                void assign(user.id, ids);
              }}
              className="max-w-[160px] rounded-md bg-background border border-border/60 px-2 py-1 text-[11px]"
              title="角色（Ctrl 多选）"
            >
              {roles.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </select>
            <button
              onClick={async () => {
                if (!confirm(`删除用户 ${user.username}？`)) return;
                try {
                  await adminDeleteUser(user.id);
                  onChanged();
                } catch (e) {
                  onError(String(e));
                }
              }}
              className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-danger-soft)] text-[var(--color-danger)] hover:opacity-80"
            >
              删除
            </button>
          </div>
        );
      })}
    </div>
  );
}

/* ── 子组件：角色管理 ────────────────────────────────────────────────────── */

function RoleAdminCard({
  roles,
  onChanged,
  onError,
}: {
  roles: RoleInfo[];
  onChanged: () => void;
  onError: (m: string) => void;
}) {
  const [name, setName] = useState("");
  const [desc, setDesc] = useState("");
  return (
    <div className="space-y-2">
      <div className="flex items-end gap-1.5">
        <input
          placeholder="角色名（如 engineer）"
          value={name}
          onChange={(e) => setName(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <input
          placeholder="描述"
          value={desc}
          onChange={(e) => setDesc(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <button
          onClick={async () => {
            if (!name.trim()) return;
            try {
              await adminCreateRole(name.trim(), desc);
              setName("");
              setDesc("");
              onChanged();
            } catch (e) {
              onError(String(e));
            }
          }}
          className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px]"
        >
          创建
        </button>
      </div>
      {roles.map((r) => (
        <div key={r.id} className="flex items-center gap-2 rounded-md bg-white/[0.02] border border-border/30 px-3 py-1.5">
          <span className="text-[12px] flex-1">
            {r.name}
            {r.description && <span className="text-foreground/30 ml-1">({r.description})</span>}
          </span>
          <button
            onClick={async () => {
              if (!confirm(`删除角色 ${r.name}？将移除所有用户的该角色。`)) return;
              try {
                await adminDeleteRole(r.id);
                onChanged();
              } catch (e) {
                onError(String(e));
              }
            }}
            className="text-[11px] px-2 py-0.5 rounded bg-[var(--color-danger-soft)] text-[var(--color-danger)] hover:opacity-80"
          >
            删除
          </button>
        </div>
      ))}
    </div>
  );
}

/* ── 子组件：部门管理（现状） ────────────────────────────────────────────── */

function DepartmentAdminCard({
  departments,
  keysByDept,
  onChanged,
  onError,
}: {
  departments: Department[];
  keysByDept: Record<number, AccessKeySummary[]>;
  onChanged: () => void;
  onError: (m: string) => void;
}) {
  const [name, setName] = useState("");
  const [desc, setDesc] = useState("");
  const [secret, setSecret] = useState<string | null>(null);

  return (
    <div className="space-y-2">
      {secret && (
        <SecretKeyModal
          title="部门 access_key（仅显示一次）"
          secret={secret}
          onClose={() => setSecret(null)}
        />
      )}
      <div className="flex items-end gap-1.5">
        <input
          placeholder="部门名称"
          value={name}
          onChange={(e) => setName(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <input
          placeholder="描述"
          value={desc}
          onChange={(e) => setDesc(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <button
          onClick={async () => {
            if (!name.trim()) return;
            try {
              const r = await createDepartment(name.trim(), desc);
              setSecret(r.access_key);
              setName("");
              setDesc("");
              onChanged();
            } catch (e) {
              onError(String(e));
            }
          }}
          className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px]"
        >
          创建
        </button>
      </div>
      {departments.map((d) => (
        <div key={d.id} className="rounded-md bg-white/[0.02] border border-border/30 px-3 py-2">
          <div className="flex items-center gap-2 mb-1">
            <span className="text-[12px] font-medium">
              {d.name}
              <span className="ml-1 text-[10px] text-foreground/40">#{d.id}</span>
            </span>
            <span className="text-[10px] text-muted-foreground/50 ml-auto">{d.key_count} 把密钥</span>
          </div>
          <div className="space-y-1">
            {(keysByDept[d.id] ?? []).map((k) => (
              <div key={k.id} className="flex items-center gap-2 text-[11px]">
                <code className="font-mono flex-1">{k.key_prefix}</code>
                <span className={k.revoked ? "text-[var(--color-danger)]" : "text-[var(--color-success)]"}>
                  {k.revoked ? "已吊销" : "有效"}
                </span>
                {!k.revoked && (
                  <>
                    <button
                      onClick={async () => {
                        try {
                          const r = await resetDeptKey(d.id);
                          setSecret(r.access_key);
                          onChanged();
                        } catch (e) {
                          onError(String(e));
                        }
                      }}
                      className="px-1.5 py-0.5 rounded bg-[var(--color-warning-soft)] text-[var(--color-warning)]"
                    >
                      重置
                    </button>
                    <button
                      onClick={async () => {
                        try {
                          await revokeDeptKey(d.id, k.id);
                          onChanged();
                        } catch (e) {
                          onError(String(e));
                        }
                      }}
                      className="px-1.5 py-0.5 rounded bg-[var(--color-danger-soft)] text-[var(--color-danger)]"
                    >
                      吊销
                    </button>
                  </>
                )}
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

/* ── 子组件：项目绑定管理（现状） ────────────────────────────────────────── */

function BindingAdminCard({
  departments,
  bindings,
  onChanged,
  onError,
}: {
  departments: Department[];
  bindings: ProjectBinding[];
  onChanged: () => void;
  onError: (m: string) => void;
}) {
  const [project, setProject] = useState("");
  const [deptId, setDeptId] = useState("");
  return (
    <div className="space-y-2">
      <div className="flex items-end gap-1.5">
        <input
          placeholder="项目名"
          value={project}
          onChange={(e) => setProject(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px] font-mono"
        />
        <select
          value={deptId}
          onChange={(e) => setDeptId(e.target.value)}
          className="flex-1 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        >
          <option value="">选择部门…</option>
          {departments.map((d) => (
            <option key={d.id} value={d.id}>
              {d.name}
            </option>
          ))}
        </select>
        <button
          onClick={async () => {
            if (!project.trim() || !deptId) return;
            try {
              await bindProject(project.trim(), Number(deptId));
              setProject("");
              setDeptId("");
              onChanged();
            } catch (e) {
              onError(String(e));
            }
          }}
          className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px]"
        >
          绑定
        </button>
      </div>
      {bindings.map((b) => {
        const dept = departments.find((d) => d.id === b.department_id);
        return (
          <div key={b.project} className="flex items-center gap-2 rounded-md bg-white/[0.02] border border-border/30 px-3 py-1.5">
            <code className="font-mono text-[11px] flex-1">{b.project}</code>
            <span className="text-[10px] px-1.5 py-0.5 rounded bg-primary/10 text-primary">
              {dept?.name ?? `部门#${b.department_id}`}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/* ── 子组件：邀请码管理（V1.2） ──────────────────────────────────────────── */

function InvitationAdminCard({
  departments,
  invitations,
  onChanged,
  onError,
}: {
  departments: Department[];
  invitations: InvitationInfo[];
  onChanged: () => void;
  onError: (m: string) => void;
}) {
  const [deptId, setDeptId] = useState("");
  const [days, setDays] = useState("");
  const [newCode, setNewCode] = useState<string | null>(null);

  const create = async () => {
    try {
      const inv = await adminCreateInvitation(deptId ? Number(deptId) : undefined, days ? Number(days) : undefined);
      setNewCode(inv.code);
      setDays("");
      onChanged();
    } catch (e) {
      onError(String(e));
    }
  };

  return (
    <div className="space-y-2">
      <div className="flex items-end gap-1.5 flex-wrap">
        <select
          value={deptId}
          onChange={(e) => setDeptId(e.target.value)}
          className="rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        >
          <option value="">不绑定部门</option>
          {departments.map((d) => (
            <option key={d.id} value={d.id}>
              {d.name}
            </option>
          ))}
        </select>
        <input
          type="number"
          min={1}
          placeholder="有效期（天，可空）"
          value={days}
          onChange={(e) => setDays(e.target.value)}
          className="w-36 rounded-md bg-background border border-border/60 px-2 py-1.5 text-[12px]"
        />
        <button
          onClick={() => void create()}
          className="px-2.5 py-1.5 rounded-md bg-primary/15 text-primary text-[12px] hover:bg-primary/25"
        >
          生成邀请码
        </button>
        {newCode && (
          <div className="w-full flex items-center gap-2 rounded-md border border-[var(--color-success)]/30 bg-[var(--color-success-soft)] px-3 py-2">
            <span className="text-[11px] text-[var(--color-success)]">新邀请码（仅一次性使用）：</span>
            <code className="font-mono text-[11px] text-[var(--color-success)] flex-1 break-all">{newCode}</code>
            <button
              onClick={() => navigator.clipboard?.writeText(newCode)}
              className="px-2 py-0.5 rounded bg-[var(--color-success-soft)] text-[var(--color-success)] text-[11px]"
            >
              复制
            </button>
            <button onClick={() => setNewCode(null)} className="text-[var(--color-success)]/50 hover:text-[var(--color-success)] text-[12px]">
              ×
            </button>
          </div>
        )}
      </div>
      {invitations.length === 0 ? (
        <p className="text-[12px] text-muted-foreground/60">尚未生成任何邀请码。</p>
      ) : (
        <div className="space-y-1">
          {invitations.map((inv) => {
            const dept = departments.find((d) => d.id === inv.department_id);
            return (
              <div key={inv.id} className="flex items-center gap-2 rounded-md bg-white/[0.02] border border-border/30 px-3 py-1.5">
                <code className="font-mono text-[11px] flex-1 truncate">{inv.code}</code>
                <span className="text-[10px] text-foreground/30 shrink-0">
                  {dept ? dept.name : "平台级"}
                  {inv.expires_at && ` · ${new Date(inv.expires_at).toLocaleDateString()} 到期`}
                </span>
                <span
                  className={`text-[10px] px-1.5 py-0.5 rounded shrink-0 ${
                    inv.state === "used"
                      ? "bg-surface-muted text-muted-foreground"
                      : inv.state === "expired"
                        ? "bg-[var(--color-danger-soft)] text-[var(--color-danger)]"
                        : "bg-[var(--color-success-soft)] text-[var(--color-success)]"
                  }`}
                >
                  {inv.state === "used" ? "已使用" : inv.state === "expired" ? "已过期" : "未使用"}
                </span>
                <button
                  onClick={() => navigator.clipboard?.writeText(inv.code)}
                  className="text-[10px] px-1.5 py-0.5 rounded bg-white/[0.04] text-muted-foreground hover:text-foreground shrink-0"
                >
                  复制
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
