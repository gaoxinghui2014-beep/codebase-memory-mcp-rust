/* AppLayout (F1.3) — 240px sidebar + frosted topbar + content area.
 * Visual language mirrors testhub_platform_cnb/frontend: pill nav items,
 * backdrop-blur header, breadcrumb, theme/language/user actions.
 */
import { NavLink, useLocation } from "react-router-dom";
import {
  BarChart3,
  Boxes,
  ChevronLeft,
  Globe,
  KeyRound,
  LayoutGrid,
  Moon,
  Network,
  ScrollText,
  Settings,
  Sun,
  Users,
} from "lucide-react";
import { useUiSettings } from "../stores/ui-settings";
import { useUiMessages } from "../lib/i18n";
import { loadSettings } from "../api/auth";

const NAV_GROUPS = [
  {
    label: "工作台",
    items: [
      { to: "/stats", labelKey: "projects", icon: BarChart3 },
      { to: "/graph", labelKey: "graph", icon: Network },
    ],
  },
  {
    label: "运维",
    items: [{ to: "/control", labelKey: "control", icon: Activity }],
  },
  {
    label: "访问控制",
    items: [{ to: "/access", labelKey: "access", icon: KeyRound }],
  },
  {
    label: "组织",
    items: [{ to: "/audit", label: "审计", icon: ScrollText }],
  },
  {
    label: "系统",
    items: [{ to: "/settings", label: "设置", icon: Settings }],
  },
] as const;

function Activity(props: React.ComponentProps<typeof BarChart3>) {
  return <LayoutGrid {...props} />;
}

function Sidebar() {
  const t = useUiMessages();
  const { sidebarCollapsed, toggleSidebar } = useUiSettings();
  const width = sidebarCollapsed ? 64 : 240;
  return (
    <aside
      className="shrink-0 flex flex-col border-r border-border/60 bg-sidebar transition-all duration-200"
      style={{ width }}
    >
      {/* Logo */}
      <div className="h-14 flex items-center gap-2.5 px-4 border-b border-border/40">
        <div className="w-7 h-7 rounded-lg bg-primary/15 flex items-center justify-center shrink-0">
          <Boxes className="w-4 h-4 text-primary" />
        </div>
        {!sidebarCollapsed && (
          <span className="text-[13px] font-semibold tracking-tight truncate" style={{ fontFamily: "var(--font-display)" }}>
            Codebase Memory
          </span>
        )}
      </div>

      {/* Nav */}
      <nav className="flex-1 overflow-y-auto py-3">
        {NAV_GROUPS.map((group) => (
          <div key={group.label} className="mb-1">
            {!sidebarCollapsed && (
              <p className="px-4 pt-3 pb-1 text-[10px] uppercase tracking-widest text-foreground/25">{group.label}</p>
            )}
            {group.items.map((item) => {
              const Icon = item.icon;
              const label = "labelKey" in item ? t.tabs[item.labelKey as keyof typeof t.tabs] : item.label;
              return (
                <NavLink
                  key={item.to}
                  to={item.to}
                  title={label}
                  className={({ isActive }) =>
                    `flex items-center gap-2.5 mx-2.5 my-0.5 px-3 rounded-[10px] transition-all ${
                      isActive
                        ? "bg-[var(--color-sidebar-item-active)] text-primary font-semibold"
                        : "text-sidebar-foreground hover:bg-[var(--color-sidebar-item-hover)] hover:text-foreground"
                    }`
                  }
                  style={{ height: 40, fontSize: 13 }}
                >
                  <Icon className="w-4 h-4 shrink-0" />
                  {!sidebarCollapsed && <span className="truncate">{label}</span>}
                </NavLink>
              );
            })}
          </div>
        ))}
      </nav>

      {/* Collapse toggle */}
      <button
        onClick={toggleSidebar}
        className="h-10 flex items-center justify-center border-t border-border/40 text-foreground/40 hover:text-foreground transition-colors"
        title={sidebarCollapsed ? "展开" : "收起"}
      >
        <ChevronLeft className={`w-4 h-4 transition-transform ${sidebarCollapsed ? "rotate-180" : ""}`} />
      </button>
    </aside>
  );
}

const ROUTE_TITLES: Record<string, string> = {
  "/stats": "项目统计",
  "/graph": "图谱视图",
  "/control": "运行控制",
  "/access": "访问与授权",
  "/audit": "审计日志",
  "/settings": "设置",
};

function Topbar() {
  const { theme, toggleTheme, language, setLanguage } = useUiSettings();
  const location = useLocation();
  const title = ROUTE_TITLES[location.pathname] ?? "工作台";
  const loggedIn = Boolean(loadSettings().userToken);
  const username = loadSettings().username;

  return (
    <header
      className="h-14 shrink-0 flex items-center gap-4 px-5 border-b border-border/60 backdrop-blur-md"
      style={{ background: "var(--color-header)" }}
    >
      {/* Breadcrumb */}
      <div className="flex items-center gap-2 text-[13px]">
        <span className="text-foreground/40">首页</span>
        <span className="text-foreground/25">/</span>
        <span className="font-medium">{title}</span>
      </div>

      <div className="ml-auto flex items-center gap-1">
        {/* Language */}
        <button
          onClick={() => setLanguage(language === "zh" ? "en" : "zh")}
          className="flex items-center gap-1.5 px-2.5 h-8 rounded-lg text-[12px] text-foreground/60 hover:text-foreground hover:bg-white/[0.05] transition-colors"
          title="切换语言"
        >
          <Globe className="w-3.5 h-3.5" />
          {language.toUpperCase()}
        </button>
        {/* Theme */}
        <button
          onClick={toggleTheme}
          className="flex items-center justify-center w-8 h-8 rounded-lg text-foreground/60 hover:text-foreground hover:bg-white/[0.05] transition-colors"
          title={theme === "dark" ? "浅色" : "深色"}
        >
          {theme === "dark" ? <Sun className="w-4 h-4" /> : <Moon className="w-4 h-4" />}
        </button>
        {/* User */}
        {loggedIn ? (
          <div className="flex items-center gap-2 pl-2 ml-1 border-l border-border/40">
            <div className="w-7 h-7 rounded-lg bg-primary/15 flex items-center justify-center">
              <Users className="w-3.5 h-3.5 text-primary" />
            </div>
            <span className="text-[12px] text-foreground/70 max-w-[120px] truncate">{username || "用户"}</span>
          </div>
        ) : (
          <NavLink
            to="/access"
            className="ml-1 px-3 h-8 flex items-center rounded-lg bg-primary/15 text-primary text-[12px] font-medium hover:bg-primary/25 transition-colors"
          >
            登录
          </NavLink>
        )}
      </div>
    </header>
  );
}

export function AppLayout({ children }: { children: React.ReactNode }) {
  return (
    <div className="h-screen flex bg-background text-foreground">
      <Sidebar />
      <div className="flex-1 flex flex-col min-w-0">
        <Topbar />
        <main className="flex-1 min-h-0 overflow-hidden">{children}</main>
      </div>
    </div>
  );
}
