/* Visual regression (F4.3) — 4 key pages × dark/light themes.
 *
 * Every /api/* request is mocked so rendering is deterministic and the suite
 * runs without a backend. Baselines live in __screenshots__/; regenerate with:
 *   npx playwright test --update-snapshots
 */
import { test, expect, type Page } from "@playwright/test";

const THEMES = ["dark", "light"] as const;

/** Seed localStorage (ui settings + fake session) and mock all API calls. */
async function seed(page: Page, theme: string) {
  await page.addInitScript(
    ([t]) => {
      localStorage.setItem(
        "cbm-ui-settings-v1",
        JSON.stringify({ theme: t, colorTheme: "emerald", language: "zh", sidebarCollapsed: false }),
      );
      localStorage.setItem(
        "cbm-console-settings-v1",
        JSON.stringify({ adminKey: "test", departmentId: "", accessKey: "", userToken: "cbm_ut_fake", username: "Demo" }),
      );
    },
    [theme],
  );
  // Match only real API calls (path starts with /api/), never the module at
  // /src/api/*.ts — a glob like **/api/** would intercept source files too.
  await page.route((url) => url.pathname.startsWith("/api/"), (route) => {
    const url = route.request().url();
    const empty = (o: Record<string, unknown>) => route.fulfill({ json: o });
    if (url.includes("/api/ui-config")) return empty({ lang: "zh" });
    if (url.includes("/api/projects")) return empty({ projects: [] });
    if (url.includes("/api/my/projects")) return empty({ projects: [] });
    if (url.includes("/api/my/keys")) return empty({ keys: [] });
    if (url.includes("/api/directory")) return empty({ departments: [], roles: [], users: [], workspaces: [] });
    if (url.includes("/api/org/me"))
      return empty({
        user: { id: 1, username: "demo", display_name: "Demo", department_id: null, status: "active" },
        managed_departments: [],
        workspaces: [],
      });
    if (url.includes("/api/auth/me"))
      return empty({ user: { id: 1, username: "demo", display_name: "Demo", department_id: null, status: "active" }, roles: [] });
    if (url.includes("/api/index-status")) return empty({ jobs: [] });
    if (url.includes("/api/project-health")) return empty({ status: "missing" });
    if (url.includes("/api/logs")) return empty({ lines: [] });
    if (url.includes("/api/processes"))
      return empty({ processes: [], self_rss_mb: 0, self_user_cpu_s: 0, self_sys_cpu_s: 0 });
    // Admin surface — empty collections.
    return empty({ users: [], roles: [], departments: [], invitations: [], projects: [], keys: [], managers: [], audit: [] });
  });
}

for (const theme of THEMES) {
  test.describe(`theme: ${theme}`, () => {
    /** Vite cold start + font CSS can take a few seconds on first load. */
    async function open(page: Page, hash: string) {
      await page.goto(hash, { waitUntil: "domcontentloaded" });
      await page.waitForTimeout(3500);
    }

    test("login page", async ({ page }) => {
      await seed(page, theme);
      await open(page, "/#/login");
      await expect(page.getByRole("heading", { name: "企业级代码库知识图谱平台" })).toBeVisible();
      await expect(page).toHaveScreenshot(`login-${theme}.png`);
    });

    test("stats page", async ({ page }) => {
      await seed(page, theme);
      await open(page, "/#/stats");
      await expect(page.getByRole("heading", { name: "已索引项目" })).toBeVisible();
      await expect(page.getByRole("link", { name: "项目" })).toBeVisible();
      await expect(page).toHaveScreenshot(`stats-${theme}.png`);
    });

    test("access page", async ({ page }) => {
      await seed(page, theme);
      await open(page, "/#/access");
      await expect(page.getByRole("heading", { name: "登录与连接" })).toBeVisible();
      await expect(page).toHaveScreenshot(`access-${theme}.png`);
    });

    test("settings page", async ({ page }) => {
      await seed(page, theme);
      await open(page, "/#/settings");
      await expect(page.getByRole("heading", { name: "设置" })).toBeVisible();
      await expect(page.getByText("开发者 · 开放平台")).toBeVisible();
      await expect(page).toHaveScreenshot(`settings-${theme}.png`);
    });
  });
}
