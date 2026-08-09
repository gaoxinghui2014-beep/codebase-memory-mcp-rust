/* Login / personal-knowledge-graph settings for the console.
 *
 * Stored in localStorage (no login system on the graph UI):
 *   - adminKey:      CBM_ADMIN_API_KEY — required for /api/admin/* and admin tools
 *   - departmentId:  the department the access key belongs to (informational)
 *   - accessKey:     department access key (cbm_...) — attached to data calls
 *   - userToken:     login session (Bearer) — identity for personal keys
 *   - username:      display name of the logged-in user
 *
 * These map 1:1 to the HTTP headers the Rust backend expects:
 *   x-admin-key / x-department-id / x-access-key / Authorization: Bearer
 */

const SETTINGS_KEY = "cbm-console-settings-v1";

export interface ConsoleSettings {
  adminKey: string;
  departmentId: string;
  accessKey: string;
  userToken: string;
  username: string;
}

const EMPTY: ConsoleSettings = {
  adminKey: "",
  departmentId: "",
  accessKey: "",
  userToken: "",
  username: "",
};

export function loadSettings(): ConsoleSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (!raw) return { ...EMPTY };
    const parsed = JSON.parse(raw) as Partial<ConsoleSettings>;
    return {
      adminKey: typeof parsed.adminKey === "string" ? parsed.adminKey : "",
      departmentId:
        typeof parsed.departmentId === "string" ? parsed.departmentId : "",
      accessKey: typeof parsed.accessKey === "string" ? parsed.accessKey : "",
      userToken: typeof parsed.userToken === "string" ? parsed.userToken : "",
      username: typeof parsed.username === "string" ? parsed.username : "",
    };
  } catch {
    return { ...EMPTY };
  }
}

export function saveSettings(s: ConsoleSettings): void {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
}

export function clearSession(): void {
  const s = loadSettings();
  saveSettings({ ...s, userToken: "", username: "" });
}

/** Headers for data endpoints (/rpc, /api/projects, /api/layout, ...). */
export function dataHeaders(): Record<string, string> {
  const s = loadSettings();
  const h: Record<string, string> = {};
  if (s.accessKey) {
    h["x-access-key"] = s.accessKey;
    if (s.departmentId) h["x-department-id"] = s.departmentId;
  }
  if (s.userToken) h["authorization"] = `Bearer ${s.userToken}`;
  return h;
}

/** Headers for admin endpoints (/api/admin/* and admin MCP tools).
 * Carries x-admin-key when set, and always attaches the login Bearer token so
 * a superuser account can call admin endpoints without the API key. */
export function adminHeaders(): Record<string, string> {
  const s = loadSettings();
  const h: Record<string, string> = {};
  if (s.adminKey) h["x-admin-key"] = s.adminKey;
  if (s.userToken) h["authorization"] = `Bearer ${s.userToken}`;
  return h;
}
