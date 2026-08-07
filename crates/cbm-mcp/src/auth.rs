//! Department auth for MCP tool dispatch.
//!
//! Every data tool call carries an `access_key` (injected by clients such as
//! auto-sphere-agent-app). [`resolve_tenant`] validates it against the admin
//! store and returns the bound department; project-scoped tools then check the
//! project belongs to that department ([`check_project_access`]).
//!
//! Admin tools are the exception: they *manage* tenants and are gated by
//! `CBM_ADMIN_API_KEY` when configured ([`check_admin`]).

use crate::result::ToolResult;
use cbm_admin::{AdminDb, AdminError, Tenant};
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

/// Extract `access_key` from the args, validate it and return the tenant.
///
/// Returns `(tenant, args_without_access_key)`. Under `CBM_AUTH_REQUIRED=true`
/// (default) a missing/invalid key is rejected; in open mode `None` means the
/// call runs without a department bound.
pub fn resolve_tenant(
    admin: &AdminDb,
    args: &Value,
) -> Result<(Option<Tenant>, Value), ToolResult> {
    let key = args
        .get("access_key")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let mut clean = args.clone();
    if let Some(obj) = clean.as_object_mut() {
        obj.remove("access_key");
    }

    match admin.resolve_tenant(key.as_deref()) {
        Ok(tenant) => Ok((tenant, clean)),
        Err(AdminError::InvalidKey) => Err(unauthorized_error(
            "missing or invalid access_key — obtain one via admin_create_department \
             (or the graph-ui Access tab)",
        )),
        Err(AdminError::RevokedKey) => Err(unauthorized_error(
            "access_key has been revoked — ask an admin to issue a new one",
        )),
        Err(AdminError::NotInitialized) => Err(not_initialized_error()),
        Err(e) => Err(ToolResult::err(
            json!({"error": "auth failure", "detail": e.to_string()}).to_string(),
        )),
    }
}

/// Reject if the project is not bound to the tenant's department.
pub fn check_project_access(
    admin: &AdminDb,
    tenant: &Tenant,
    project: &str,
) -> Result<(), ToolResult> {
    match admin.can_access_project(project, tenant) {
        Ok(true) => Ok(()),
        Ok(false) => Err(unauthorized_error(&format!(
            "project '{project}' is not bound to your department (department {}) — \
             ask an admin to bind it via admin_bind_project",
            tenant.department_id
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
