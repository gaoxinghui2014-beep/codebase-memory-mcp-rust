/* Admin API client — department / access-key / project-binding management.
 * All calls require the x-admin-key header (CBM_ADMIN_API_KEY). */

import { adminHeaders } from "./auth";

export interface Department {
  id: number;
  name: string;
  description: string;
  key_count: number;
  created_at: string;
}

export interface AccessKeySummary {
  id: number;
  department_id: number;
  key_prefix: string;
  created_at: string;
  last_used_at: string | null;
  revoked: boolean;
}

export interface ProjectBinding {
  project: string;
  department_id: number;
  root_path: string;
  indexed_at: string | null;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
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

export async function listDepartments(): Promise<Department[]> {
  const r = await request<{ departments: Department[] }>("/api/admin/departments");
  return r.departments ?? [];
}

export async function createDepartment(
  name: string,
  description: string,
): Promise<{ department: Department; access_key: string; warning?: string }> {
  return request("/api/admin/departments", {
    method: "POST",
    body: JSON.stringify({ name, description }),
  });
}

export async function listKeys(departmentId: number): Promise<AccessKeySummary[]> {
  const r = await request<{ keys: AccessKeySummary[] }>(
    `/api/admin/departments/${departmentId}/keys`,
  );
  return r.keys ?? [];
}

export async function resetKey(
  departmentId: number,
): Promise<{ access_key: string; warning?: string }> {
  return request(`/api/admin/departments/${departmentId}/keys/reset`, { method: "POST" });
}

export async function revokeKey(departmentId: number, keyId: number): Promise<void> {
  await request(`/api/admin/departments/${departmentId}/keys/${keyId}/revoke`, {
    method: "POST",
  });
}

export async function listProjectBindings(): Promise<ProjectBinding[]> {
  const r = await request<{ projects: ProjectBinding[] }>("/api/admin/projects");
  return r.projects ?? [];
}

export async function bindProject(project: string, departmentId: number): Promise<void> {
  await request(`/api/admin/projects/${encodeURIComponent(project)}`, {
    method: "PUT",
    body: JSON.stringify({ department_id: departmentId }),
  });
}
