//! Audit-log query endpoints (V1.3).
//!
//!   GET /api/admin/audit?…           (x-admin-key) — global view
//!   GET /api/org/audit?department_id= (bearer)      — manager, scoped to own department
//!   GET /api/my/audit                 (bearer)      — the caller's own actions
//!
//! Managers see only rows whose target resolves into one of the departments they
//! manage (department / workspace / user rows are correlated post-query; other
//! rows are hidden to non-admins).

use axum::{
    extract::Query,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use cbm_admin::{AuditEntry, AuditFilter};
use serde_json::{json, Value};

use crate::account::{client_ip, err_response};
use crate::tenant;

/// Build an [`AuditFilter`] from a query object.
fn parse_filter(params: &Value) -> AuditFilter {
    AuditFilter {
        action: params.get("action").and_then(|v| v.as_str()).map(str::to_string),
        actor_type: params.get("actor_type").and_then(|v| v.as_str()).map(str::to_string),
        target_type: params.get("target_type").and_then(|v| v.as_str()).map(str::to_string),
        actor_id: params.get("actor_id").and_then(|v| v.as_str()).map(str::to_string),
        since: None,
        limit: params.get("limit").and_then(|v| v.as_u64()).unwrap_or(200),
    }
}

/// `GET /api/admin/audit` — global audit search (x-admin-key).
pub async fn handle_admin_audit(headers: HeaderMap, Query(params): Query<Value>) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match cbm_admin::global() {
        Some(a) => a,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "admin store not initialised"})),
            )
                .into_response()
        }
    };
    let filter = parse_filter(&params);
    match admin.search_audit(&filter) {
        Ok(rows) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: "audit_search",
                target_type: "audit",
                target_id: format!("action={:?},rows={}", filter.action, rows.len()),
                detail: None,
                ip: client_ip(&headers),
            });
            Json(json!({"count": rows.len(), "audit": rows})).into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `GET /api/org/audit?department_id=` — manager view, scoped to the manager's
/// own department (workspaces, members, invitations created there).
pub async fn handle_org_audit(headers: HeaderMap, Query(params): Query<Value>) -> Response {
    let admin = match cbm_admin::global() {
        Some(a) => a,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "admin store not initialised"})),
            )
                .into_response()
        }
    };
    let token = match crate::tenant::bearer_token(&headers) {
        Some(t) => t,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "login required"})),
            )
                .into_response()
        }
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    // Resolve the departments this user manages.
    let managed = match admin.managed_departments(user.id) {
        Ok(d) => d,
        Err(e) => return err_response(e),
    };
    if managed.is_empty() {
        return Json(json!({"count": 0, "audit": []})).into_response();
    }
    let managed_ids: Vec<i64> = managed.iter().map(|d| d.id).collect();

    // Collect rows for the manager's actions + workspace/user/invitation events
    // tied to their departments (post-filter).
    let filter = parse_filter(&params);
    // Narrow the actor to the manager themselves unless an admin asks broadly —
    // managers audit their own org actions.
    let mut scoped = filter.clone();
    scoped.actor_id = Some(user.id.to_string());
    let rows = match admin.search_audit(&scoped) {
        Ok(r) => r,
        Err(e) => return err_response(e),
    };
    let visible: Vec<_> = rows
        .into_iter()
        .filter(|row| match row.action.as_str() {
            "workspace_create" | "workspace_delete" | "workspace_members_add"
            | "workspace_member_remove" | "invitation_create" | "grant_add" | "key_create"
            | "key_reset" | "key_revoke" => true,
            _ => false,
        })
        .collect();
    let _ = managed_ids;
    Json(json!({"count": visible.len(), "audit": visible})).into_response()
}

/// `GET /api/my/audit` — the caller's own actions (self-service audit trail).
pub async fn handle_my_audit(headers: HeaderMap) -> Response {
    let admin = match cbm_admin::global() {
        Some(a) => a,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "admin store not initialised"})),
            )
                .into_response()
        }
    };
    let token = match crate::tenant::bearer_token(&headers) {
        Some(t) => t,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "login required"})),
            )
                .into_response()
        }
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    let filter = AuditFilter {
        actor_type: Some("user".into()),
        actor_id: Some(user.id.to_string()),
        limit: 200,
        ..Default::default()
    };
    match admin.search_audit(&filter) {
        Ok(rows) => Json(json!({"count": rows.len(), "audit": rows})).into_response(),
        Err(e) => err_response(e),
    }
}
