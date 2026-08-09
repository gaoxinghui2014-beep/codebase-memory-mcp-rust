/* AuthPage (F1.5) — full-screen login/register with a gradient split panel and
 * a frosted card (mirrors testhub Login.vue). Reached at #/login when the
 * console is unauthenticated; successful active login redirects to #/stats.
 */
import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { Boxes } from "lucide-react";
import { login, register } from "../../api/account";
import { loadSettings, saveSettings } from "../../api/auth";

type Mode = "login" | "register";

export function AuthPage() {
  const navigate = useNavigate();
  const [mode, setMode] = useState<Mode>("login");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [inviteCode, setInviteCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const submit = async () => {
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      if (mode === "login") {
        const r = await login(username.trim(), password);
        saveSettings({ ...loadSettings(), userToken: r.token, username: r.user.display_name || r.user.username });
        navigate("/stats");
      } else {
        const r = await register(username.trim(), password, displayName, inviteCode || undefined);
        if (r.token) {
          saveSettings({ ...loadSettings(), userToken: r.token, username: r.user.display_name || r.user.username });
          navigate("/stats");
        } else {
          setNote(r.message);
        }
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "操作失败");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="h-screen flex">
      {/* Left: gradient brand panel */}
      <div
        className="hidden md:flex flex-1 flex-col justify-center items-center text-white relative overflow-hidden"
        style={{
          background: "linear-gradient(135deg, var(--color-primary), var(--color-primary-strong))",
        }}
      >
        <div className="relative z-10 text-center px-12">
          <div className="w-16 h-16 rounded-2xl bg-white/15 backdrop-blur-sm flex items-center justify-center mx-auto mb-6 border border-white/20">
            <Boxes className="w-8 h-8" />
          </div>
          <h1 className="text-[28px] font-bold mb-3" style={{ fontFamily: "var(--font-display)" }}>
            企业级代码库知识图谱平台
          </h1>
          <p className="text-[14px] text-white/80 max-w-md">
            多租户部门隔离 · 工作空间协作 · 访问密钥治理 · 全链路审计
          </p>
        </div>
        {/* Decorative blurred circles */}
        <div className="absolute -top-20 -left-20 w-72 h-72 rounded-full bg-white/10 blur-3xl" />
        <div className="absolute -bottom-32 -right-16 w-96 h-96 rounded-full bg-white/5 blur-3xl" />
      </div>

      {/* Right: form panel */}
      <div className="flex-1 flex items-center justify-center p-8 bg-background">
        <div className="w-full max-w-sm">
          <h2 className="text-[20px] font-semibold mb-1" style={{ fontFamily: "var(--font-display)" }}>
            {mode === "login" ? "登录" : "注册账号"}
          </h2>
          <p className="text-[12px] text-muted-foreground mb-6">
            {mode === "login" ? "进入知识图谱控制台" : "创建账号开始使用"}
          </p>

          {error && (
            <div className="mb-4 rounded-lg border border-[var(--color-danger)]/30 bg-[var(--color-danger-soft)] px-3 py-2 text-[12px] text-[var(--color-danger)]">
              {error}
            </div>
          )}
          {note && (
            <div className="mb-4 rounded-lg border border-[var(--color-success)]/30 bg-[var(--color-success-soft)] px-3 py-2 text-[12px] text-[var(--color-success)]">
              {note}
            </div>
          )}

          <div className="space-y-3">
            <input
              aria-label="用户名"
              placeholder="用户名"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && mode === "login" && void submit()}
              className="w-full rounded-lg bg-input border border-border/60 px-3 py-2.5 text-[13px]"
            />
            <input
              aria-label="密码"
              type="password"
              placeholder="密码"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && void submit()}
              className="w-full rounded-lg bg-input border border-border/60 px-3 py-2.5 text-[13px]"
            />
            {mode === "register" && (
              <>
                <input
                  aria-label="显示名"
                  placeholder="显示名（可选）"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  className="w-full rounded-lg bg-input border border-border/60 px-3 py-2.5 text-[13px]"
                />
                <input
                  aria-label="邀请码"
                  placeholder="邀请码（可选，cbm_inv_…）"
                  value={inviteCode}
                  onChange={(e) => setInviteCode(e.target.value)}
                  className="w-full rounded-lg bg-input border border-border/60 px-3 py-2.5 text-[13px] font-mono"
                />
              </>
            )}
            <button
              onClick={() => void submit()}
              disabled={busy || !username.trim() || !password || (mode === "register" && password.length < 8)}
              className="w-full h-10 rounded-lg bg-primary text-primary-foreground text-[13px] font-medium hover:bg-[var(--color-primary-strong)] disabled:opacity-40 transition-colors"
            >
              {busy ? "处理中…" : mode === "login" ? "登录" : "注册"}
            </button>
          </div>

          <button
            onClick={() => {
              setMode(mode === "login" ? "register" : "login");
              setError(null);
              setNote(null);
            }}
            className="mt-4 w-full text-[12px] text-muted-foreground hover:text-foreground transition-colors"
          >
            {mode === "login" ? "没有账号？注册" : "已有账号？登录"}
          </button>

          {mode === "register" && (
            <p className="mt-3 text-[10px] text-foreground/30 leading-relaxed">
              持有邀请码注册可立即激活并归属对应部门；无邀请码提交后需管理员审批。
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

export default AuthPage;
