//! Presenter auth for MCP tool dispatch.
//!
//! Every data tool call carries an `access_key` (and optionally a `user_token`
//! bearer session). [`resolve_presenter`] validates them against the admin
//! store and returns the caller's identity + key scope; project-scoped tools
//! then check the project is visible to that presenter
//! ([`check_project_access`]).
//!
//! Admin tools are the exception: they *manage* tenants and are gated by
//! `CBM_ADMIN_API_KEY` when configured ([`check_admin`]).

use crate::result::ToolResult;
use cbm_admin::{AdminDb, AdminError, Presenter};
use serde_json::{json, Value};

/// Standard "unauthorized" tool result.
pub fn unauthorized_error(detail: &str) -> ToolResult {
    ToolResult::err(
        json!({
            "error": "unauthorized",
            "detail": detail,
        })
        .to_string(),
    )
}

/// Tool result when the admin store was never initialised.
pub fn not_initialized_error() -> ToolResult {
    ToolResult::err(
        json!({
            "error": "admin store not initialised",
            "detail": "codebase-memory cannot verify department access keys. \
                       Ensure CBM_DB_URL points at a writable database (default: \
                       sqlite cbm_admin.db in the cache dir) and restart.",
        })
        .to_string(),
    )
}

/// Extract `access_key` + `user_token` from the args, validate them and
/// resolve the presenter.
///
/// Returns `(presenter, args_without_auth_fields)`. Under `CBM_AUTH_REQUIRED`
/// (default) a missing key is rejected; in open mode a bare call is allowed.
pub fn resolve_presenter(
    admin: &AdminDb,
    args: &Value,
    declared_department: Option<i64>,
) -> Result<(Presenter, Value), ToolResult> {
    let access_key = args
        .get("access_key")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let user_token = args
        .get("user_token")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let mut clean = args.clone();
    if let Some(obj) = clean.as_object_mut() {
        obj.remove("access_key");
        obj.remove("user_token");
    }

    match admin.resolve_presenter(access_key.as_deref(), user_token.as_deref(), declared_department)
    {
        Ok(presenter) => Ok((presenter, clean)),
        Err(AdminError::InvalidKey) => Err(unauthorized_error(
            "missing or invalid access_key (or a personal key used without logging in) — \
             obtain one via your key management page, or ask an admin",
        )),
        Err(AdminError::InvalidToken) => Err(unauthorized_error(
            "invalid or expired session token (user_token) — log in again",
        )),
        Err(AdminError::RevokedKey) => Err(unauthorized_error(
            "access_key has been revoked — ask its owner to issue a new one",
        )),
        Err(AdminError::ExpiredKey) => Err(unauthorized_error(
            "access_key has expired — ask its owner to rotate/issue a new one",
        )),
        Err(AdminError::Unauthorized) => Err(unauthorized_error(
            "this access_key is not authorized for you — ask its owner to share it \
             (grant to your department / role / user)",
        )),
        Err(AdminError::NotInitialized) => Err(not_initialized_error()),
        Err(e) => Err(ToolResult::err(
            json!({"error": "auth failure", "detail": e.to_string()}).to_string(),
        )),
    }
}

/// Reject if the project is not visible to the presenter (personal-key scope
/// or department binding).
pub fn check_project_access(
    admin: &AdminDb,
    presenter: &Presenter,
    project: &str,
) -> Result<(), ToolResult> {
    match admin.authorize_project(presenter, project) {
        Ok(()) => Ok(()),
        Err(AdminError::Unauthorized) => Err(unauthorized_error(&format!(
            "project '{project}' is not accessible with the presented access_key \
             (not in the key's bound projects / not in your department) — ask the key owner \
             to bind it or share it with you"
        ))),
        Err(e) => Err(ToolResult::err(
            json!({"error": "project access check failed", "detail": e.to_string()}).to_string(),
        )),
    }
}

/// Admin gate: when `CBM_ADMIN_API_KEY` is configured, the caller must present
/// it as the `admin_key` argument. When unset, local callers (stdio/CLI) are
/// trusted; the HTTP layer refuses admin operations without `x-admin-key`
/// regardless.
pub fn check_admin(admin: &AdminDb, args: &Value) -> Result<(), ToolResult> {
    if admin.cfg.admin_api_key.is_some() {
        let presented = args.get("admin_key").and_then(|v| v.as_str());
        if !admin.admin_ok(presented) {
            return Err(unauthorized_error(
                "admin key required (CBM_ADMIN_API_KEY) — pass it as the admin_key argument",
            ));
        }
    }
    Ok(())
}
