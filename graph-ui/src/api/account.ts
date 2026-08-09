/* Account API client — login, personal keys, grants, directory, admin
 * user/role management. */

import { adminHeaders, dataHeaders } from "./auth";
import type { WorkspaceInfo } from "./org";

export interface UserInfo {
  id: number;
  username: string;
  display_name: string;
  department_id: number | null;
  /** "pending" | "active" | "disabled" | "rejected" */
  status: string;
  created_at?: string;
}

export interface InvitationInfo {
  id: number;
  department_id: number | null;
  code: string;
  created_by: number;
  expires_at: string | null;
  used_by: number | null;
  used_at: string | null;
  created_at: string;
  /** "unused" | "used" | "expired" */
  state: string;
}

export interface RoleInfo {
  id: number;
  name: string;
  description: string;
}

export interface GrantInfo {
  id: number;
  access_key_id: number;
  grant_type: "department" | "role" | "user" | "workspace";
  target_id: number;
  granted_by: number;
  created_at: string;
}

export interface PersonalKey {
  id: number;
  key_prefix: string;
  created_at: string;
  last_used_at: string | null;
  revoked: boolean;
  /** RFC 3339 expiry; null = never expires. */
  expires_at: string | null;
  projects: string[];
  grants: GrantInfo[];
}

export interface Directory {
  departments: { id: number; name: string; description: string; key_count: number }[];
  roles: RoleInfo[];
  users: UserInfo[];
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

async function adminRequest<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: { "Content-Type": "application/json", ...adminHeaders(), ...(init?.headers ?? {}) },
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

// ── auth ───────────────────────────────────────────────────────────────────

export async function login(
  username: string,
  password: string,
): Promise<{ token: string; user: UserInfo; expires_in_days: number }> {
  const res = await fetch("/api/auth/login", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ username, password }),
  });
  if (!res.ok) {
    let detail = `${res.status} ${res.statusText}`;
    try {
      const body = await res.json();
      if (body?.error) detail = body.error;
    } catch {
      /* ignore */
    }
    throw new Error(detail);
  }
  return (await res.json()) as { token: string; user: UserInfo; expires_in_days: number };
}

export async function me(): Promise<{ user: UserInfo; roles: RoleInfo[] }> {
  return request("/api/auth/me");
}

export async function logout(): Promise<void> {
  await request("/api/auth/logout", { method: "POST" });
}

/** Self-service registration (V1.2). With an invite code the account is
 * active immediately (token issued); without one it lands as pending. */
export async function register(
  username: string,
  password: string,
  displayName: string,
  inviteCode?: string,
): Promise<{ user: UserInfo; status: string; token: string | null; message: string }> {
  const res = await fetch("/api/auth/register", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ username, password, display_name: displayName, invite_code: inviteCode }),
  });
  if (!res.ok) {
    let detail = `${res.status} ${res.statusText}`;
    try {
      const body = await res.json();
      if (body?.error) detail = body.error;
    } catch {
      /* ignore */
    }
    throw new Error(detail);
  }
  return (await res.json()) as { user: UserInfo; status: string; token: string | null; message: string };
}

export async function changePassword(oldPassword: string, newPassword: string): Promise<void> {
  await request("/api/auth/change-password", {
    method: "POST",
    body: JSON.stringify({ old_password: oldPassword, new_password: newPassword }),
  });
}

// ── my resources ───────────────────────────────────────────────────────────

export async function myProjects(): Promise<
  { project: string; department_id: number | null; root_path: string }[]
> {
  const r = await request<{ projects: { project: string; department_id: number | null; root_path: string }[] }>(
    "/api/my/projects",
  );
  return r.projects ?? [];
}

export async function myKeys(): Promise<PersonalKey[]> {
  const r = await request<{ keys: PersonalKey[] }>("/api/my/keys");
  return r.keys ?? [];
}

export async function createKey(
  projectIds: string[],
  expiresInDays?: number,
): Promise<{ key_id: number; access_key: string }> {
  return request("/api/my/keys", {
    method: "POST",
    body: JSON.stringify({ project_ids: projectIds, expires_in_days: expiresInDays }),
  });
}

export async function rebindKey(keyId: number, projectIds: string[]): Promise<void> {
  await request(`/api/my/keys/${keyId}/projects`, {
    method: "POST",
    body: JSON.stringify({ project_ids: projectIds }),
  });
}

export async function addGrant(
  keyId: number,
  grantType: "department" | "role" | "user" | "workspace",
  targetId: number,
): Promise<GrantInfo> {
  const r = await request<{ grant: GrantInfo }>(`/api/my/keys/${keyId}/grants`, {
    method: "POST",
    body: JSON.stringify({ grant_type: grantType, target_id: targetId }),
  });
  return r.grant;
}

export async function revokeGrant(keyId: number, grantId: number): Promise<void> {
  await request(`/api/my/keys/${keyId}/grants/${grantId}`, { method: "DELETE" });
}

export async function resetKey(keyId: number): Promise<{ access_key: string }> {
  return request(`/api/my/keys/${keyId}/reset`, { method: "POST" });
}

export async function revokeKey(keyId: number): Promise<void> {
  await request(`/api/my/keys/${keyId}/revoke`, { method: "POST" });
}

export async function directory(): Promise<Directory> {
  return request("/api/directory");
}

// ── admin: users & roles ───────────────────────────────────────────────────

export async function adminCreateUser(
  username: string,
  password: string,
  displayName: string,
): Promise<UserInfo> {
  const r = await adminRequest<{ user: UserInfo }>("/api/admin/users", {
    method: "POST",
    body: JSON.stringify({ username, password, display_name: displayName }),
  });
  return r.user;
}

export async function adminListUsers(): Promise<UserInfo[]> {
  const r = await adminRequest<{ users: UserInfo[] }>("/api/admin/users");
  return r.users ?? [];
}

export async function adminDeleteUser(userId: number): Promise<void> {
  await adminRequest(`/api/admin/users/${userId}`, { method: "DELETE" });
}

export async function adminCreateRole(name: string, description: string): Promise<RoleInfo> {
  const r = await adminRequest<{ role: RoleInfo }>("/api/admin/roles", {
    method: "POST",
    body: JSON.stringify({ name, description }),
  });
  return r.role;
}

export async function adminListRoles(): Promise<RoleInfo[]> {
  const r = await adminRequest<{ roles: RoleInfo[] }>("/api/admin/roles");
  return r.roles ?? [];
}

export async function adminDeleteRole(roleId: number): Promise<void> {
  await adminRequest(`/api/admin/roles/${roleId}`, { method: "DELETE" });
}

export async function adminSetUserRoles(userId: number, roleIds: number[]): Promise<void> {
  await adminRequest(`/api/admin/users/${userId}/roles`, {
    method: "POST",
    body: JSON.stringify({ role_ids: roleIds }),
  });
}

// ── admin: registration governance (V1.2) ─────────────────────────────────

export async function adminPendingUsers(): Promise<UserInfo[]> {
  const r = await adminRequest<{ users: UserInfo[] }>("/api/admin/users/pending");
  return r.users ?? [];
}

export async function adminUserAction(
  userId: number,
  action: "approve" | "reject" | "disable" | "enable",
): Promise<void> {
  await adminRequest(`/api/admin/users/${userId}/status/${action}`, { method: "POST" });
}

export async function adminCreateInvitation(
  departmentId?: number,
  expiresInDays?: number,
): Promise<InvitationInfo> {
  const r = await adminRequest<{ invitation: InvitationInfo }>("/api/admin/invitations", {
    method: "POST",
    body: JSON.stringify({ department_id: departmentId, expires_in_days: expiresInDays }),
  });
  return r.invitation;
}

export async function adminListInvitations(): Promise<InvitationInfo[]> {
  const r = await adminRequest<{ invitations: InvitationInfo[] }>("/api/admin/invitations");
  return r.invitations ?? [];
}
