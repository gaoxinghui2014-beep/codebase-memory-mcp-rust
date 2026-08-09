/* Audit API client (V1.3). */
import { adminHeaders, dataHeaders } from "./auth";

export interface AuditLogInfo {
  id: number;
  actor_type: string;
  actor_id: string;
  action: string;
  target_type: string;
  target_id: string;
  detail: string | null;
  ip: string | null;
  created_at: string;
}

export interface AuditFilter {
  action?: string;
  actor_type?: string;
  target_type?: string;
  limit?: number;
}

function toQuery(f: AuditFilter): string {
  const p = new URLSearchParams();
  if (f.action) p.set("action", f.action);
  if (f.actor_type) p.set("actor_type", f.actor_type);
  if (f.target_type) p.set("target_type", f.target_type);
  if (f.limit) p.set("limit", String(f.limit));
  const s = p.toString();
  return s ? `?${s}` : "";
}

async function fetchAudit(path: string, useAdmin: boolean): Promise<AuditLogInfo[]> {
  const res = await fetch(path, {
    headers: {
      "Content-Type": "application/json",
      ...(useAdmin ? adminHeaders() : dataHeaders()),
    },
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
  const data = (await res.json()) as { audit: AuditLogInfo[] };
  return data.audit ?? [];
}

/** Global admin audit search (x-admin-key). */
export async function adminAudit(filter: AuditFilter): Promise<AuditLogInfo[]> {
  return fetchAudit(`/api/admin/audit${toQuery(filter)}`, true);
}

/** Manager-scoped audit (the caller's own org actions). */
export async function orgAudit(): Promise<AuditLogInfo[]> {
  return fetchAudit(`/api/org/audit`, false);
}

/** The caller's own audit trail. */
export async function myAudit(): Promise<AuditLogInfo[]> {
  return fetchAudit(`/api/my/audit`, false);
}
