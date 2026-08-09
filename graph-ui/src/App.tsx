import { HashRouter, Navigate, Route, Routes, useSearchParams } from "react-router-dom";
import { lazy, Suspense } from "react";
import { AppLayout } from "./layout/AppLayout";
import { StatsTab } from "./components/StatsTab";
import { GraphTab } from "./components/GraphTab";
import { AuthPage } from "./features/auth/AuthPage";
import { loadSettings } from "./api/auth";

// Lazy-load heavier tabs (F1.4 — code-splitting for faster first paint).
const ControlTab = lazy(() => import("./components/ControlTab").then((m) => ({ default: m.ControlTab })));
const AccessTab = lazy(() => import("./components/AccessTab").then((m) => ({ default: m.AccessTab })));
const AuditTab = lazy(() => import("./components/AuditTab").then((m) => ({ default: m.AuditTab })));
const SettingsTab = lazy(() => import("./components/SettingsTab").then((m) => ({ default: m.SettingsTab })));

function GraphRoute() {
  const [params] = useSearchParams();
  const project = params.get("project");
  return <GraphTab project={project} />;
}

function StatsRoute() {
  return <StatsTab onSelectProject={(p) => (window.location.hash = `/graph?project=${encodeURIComponent(p)}`)} />;
}

/** Gate that bounces unauthenticated visitors to /login. stats/graph/control/
 * audit/settings require a session; access (login console) stays open. */
function RequireAuth({ children }: { children: React.ReactNode }) {
  if (!loadSettings().userToken) {
    return <Navigate to="/login" replace />;
  }
  return <>{children}</>;
}

export function App() {
  return (
    <HashRouter>
      <Suspense fallback={<div className="p-8 text-[12px] text-foreground/40">加载中…</div>}>
        <Routes>
          {/* Auth is full-screen, outside the AppLayout shell. */}
          <Route path="/login" element={<AuthPage />} />
          {/* Everything else lives inside the sidebar + topbar shell. */}
          <Route
            path="/*"
            element={
              <AppLayout>
                <Routes>
                  <Route path="/" element={<Navigate to="/stats" replace />} />
                  <Route path="/stats" element={<RequireAuth><StatsRoute /></RequireAuth>} />
                  <Route path="/graph" element={<RequireAuth><GraphRoute /></RequireAuth>} />
                  <Route path="/control" element={<RequireAuth><ControlTab /></RequireAuth>} />
                  <Route path="/access" element={<AccessTab />} />
                  <Route path="/audit" element={<RequireAuth><AuditTab /></RequireAuth>} />
                  <Route path="/settings" element={<SettingsTab />} />
                  <Route path="*" element={<Navigate to="/stats" replace />} />
                </Routes>
              </AppLayout>
            }
          />
        </Routes>
      </Suspense>
    </HashRouter>
  );
}

