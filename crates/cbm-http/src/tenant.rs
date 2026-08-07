//! HTTP tenant auth for the graph UI server.
//!
//! Data endpoints read `x-department-id` + `x-access-key` headers and bind the
//! request to a department ([`Tenant`] extractor). Admin endpoints
//! (`/api/admin/*`) require `x-admin-key` **and** a configured
//! `CBM_ADMIN_API_KEY` — when that env var is unset the admin API is refused
//! entirely over HTTP ([`require_admin`]).

use async_trait::async_trait;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Json;
use serde_json::json;

/// The authenticated tenant for a request. `None` = open mode
/// (`CBM_AUTH_REQUIRED=false` and no access key presented).
#[derive(Debug, Clone)]
pub struct Tenant {
    pub admin: Option<cbm_admin::Tenant>,
}

fn err(status: StatusCode, message: &str) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(json!({ "error": message })))
}

#[async_trait]
impl<S> FromRequestParts<S> for Tenant
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, Json<serde_json::Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let admin = cbm_admin::global()
            .ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "admin store not initialised"))?;
        let access_key = parts
            .headers
            .get("x-access-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        // The key itself binds the tenant; x-department-id is informational.
        match admin.resolve_tenant(access_key.as_deref()) {
            Ok(Some(t)) => Ok(Tenant { admin: Some(t) }),
            Ok(None) => Ok(Tenant { admin: None }),
            Err(cbm_admin::AdminError::InvalidKey) => {
                Err(err(StatusCode::UNAUTHORIZED, "missing or invalid access key"))
            }
            Err(cbm_admin::AdminError::RevokedKey) => {
                Err(err(StatusCode::UNAUTHORIZED, "access key revoked"))
            }
            Err(e) => Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("auth failure: {e}"),
            )),
        }
    }
}

/// Gate for `/api/admin/*`: requires `x-admin-key` AND `CBM_ADMIN_API_KEY`
/// configured (refused entirely when unconfigured).
pub async fn require_admin(
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let admin = cbm_admin::global()
        .ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "admin store not initialised"))?;
    if admin.cfg.admin_api_key.is_none() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "admin API not enabled — set CBM_ADMIN_API_KEY and restart",
        ));
    }
    let presented = headers.get("x-admin-key").and_then(|v| v.to_str().ok());
    if !admin.admin_ok(presented) {
        return Err(err(StatusCode::UNAUTHORIZED, "invalid or missing x-admin-key"));
    }
    Ok(())
}

/// Whether the request may access `project` under the resolved tenant.
/// Open mode (no tenant) allows everything.
pub fn can_access(tenant: &Tenant, project: &str) -> bool {
    match &tenant.admin {
        Some(t) => cbm_admin::global()
            .map(|a| a.can_access_project(project, t).unwrap_or(false))
            .unwrap_or(false),
        None => true,
    }
}
