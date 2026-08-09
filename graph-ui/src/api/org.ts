/* Organization API client (V1.1) — department workspaces & managers.
 *
 *   GET  /api/org/me                       → managed departments + memberships
 *   POST /api/org/workspaces               {department_id, name, description}  (manager)
 *   GET  /api/org/workspaces?department_id=
 *   GET  /api/org/workspaces/:id           (manager of dept or member)
 *   DELETE /api/org/workspaces/:id         (manager)
 *   GET  /api/org/workspaces/:id/members   (manager or member)
 *   POST /api/org/workspaces/:id/members   {user_ids[]} (manager)
 *   DELETE /api/org/workspaces/:id/members/:uid          (manager)
 *   GET  /api/org/departments/:id/users    (manager — invite picker)
 */

import { dataHeaders } from "./auth";
import type { UserInfo } from "./account";

export interface WorkspaceInfo {
  id: number;
  department_id: number;
  name: string;
  description: string | null;
  created_by: number;
  created_at: string;
  member_count: number;
}

export interface DeptSummary {
  id: number;
  name: string;
  description: string;
  key_count: number;
}

export interface OrgMe {
  user: UserInfo;
  managed_departments: DeptSummary[];
  workspaces: WorkspaceInfo[];
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: { "Content-Type": "application/json", ...dataHeaders(), ...(init?.headers ?? {}) },
  });
  if (!res.ok) {
    let detail = `${res.status} ${res.statusText}`;
    try {
      const body = await res.json();
      if (body?.error) detail = body.error;
    } catch {
      /* keep status line */
    }
    throw new Error(detail);
  }
  return (await res.json()) as T;
}

export async function orgMe(): Promise<OrgMe> {
  return request("/api/org/me");
}

export async function createWorkspace(
  departmentId: number,
  name: string,
  description: string,
): Promise<WorkspaceInfo> {
  const r = await request<{ workspace: WorkspaceInfo }>("/api/org/workspaces", {
    method: "POST",
    body: JSON.stringify({ department_id: departmentId, name, description }),
  });
  return r.workspace;
}

export async function listWorkspaces(departmentId?: number): Promise<WorkspaceInfo[]> {
  const q = departmentId ? `?department_id=${departmentId}` : "";
  const r = await request<{ workspaces: WorkspaceInfo[] }>(`/api/org/workspaces${q}`);
  return r.workspaces ?? [];
}

export async function deleteWorkspace(workspaceId: number): Promise<void> {
  await request(`/api/org/workspaces/${workspaceId}`, { method: "DELETE" });
}

export async function workspaceMembers(workspaceId: number): Promise<UserInfo[]> {
  const r = await request<{ members: UserInfo[] }>(`/api/org/workspaces/${workspaceId}/members`);
  return r.members ?? [];
}

export async function addWorkspaceMembers(workspaceId: number, userIds: number[]): Promise<number> {
  const r = await request<{ added: number }>(`/api/org/workspaces/${workspaceId}/members`, {
    method: "POST",
    body: JSON.stringify({ user_ids: userIds }),
  });
  return r.added ?? 0;
}

export async function removeWorkspaceMember(workspaceId: number, userId: number): Promise<void> {
  await request(`/api/org/workspaces/${workspaceId}/members/${userId}`, { method: "DELETE" });
}

/** Users of a department — the invite picker for managers. */
export async function departmentUsers(departmentId: number): Promise<UserInfo[]> {
  const r = await request<{ users: UserInfo[] }>(`/api/org/departments/${departmentId}/users`);
  return r.users ?? [];
}

// ── manager invitations (V1.2) ─────────────────────────────────────────────

export interface InvitationInfo {
  id: number;
  department_id: number | null;
  code: string;
  created_by: number;
  expires_at: string | null;
  used_by: number | null;
  used_at: string | null;
  created_at: string;
  state: "unused" | "used" | "expired";
}

export async function orgCreateInvitation(
  departmentId: number,
  expiresInDays?: number,
): Promise<InvitationInfo> {
  const r = await request<{ invitation: InvitationInfo }>("/api/org/invitations", {
    method: "POST",
    body: JSON.stringify({ department_id: departmentId, expires_in_days: expiresInDays }),
  });
  return r.invitation;
}

export async function orgListInvitations(): Promise<InvitationInfo[]> {
  const r = await request<{ invitations: InvitationInfo[] }>("/api/org/invitations");
  return r.invitations ?? [];
}
