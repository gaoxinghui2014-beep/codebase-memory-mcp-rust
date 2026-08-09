//! Organization endpoints (V1.1): workspaces & department managers.
//!
//!   GET    /api/org/me                     → {user, managed_departments, workspaces} (bearer)
//!   POST   /api/org/workspaces             {department_id, name, description} (manager)
//!   GET    /api/org/workspaces?department_id=   (manager: all of dept; else own)
//!   GET    /api/org/workspaces/:id         (manager of dept or member)
//!   DELETE /api/org/workspaces/:id         (manager of dept)
//!   GET    /api/org/workspaces/:id/members (manager of dept or member)
//!   POST   /api/org/workspaces/:id/members {user_ids[]} (manager of dept)
//!   DELETE /api/org/workspaces/:id/members/:uid       (manager of dept)
//!   GET    /api/org/departments/:id/users  (manager of dept — invite picker)
//! Admin (x-admin-key):
//!   GET/POST /api/admin/departments/:id/managers      {user_ids[]}
//!   POST /api/admin/users/:id/department   {department_id: number|null}

use axum::{
    body::Bytes,
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use cbm_admin::{AdminDb, AuditEntry};
use serde_json::{json, Value};

use crate::account::{client_ip, err_response};
use crate::tenant;

/// Append an audit event for the acting manager user.
fn audit_user(admin: &AdminDb, user_id: i64, action: &'static str, target_type: &'static str, target_id: i64, detail: Option<String>, headers: &HeaderMap) {
    admin.audit(AuditEntry {
        actor_type: "user",
        actor_id: user_id.to_string(),
        action,
        target_type,
        target_id: target_id.to_string(),
        detail,
        ip: client_ip(headers),
    });
}

// ── helpers ─────────────────────────────────────────────────────────────────

fn authed(headers: &HeaderMap) -> Result<(&'static AdminDb, String), Response> {
    let admin = cbm_admin::global().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "admin store not initialised"})),
        )
            .into_response()
    })?;
    let token = crate::tenant::bearer_token(headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "login required — Authorization: Bearer <token>"})),
        )
            .into_response()
    })?;
    Ok((admin, token))
}

fn current_user(
    admin: &AdminDb,
    token: &str,
) -> Result<cbm_admin::UserInfo, Response> {
    admin
        .verify_token(token)
        .map_err(|e| err_response(e))
}

/// Require the user to be a manager of the department (部门主管).
fn require_manager(
    admin: &AdminDb,
    user_id: i64,
    department_id: i64,
) -> Result<(), Response> {
    match admin.is_department_manager(department_id, user_id) {
        Ok(true) => Ok(()),
        Ok(false) => Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "department manager required"})),
        )
            .into_response()),
        Err(e) => Err(err_response(e)),
    }
}

// ── org / me ────────────────────────────────────────────────────────────────

/// `GET /api/org/me` — the caller's manager view + memberships, for the Org UI.
pub async fn handle_org_me(headers: HeaderMap) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let managed = match admin.managed_departments(user.id) {
        Ok(d) => d,
        Err(e) => return err_response(e),
    };
    let workspaces = match admin.user_workspaces(user.id) {
        Ok(w) => w,
        Err(e) => return err_response(e),
    };
    Json(json!({
        "user": user,
        "managed_departments": managed,
        "workspaces": workspaces,
    }))
    .into_response()
}

// ── workspaces ──────────────────────────────────────────────────────────────

/// `POST /api/org/workspaces` — create a workspace under a department the
/// caller manages. Body: `{department_id, name, description?}`.
pub async fn handle_create_workspace(headers: HeaderMap, body: Bytes) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let department_id = match body.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "department_id is required"})),
            )
                .into_response()
        }
    };
    if let Err(e) = require_manager(admin, user.id, department_id) {
        return e;
    }
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let description = body.get("description").and_then(|v| v.as_str()).unwrap_or("");
    match admin.create_workspace(department_id, name, description, user.id) {
        Ok(ws) => {
            audit_user(
                admin,
                user.id,
                "workspace_create",
                "workspace",
                ws.id,
                Some(json!({"department_id": department_id, "name": ws.name}).to_string()),
                &headers,
            );
            (
                StatusCode::CREATED,
                Json(json!({"status": "created", "workspace": ws})),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `GET /api/org/workspaces?department_id=` — manager sees all workspaces of
/// the department; everyone else sees only their own memberships.
pub async fn handle_list_workspaces(headers: HeaderMap, Query(params): Query<Value>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let department_id = params.get("department_id").and_then(|v| v.as_i64());
    let result = match department_id {
        Some(dept) => match admin.is_department_manager(dept, user.id) {
            Ok(true) => admin.list_workspaces(Some(dept)),
            Ok(false) => admin.user_workspaces(user.id),
            Err(e) => Err(e),
        },
        None => admin.user_workspaces(user.id),
    };
    match result {
        Ok(workspaces) => Json(json!({"count": workspaces.len(), "workspaces": workspaces})).into_response(),
        Err(e) => err_response(e),
    }
}

/// The workspace's department, or a 404 response.
fn workspace_department(
    admin: &AdminDb,
    workspace_id: i64,
) -> Result<i64, Response> {
    match admin.workspace_detail(workspace_id) {
        Ok(ws) => Ok(ws.department_id),
        Err(e) => Err(err_response(e)),
    }
}

/// `GET /api/org/workspaces/:id` — detail (manager of dept or member).
pub async fn handle_workspace_detail(headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let dept = match workspace_department(admin, id) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let is_mgr = admin.is_department_manager(dept, user.id).unwrap_or(false);
    let is_member = admin.is_workspace_member(id, user.id).unwrap_or(false);
    if !is_mgr && !is_member {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "not a member of this workspace"})),
        )
            .into_response();
    }
    match admin.workspace_detail(id) {
        Ok(ws) => Json(json!({"workspace": ws})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/org/workspaces/:id` — manager of the workspace's department.
pub async fn handle_delete_workspace(headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let dept = match workspace_department(admin, id) {
        Ok(d) => d,
        Err(e) => return e,
    };
    if let Err(e) = require_manager(admin, user.id, dept) {
        return e;
    }
    match admin.delete_workspace(id) {
        Ok(true) => {
            audit_user(admin, user.id, "workspace_delete", "workspace", id, None, &headers);
            Json(json!({"status": "deleted", "id": id})).into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "workspace not found"})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/org/workspaces/:id/members` — manager of dept or member.
pub async fn handle_workspace_members(headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let dept = match workspace_department(admin, id) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let is_mgr = admin.is_department_manager(dept, user.id).unwrap_or(false);
    let is_member = admin.is_workspace_member(id, user.id).unwrap_or(false);
    if !is_mgr && !is_member {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "not a member of this workspace"})),
        )
            .into_response();
    }
    match admin.list_workspace_members(id) {
        Ok(members) => Json(json!({"count": members.len(), "members": members})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/org/workspaces/:id/members` — invite users (manager of dept).
/// Body: `{user_ids: number[]}`. Same-department enforced server-side.
pub async fn handle_add_workspace_members(
    headers: HeaderMap,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let dept = match workspace_department(admin, id) {
        Ok(d) => d,
        Err(e) => return e,
    };
    if let Err(e) = require_manager(admin, user.id, dept) {
        return e;
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let user_ids: Vec<i64> = body
        .get("user_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    if user_ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "user_ids is required"})),
        )
            .into_response();
    }
    match admin.add_workspace_members(id, &user_ids, user.id) {
        Ok(added) => {
            audit_user(
                admin,
                user.id,
                "workspace_members_add",
                "workspace",
                id,
                Some(json!({"added": added, "user_ids": user_ids}).to_string()),
                &headers,
            );
            Json(json!({"status": "added", "added": added})).into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/org/workspaces/:id/members/:uid` — manager of dept.
pub async fn handle_remove_workspace_member(
    headers: HeaderMap,
    Path((id, uid)): Path<(i64, i64)>,
) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let dept = match workspace_department(admin, id) {
        Ok(d) => d,
        Err(e) => return e,
    };
    if let Err(e) = require_manager(admin, user.id, dept) {
        return e;
    }
    match admin.remove_workspace_member(id, uid) {
        Ok(true) => {
            audit_user(admin, user.id, "workspace_member_remove", "workspace", id, Some(json!({"user_id": uid}).to_string()), &headers);
            Json(json!({"status": "removed", "user_id": uid})).into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "membership not found"})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/org/departments/:id/users` — users of a department (manager
/// view, for the invite picker).
pub async fn handle_department_users(headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    if let Err(e) = require_manager(admin, user.id, id) {
        return e;
    }
    let users = match admin.list_users() {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    let members: Vec<_> = users.into_iter().filter(|u| u.department_id == Some(id)).collect();
    Json(json!({"count": members.len(), "users": members})).into_response()
}

// ── manager invitations (V1.2) ─────────────────────────────────────────────

/// `GET /api/org/invitations` — registration codes for the departments the
/// caller manages.
pub async fn handle_org_list_invitations(headers: HeaderMap) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let managed = match admin.managed_departments(user.id) {
        Ok(d) => d,
        Err(e) => return err_response(e),
    };
    if managed.is_empty() {
        return Json(json!({"count": 0, "invitations": []})).into_response();
    }
    let ids: Vec<i64> = managed.iter().map(|d| d.id).collect();
    let all = match admin.list_invitations() {
        Ok(i) => i,
        Err(e) => return err_response(e),
    };
    let mine: Vec<_> = all
        .into_iter()
        .filter(|i| i.department_id.is_some_and(|d| ids.contains(&d)))
        .collect();
    Json(json!({"count": mine.len(), "invitations": mine})).into_response()
}

/// `POST /api/org/invitations` — create a registration code for a department
/// the caller manages. Body: `{department_id, expires_in_days?}`.
pub async fn handle_org_create_invitation(headers: HeaderMap, body: Bytes) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match current_user(admin, &token) {
        Ok(u) => u,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let department_id = match body.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "department_id is required"})),
            )
                .into_response()
        }
    };
    if let Err(e) = require_manager(admin, user.id, department_id) {
        return e;
    }
    let expires_in_days = body.get("expires_in_days").and_then(|v| v.as_u64()).map(|d| d as u32);
    match admin.create_invitation(Some(department_id), expires_in_days, user.id) {
        Ok(inv) => {
            audit_user(
                admin,
                user.id,
                "invitation_create",
                "invitation",
                inv.id,
                Some(json!({"department_id": department_id}).to_string()),
                &headers,
            );
            (
                StatusCode::CREATED,
                Json(json!({
                    "status": "created",
                    "invitation": inv,
                    "message": "Share this code with the invitee — it is single-use."
                })),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

// ── admin: department managers & user departments ───────────────────────────

/// `GET /api/admin/departments/:id/managers` (x-admin-key).
pub async fn handle_admin_department_managers(headers: HeaderMap, Path(id): Path<i64>) -> Response {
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
    match admin.department_managers(id) {
        Ok(managers) => Json(json!({"count": managers.len(), "managers": managers})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/departments/:id/managers` — replace the manager set.
/// Body: `{user_ids: number[]}` (x-admin-key).
pub async fn handle_admin_set_department_managers(
    headers: HeaderMap,
    Path(id): Path<i64>,
    body: Bytes,
) -> Response {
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
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let user_ids: Vec<i64> = body
        .get("user_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    match admin.set_department_managers(id, &user_ids, 0) {
        Ok(()) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: "department_set_managers",
                target_type: "department",
                target_id: id.to_string(),
                detail: Some(json!({"user_ids": user_ids}).to_string()),
                ip: client_ip(&headers),
            });
            Json(json!({"status": "updated", "department_id": id})).into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/users/:id/department` — assign/clear a user's department.
/// Body: `{department_id: number|null}` (x-admin-key).
pub async fn handle_admin_set_user_department(
    headers: HeaderMap,
    Path(user_id): Path<i64>,
    body: Bytes,
) -> Response {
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
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let department_id = match body.get("department_id") {
        Some(Value::Null) | None => None,
        Some(v) => v.as_i64(),
    };
    match admin.set_user_department(user_id, department_id) {
        Ok(()) => Json(json!({
            "status": "updated",
            "user_id": user_id,
            "department_id": department_id
        }))
        .into_response(),
        Err(e) => err_response(e),
    }
}
