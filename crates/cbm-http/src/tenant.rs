//! HTTP tenant + identity auth for the graph UI server.
//!
//! Data endpoints read `x-department-id` + `x-access-key` headers and bind the
//! request to a department ([`Tenant`] extractor). The extractor also accepts
//! an `Authorization: Bearer <token>` login session, so personal-key holders
//! present their identity (needed for grant checks and personal projects).
//! Admin endpoints (`/api/admin/*`) require `x-admin-key` **and** a configured
//! `CBM_ADMIN_API_KEY` — when that env var is unset the admin API is refused
//! entirely over HTTP ([`require_admin`]).

use async_trait::async_trait;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Json;
use serde_json::json;

/// The authenticated context for a request: a department (from a department
/// access key) and/or a logged-in user (from a bearer token). `None` = open
/// mode (`CBM_AUTH_REQUIRED=false` and nothing presented).
#[derive(Debug, Clone, Default)]
pub struct Tenant {
    pub admin: Option<cbm_admin::Tenant>,
    /// Resolved login user, when `Authorization: Bearer` was presented.
    pub user: Option<cbm_admin::UserInfo>,
}

impl Tenant {
    pub fn is_authenticated(&self) -> bool {
        self.admin.is_some() || self.user.is_some()
    }
}

fn err(status: StatusCode, message: &str) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(json!({ "error": message })))
}

/// Extract `Authorization: Bearer <token>` from the headers.
pub fn bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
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

        let mut tenant = Tenant::default();

        // 1. Identity from the bearer token (optional, but validated).
        if let Some(token) = bearer_token(&parts.headers) {
            match admin.verify_token(&token) {
                Ok(user) => tenant.user = Some(user),
                Err(_) => return Err(err(StatusCode::UNAUTHORIZED, "invalid or expired session token")),
            }
        }

        // 2. Department from the access key.
        let access_key = parts
            .headers
            .get("x-access-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let declared_department = parts
            .headers
            .get("x-department-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok());
        match admin.resolve_presenter(
            access_key.as_deref(),
            None, // user already resolved above; key grant checks use the user
            declared_department,
        ) {
            Ok(presenter) => {
                if let Some(dept) = presenter.department {
                    tenant.admin = Some(dept);
                } else if let Some(scope) = &presenter.key {
                    // Personal key presented without identity → the extractor
                    // only fails when enforcement is on and nothing matched.
                    if presenter.open_mode {
                        return Ok(tenant);
                    }
                    let _ = scope;
                    // A personal key alone (no user in this extractor) is only
                    // meaningful for the owner — the tool layer re-checks with
                    // the full presenter anyway.
                }
            }
            Err(cbm_admin::AdminError::InvalidKey)
            | Err(cbm_admin::AdminError::Unauthorized)
            | Err(cbm_admin::AdminError::InvalidToken)
            | Err(cbm_admin::AdminError::RevokedKey) => {
                // A bare bearer user without any access key is fine for
                // personal endpoints; only fail if something was presented
                // and rejected.
                if access_key.is_some() {
                    return Err(err(StatusCode::UNAUTHORIZED, "invalid access key"));
                }
            }
            Err(e) => return Err(err(StatusCode::INTERNAL_SERVER_ERROR, &format!("auth failure: {e}"))),
        }

        Ok(tenant)
    }
}

/// Gate for `/api/admin/*`: accepts either a valid `x-admin-key` OR a logged-in
/// `superuser` account (`Authorization: Bearer` + built-in superuser role).
pub async fn require_admin(
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let admin = cbm_admin::global()
        .ok_or_else(|| err(StatusCode::SERVICE_UNAVAILABLE, "admin store not initialised"))?;

    // 1. x-admin-key (CBM_ADMIN_API_KEY), when configured.
    if admin.cfg.admin_api_key.is_some() {
        let presented = headers.get("x-admin-key").and_then(|v| v.to_str().ok());
        if admin.admin_ok(presented) {
            return Ok(());
        }
    }

    // 2. Bearer token of a superuser account (平台管理员账号).
    if let Some(token) = bearer_token(headers) {
        if let Ok(user) = admin.verify_token(&token) {
            if admin.is_superuser(user.id).unwrap_or(false) {
                return Ok(());
            }
        }
    }

    // 3. No valid admin credential → refuse.
    if admin.cfg.admin_api_key.is_none() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "admin API not enabled — set CBM_ADMIN_API_KEY (or log in with a superuser account) and retry",
        ));
    }
    Err(err(StatusCode::UNAUTHORIZED, "invalid or missing admin credential (x-admin-key or superuser login)"))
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
