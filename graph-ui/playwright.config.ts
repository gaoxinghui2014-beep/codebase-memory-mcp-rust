import { defineConfig } from "@playwright/test";

/**
 * Visual regression config (F4.3).
 *
 * Runs against the Vite dev server (no backend required — every `/api/*`
 * request is mocked by the tests for deterministic rendering).
 *
 *   npx playwright install chromium     # first run only
 *   npx playwright test                 # compare against baselines
 *   npx playwright test --update-snapshots   # (re)generate baselines
 */
export default defineConfig({
  testDir: "./e2e",
  timeout: 60_000,
  expect: {
    toHaveScreenshot: { maxDiffPixelRatio: 0.02 },
  },
  use: {
    baseURL: "http://localhost:5173",
    viewport: { width: 1440, height: 900 },
    colorScheme: "dark",
  },
  webServer: {
    command: "npm run dev",
    url: "http://localhost:5173",
    reuseExistingServer: true,
    timeout: 60_000,
  },
});
