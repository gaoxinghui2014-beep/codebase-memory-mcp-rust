//! Login accounts, personal knowledge graphs and key-sharing endpoints.
//!
//!   POST   /api/auth/login             → {token, user, expires_in_days}
//!   POST   /api/auth/logout            (bearer)
//!   GET    /api/auth/me                → {user, roles} (bearer)
//!   POST   /api/auth/change-password   (bearer)
//!   GET    /api/my/projects            (bearer)
//!   GET    /api/my/keys                (bearer)
//!   POST   /api/my/keys                {project_ids} → plaintext key once
//!   POST   /api/my/keys/:id/projects   {project_ids}  (rebind)
//!   GET    /api/my/keys/:id/grants     (owner)
//!   POST   /api/my/keys/:id/grants     {grant_type, target_id}
//!   DELETE /api/my/keys/:id/grants/:gid
//!   POST   /api/my/keys/:id/reset | /revoke
//!   GET    /api/directory              {departments, roles, users} (bearer)
//! Admin (x-admin-key):
//!   POST/GET /api/admin/users, DELETE /api/admin/users/:id
//!   POST/GET /api/admin/roles, DELETE /api/admin/roles/:id
//!   POST /api/admin/users/:id/roles    {role_ids}

use axum::{
    body::Bytes,
    extract::Path,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use cbm_admin::{AdminDb, AdminError, AuditEntry};
use serde_json::{json, Value};

use crate::tenant::{self, bearer_token};

/// Best-effort client IP from `x-forwarded-for` (reverse proxy) — first hop.
pub(crate) fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Convenience: append an audit event for a known user actor.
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

// ── error mapping ──────────────────────────────────────────────────────────

pub(crate) fn admin_status(e: &AdminError) -> StatusCode {
    match e {
        AdminError::InvalidKey
        | AdminError::InvalidToken
        | AdminError::Unauthorized
        | AdminError::RevokedKey
        | AdminError::AdminKeyRequired => StatusCode::UNAUTHORIZED,
        AdminError::ExpiredKey
        | AdminError::AccountPending
        | AdminError::AccountDisabled => StatusCode::FORBIDDEN,
        AdminError::NotFound(_) => StatusCode::NOT_FOUND,
        AdminError::Duplicate => StatusCode::CONFLICT,
        AdminError::NotInitialized => StatusCode::SERVICE_UNAVAILABLE,
        AdminError::Db(_) | AdminError::Other(_) => StatusCode::BAD_REQUEST,
    }
}

pub(crate) fn err_response(e: AdminError) -> Response {
    let status = admin_status(&e);
    (
        status,
        Json(json!({ "error": e.to_string() })),
    )
        .into_response()
}

fn require_bearer(headers: &HeaderMap) -> Result<String, Response> {
    bearer_token(headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "login required — Authorization: Bearer <token>"})),
        )
            .into_response()
    })
}

fn require_global() -> Result<&'static AdminDb, Response> {
    cbm_admin::global().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "admin store not initialised"})),
        )
            .into_response()
    })
}

// ── auth ───────────────────────────────────────────────────────────────────

/// `POST /api/auth/login` — username/password → bearer token.
pub async fn handle_login(headers: HeaderMap, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let username = body.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.login(username, password) {
        Ok((user, token)) => {
            audit_user(admin, user.id, "login_ok", "session", user.id, None, &headers);
            Json(json!({
                "token": token,
                "user": user,
                "expires_in_days": cbm_admin::accounts::SESSION_TTL_DAYS,
            }))
            .into_response()
        }
        Err(AdminError::AccountPending) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "account pending approval — wait for an admin to approve your registration"})),
        )
            .into_response(),
        Err(AdminError::AccountDisabled) => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "account disabled — contact an admin"})),
        )
            .into_response(),
        Err(_) => {
            admin.audit(AuditEntry {
                actor_type: "user",
                actor_id: username.trim().to_string(),
                action: "login_fail",
                target_type: "session",
                target_id: "0".into(),
                detail: None,
                ip: client_ip(&headers),
            });
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "invalid username or password"})),
            )
                .into_response()
        }
    }
}

/// `POST /api/auth/register` — self-service registration (V1.2).
///
/// Body: `{username, password, display_name?, invite_code?}`. With a valid
/// invite code the account is active immediately (optionally into the
/// invitation's department) and a bearer token is issued; without one the
/// account lands as `pending` until an admin approves
/// (when `CBM_SELF_REGISTER=true`, the default).
pub async fn handle_register(headers: HeaderMap, body: Bytes) -> Response {
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let username = body.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let display_name = body.get("display_name").and_then(|v| v.as_str()).unwrap_or("");
    let invite_code = body.get("invite_code").and_then(|v| v.as_str());
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.register(username, password, display_name, invite_code) {
        Ok((user, token)) => {
            admin.audit(AuditEntry {
                actor_type: "user",
                actor_id: user.id.to_string(),
                action: "register",
                target_type: "user",
                target_id: user.id.to_string(),
                detail: Some(json!({"status": user.status, "department_id": user.department_id}).to_string()),
                ip: client_ip(&headers),
            });
            (
                StatusCode::CREATED,
                Json(json!({
                    "user": user,
                    "status": user.status,
                    "token": token,
                    "message": if token.is_some() {
                        "registration complete — welcome!"
                    } else {
                        "registration submitted — waiting for admin approval"
                    },
                })),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `POST /api/auth/logout` — revoke the presented bearer token.
pub async fn handle_logout(headers: HeaderMap) -> Response {
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let token = match require_bearer(&headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    match admin.revoke_token(&token) {
        Ok(()) => Json(json!({"status": "logged_out"})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/auth/me` — current user + roles.
pub async fn handle_me(headers: HeaderMap) -> Response {
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let token = match require_bearer(&headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    match admin.verify_token(&token) {
        Ok(user) => match admin.user_roles(user.id) {
            Ok(roles) => Json(json!({"user": user, "roles": roles})).into_response(),
            Err(e) => err_response(e),
        },
        Err(e) => err_response(e),
    }
}

/// `POST /api/auth/change-password` — old password required; revokes sessions.
pub async fn handle_change_password(headers: HeaderMap, body: Bytes) -> Response {
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let token = match require_bearer(&headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let old = body.get("old_password").and_then(|v| v.as_str()).unwrap_or("");
    let new = body.get("new_password").and_then(|v| v.as_str()).unwrap_or("");
    match admin.verify_token(&token) {
        Ok(user) => match admin.change_password(user.id, old, new) {
            Ok(()) => Json(json!({"status": "changed", "re_login": true})).into_response(),
            Err(AdminError::InvalidKey) => (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "old password is incorrect"})),
            )
                .into_response(),
            Err(e) => err_response(e),
        },
        Err(e) => err_response(e),
    }
}

// ── my resources (bearer required) ─────────────────────────────────────────

/// `GET /api/my/projects` — the user's own knowledge graphs.
pub async fn handle_my_projects(headers: HeaderMap) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.my_projects(user.id) {
        Ok(projects) => Json(json!({"count": projects.len(), "projects": projects})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/my/keys` — the user's personal keys (with bindings + grants).
pub async fn handle_my_keys(headers: HeaderMap) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.list_personal_keys(user.id) {
        Ok(keys) => Json(json!({"count": keys.len(), "keys": keys})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/my/keys` — create a personal key bound to projects.
/// Body: `{project_ids: [...], name?: string}` → plaintext key returned once.
pub async fn handle_create_key(headers: HeaderMap, body: Bytes) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let project_ids: Vec<String> = body
        .get("project_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let expires_in_days = body.get("expires_in_days").and_then(|v| v.as_u64()).map(|d| d as u32);
    if let Some(days) = expires_in_days {
        if days == 0 {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "expires_in_days must be a positive number of days"})),
            )
                .into_response();
        }
    }
    if project_ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "project_ids is required (at least one project)"})),
        )
            .into_response();
    }
    match admin.create_personal_key(user.id, &project_ids, expires_in_days) {
        Ok((key_id, plain)) => {
            audit_user(
                admin,
                user.id,
                "key_create",
                "key",
                key_id,
                Some(json!({"projects": project_ids, "expires_in_days": expires_in_days}).to_string()),
                &headers,
            );
            (
                StatusCode::CREATED,
                Json(json!({
                    "key_id": key_id,
                    "access_key": plain,
                    "warning": "Store this key now — it is shown only once.",
                    "projects": project_ids,
                    "expires_in_days": expires_in_days,
                })),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `POST /api/my/keys/:id/projects` — rebind a personal key's projects.
pub async fn handle_rebind_key(
    headers: HeaderMap,
    Path(key_id): Path<i64>,
    body: Bytes,
) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let project_ids: Vec<String> = body
        .get("project_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    match admin.rebind_key_projects(user.id, key_id, &project_ids) {
        Ok(()) => Json(json!({"status": "updated", "key_id": key_id})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/my/keys/:id/grants` — who a personal key is shared with.
pub async fn handle_list_grants(headers: HeaderMap, Path(key_id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.list_grants(user.id, key_id) {
        Ok(grants) => Json(json!({"count": grants.len(), "grants": grants})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/my/keys/:id/grants` — share the key with a department/role/user.
/// Body: `{grant_type: "department"|"role"|"user", target_id: number}`.
pub async fn handle_add_grant(
    headers: HeaderMap,
    Path(key_id): Path<i64>,
    body: Bytes,
) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let grant_type = body.get("grant_type").and_then(|v| v.as_str()).unwrap_or("");
    let target_id = match body.get("target_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "target_id is required"})),
            )
                .into_response()
        }
    };
    match admin.add_grant(user.id, key_id, grant_type, target_id) {
        Ok(grant) => {
            audit_user(
                admin,
                user.id,
                "grant_add",
                "key",
                key_id,
                Some(json!({"grant_type": grant_type, "target_id": target_id, "grant_id": grant.id}).to_string()),
                &headers,
            );
            (
                StatusCode::CREATED,
                Json(json!({"status": "granted", "grant": grant})),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/my/keys/:id/grants/:gid` — revoke a grant.
pub async fn handle_revoke_grant(
    headers: HeaderMap,
    Path((key_id, grant_id)): Path<(i64, i64)>,
) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.revoke_grant(user.id, key_id, grant_id) {
        Ok(()) => Json(json!({"status": "revoked"})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/my/keys/:id/reset` — revoke old key, issue a new one (same
/// bindings/grants). Returns the plaintext key once.
pub async fn handle_reset_key(headers: HeaderMap, Path(key_id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.reset_personal_key(user.id, key_id) {
        Ok(plain) => {
            audit_user(admin, user.id, "key_reset", "key", key_id, None, &headers);
            Json(json!({
                "access_key": plain,
                "warning": "Store this key now — the old key is revoked immediately.",
            }))
            .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `POST /api/my/keys/:id/revoke` — revoke a personal key.
pub async fn handle_revoke_key(headers: HeaderMap, Path(key_id): Path<i64>) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let user = match admin.verify_token(&token) {
        Ok(u) => u,
        Err(e) => return err_response(e),
    };
    match admin.revoke_personal_key(user.id, key_id) {
        Ok(()) => {
            audit_user(admin, user.id, "key_revoke", "key", key_id, None, &headers);
            Json(json!({"status": "revoked"})).into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `GET /api/directory` — grant targets (departments, roles, users,
/// workspaces).
pub async fn handle_directory(headers: HeaderMap) -> Response {
    let (admin, token) = match authed(&headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if admin.verify_token(&token).is_err() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid or expired session token"})),
        )
            .into_response();
    }
    match admin.directory() {
        Ok(dir) => Json(json!({
            "departments": dir.departments,
            "roles": dir.roles,
            "users": dir.users,
            "workspaces": dir.workspaces,
        }))
        .into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/admin/users/pending` — accounts awaiting approval (V1.2).
pub async fn handle_admin_pending_users(headers: HeaderMap) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.pending_users() {
        Ok(users) => Json(json!({"count": users.len(), "users": users})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/users/:id/status/:action` — approve | reject | disable |
/// enable a user (V1.2, x-admin-key). Disabling/rejecting revokes sessions.
pub async fn handle_admin_user_action(
    headers: HeaderMap,
    Path((user_id, action)): Path<(i64, String)>,
) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let status = match action.as_str() {
        "approve" => "active",
        "reject" => "rejected",
        "disable" => "disabled",
        "enable" => "active",
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": format!("unknown action: {other} (approve|reject|disable|enable)")})),
            )
                .into_response()
        }
    };
    let result = if action == "approve" {
        admin.approve_user(user_id, 0)
    } else {
        admin.set_user_status(user_id, status)
    };
    match result {
        Ok(()) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: match action.as_str() {
                    "approve" => "user_approve",
                    "reject" => "user_reject",
                    "disable" => "user_disable",
                    _ => "user_enable",
                },
                target_type: "user",
                target_id: user_id.to_string(),
                detail: Some(json!({"status": status}).to_string()),
                ip: client_ip(&headers),
            });
            Json(json!({"status": action, "user_id": user_id})).into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `GET /api/admin/invitations` — all registration codes (V1.2, x-admin-key).
pub async fn handle_admin_list_invitations(headers: HeaderMap) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.list_invitations() {
        Ok(invs) => Json(json!({"count": invs.len(), "invitations": invs})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/invitations` — create a code.
/// Body: `{department_id?, expires_in_days?}` (x-admin-key).
pub async fn handle_admin_create_invitation(headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let department_id = body.get("department_id").and_then(|v| v.as_i64());
    let expires_in_days = body.get("expires_in_days").and_then(|v| v.as_u64()).map(|d| d as u32);
    match admin.create_invitation(department_id, expires_in_days, 0) {
        Ok(inv) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: "invitation_create",
                target_type: "invitation",
                target_id: inv.id.to_string(),
                detail: Some(json!({"department_id": inv.department_id, "expires_at": inv.expires_at}).to_string()),
                ip: client_ip(&headers),
            });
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

// ── admin: users & roles (x-admin-key) ─────────────────────────────────────

/// `POST /api/admin/users` — create a login account.
pub async fn handle_admin_create_user(headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let username = body.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let display_name = body.get("display_name").and_then(|v| v.as_str()).unwrap_or("");
    match admin.create_user(username, password, display_name) {
        Ok(user) => (
            StatusCode::CREATED,
            Json(json!({"status": "created", "user": user})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/admin/users` — list accounts.
pub async fn handle_admin_list_users(headers: HeaderMap) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.list_users() {
        Ok(users) => Json(json!({"count": users.len(), "users": users})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/admin/users/:id`
pub async fn handle_admin_delete_user(headers: HeaderMap, Path(user_id): Path<i64>) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.delete_user(user_id) {
        Ok(true) => Json(json!({"status": "deleted", "id": user_id})).into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "user not found"})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/roles` — create a role.
pub async fn handle_admin_create_role(headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let description = body.get("description").and_then(|v| v.as_str()).unwrap_or("");
    match admin.create_role(name, description) {
        Ok(role) => (
            StatusCode::CREATED,
            Json(json!({"status": "created", "role": role})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `GET /api/admin/roles`
pub async fn handle_admin_list_roles(headers: HeaderMap) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.list_roles() {
        Ok(roles) => Json(json!({"count": roles.len(), "roles": roles})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/admin/roles/:id`
pub async fn handle_admin_delete_role(headers: HeaderMap, Path(role_id): Path<i64>) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.delete_role(role_id) {
        Ok(true) => Json(json!({"status": "deleted", "id": role_id})).into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "role not found"})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/users/:id/roles` — replace a user's roles.
pub async fn handle_admin_set_user_roles(
    headers: HeaderMap,
    Path(user_id): Path<i64>,
    body: Bytes,
) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let role_ids: Vec<i64> = body
        .get("role_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    match admin.set_user_roles(user_id, &role_ids) {
        Ok(()) => Json(json!({"status": "updated", "user_id": user_id})).into_response(),
        Err(e) => err_response(e),
    }
}

// ── admin: app clients (V1.4, x-admin-key) ─────────────────────────────────

/// `GET /api/admin/apps` — list registered applications (hashes omitted).
pub async fn handle_admin_list_apps(headers: HeaderMap) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.list_apps() {
        Ok(apps) => Json(json!({"count": apps.len(), "apps": apps})).into_response(),
        Err(e) => err_response(e),
    }
}

/// `POST /api/admin/apps` — register an app and issue its `cbm_app_` key.
/// Body: `{name, scopes[], owner_user_id?, department_id?}`. Plaintext key
/// returned exactly once.
pub async fn handle_admin_create_app(headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let scopes: Vec<String> = body
        .get("scopes")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let owner_user_id = body.get("owner_user_id").and_then(|v| v.as_i64());
    let department_id = body.get("department_id").and_then(|v| v.as_i64());
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "name is required"})),
        )
            .into_response();
    }
    match admin.create_app(name, &scopes, owner_user_id, department_id) {
        Ok((app, plain)) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: "app_create",
                target_type: "app",
                target_id: app.id.to_string(),
                detail: Some(json!({"name": app.name, "scopes": app.scopes}).to_string()),
                ip: client_ip(&headers),
            });
            (
                StatusCode::CREATED,
                Json(json!({
                    "app": app,
                    "api_key": plain,
                    "warning": "Store this key now — it is shown only once."
                })),
            )
                .into_response()
        }
        Err(e) => err_response(e),
    }
}

/// `DELETE /api/admin/apps/:id` — revoke an app's key immediately.
pub async fn handle_admin_revoke_app(headers: HeaderMap, Path(app_id): Path<i64>) -> Response {
    if let Err(e) = tenant::require_admin(&headers).await {
        return e.into_response();
    }
    let admin = match require_global() {
        Ok(a) => a,
        Err(e) => return e,
    };
    match admin.revoke_app(app_id) {
        Ok(true) => {
            admin.audit(AuditEntry {
                actor_type: "admin",
                actor_id: "admin-api".into(),
                action: "app_revoke",
                target_type: "app",
                target_id: app_id.to_string(),
                detail: None,
                ip: client_ip(&headers),
            });
            Json(json!({"status": "revoked", "app_id": app_id})).into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "app not found"})),
        )
            .into_response(),
        Err(e) => err_response(e),
    }
}

// ── helper ─────────────────────────────────────────────────────────────────

fn authed(headers: &HeaderMap) -> Result<(&'static AdminDb, String), Response> {
    let admin = require_global()?;
    let token = require_bearer(headers)?;
    Ok((admin, token))
}
