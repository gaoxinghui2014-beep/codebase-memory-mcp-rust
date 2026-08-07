/* Department access-control settings for the console.
 *
 * Stored in localStorage (no login system on the graph UI):
 *   - adminKey:      CBM_ADMIN_API_KEY — required for /api/admin/* and admin tools
 *   - departmentId:  the department the access key belongs to (informational)
 *   - accessKey:     department access key (cbm_...) — attached to data calls
 *
 * These map 1:1 to the HTTP headers the Rust backend expects:
 *   x-admin-key / x-department-id / x-access-key
 */

const SETTINGS_KEY = "cbm-console-settings-v1";

export interface ConsoleSettings {
  adminKey: string;
  departmentId: string;
  accessKey: string;
}

const EMPTY: ConsoleSettings = { adminKey: "", departmentId: "", accessKey: "" };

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
    };
  } catch {
    return { ...EMPTY };
  }
}

export function saveSettings(s: ConsoleSettings): void {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
}

/** Headers for data endpoints (/rpc, /api/projects, /api/layout, ...). */
export function dataHeaders(): Record<string, string> {
  const s = loadSettings();
  const h: Record<string, string> = {};
  if (s.accessKey) {
    h["x-access-key"] = s.accessKey;
    if (s.departmentId) h["x-department-id"] = s.departmentId;
  }
  return h;
}

/** Headers for admin endpoints (/api/admin/* and admin MCP tools). */
export function adminHeaders(): Record<string, string> {
  const s = loadSettings();
  const h: Record<string, string> = {};
  if (s.adminKey) h["x-admin-key"] = s.adminKey;
  return h;
}
