//! Registered app clients (V1.4) — external applications that access the
//! versioned REST API (`/api/v1`) with a `cbm_app_` key.
//!
//! An app is scoped by:
//!   - `scopes`: a JSON array of capability strings (graph:read / graph:search
//!     / graph:query / graph:layout);
//!   - `owner_user_id` / `department_id`: the project range the app may see
//!     (owner's personal graphs, or the department's bound graphs).
//!
//! Authorization: [`AdminDb::resolve_app`] validates the key + expiry/revoked
//! state and returns the resolved app + its project scope + scopes. The MCP /
//! HTTP layers then enforce the per-tool scope mapping
//! ([`tool_required_scope`]).

use crate::entities::{app_clients, departments, repositories};
use crate::keys;
use crate::runtime::run_async;
use crate::store::{AdminDb, AdminError, AdminResult, RepoSummary};
use db_compat_sdk::prelude::*;
use db_compat_sdk::types::now_utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{QueryFilter, QueryOrder};
use std::sync::Arc;

/// A registered app (never includes the key hash).
#[derive(Debug, Clone, serde::Serialize)]
pub struct AppInfo {
    pub id: i64,
    pub name: String,
    pub key_prefix: String,
    pub owner_user_id: Option<i64>,
    pub department_id: Option<i64>,
    pub scopes: Vec<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked: bool,
}

/// A resolved app + its visible project range + granted scopes.
#[derive(Debug, Clone)]
pub struct AppScope {
    pub app_id: i64,
    pub owner_user_id: Option<i64>,
    pub department_id: Option<i64>,
    pub projects: Vec<String>,
    pub scopes: Vec<String>,
}

/// The scope a tool requires. Tools without an entry are admin-only and never
/// reachable from `/api/v1`.
pub fn tool_required_scope(tool: &str) -> Option<&'static str> {
    match tool {
        "list_projects" | "index_status" | "get_graph_schema" | "get_architecture" => Some("graph:read"),
        "search_graph" | "search_code" | "get_code_snippet" | "trace_path" => Some("graph:search"),
        "query_graph" => Some("graph:query"),
        _ => None,
    }
}

/// All scope strings the platform recognises.
pub const ALL_SCOPES: &[&str] = &["graph:read", "graph:search", "graph:query"];

impl AdminDb {
    /// Register an app and return the plaintext key (shown exactly once).
    /// `scopes` is validated against [`ALL_SCOPES`]; unknown scopes are rejected.
    pub fn create_app(
        &self,
        name: &str,
        scopes: &[String],
        owner_user_id: Option<i64>,
        department_id: Option<i64>,
    ) -> AdminResult<(AppInfo, String)> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AdminError::Other("app name is required".into()));
        }
        for s in scopes {
            if !ALL_SCOPES.contains(&s.as_str()) {
                return Err(AdminError::Other(format!("unknown scope: {s}")));
            }
        }
        let plain = keys::generate_app_key();
        let prefix = keys::display_prefix(&plain);
        let hash = keys::hash(&plain);
        run_async({
            let client = Arc::clone(&self.client);
            let name = name.to_string();
            let scopes_json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into());
            async move {
                let db = client.connection();
                if let Some(dept) = department_id {
                    departments::Entity::find_by_id(dept)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .ok_or_else(|| AdminError::NotFound(format!("department {dept}")))?;
                }
                let app = app_clients::ActiveModel {
                    name: Set(name),
                    api_key_hash: Set(hash),
                    key_prefix: Set(prefix),
                    owner_user_id: Set(owner_user_id),
                    department_id: Set(department_id),
                    scopes: Set(scopes_json),
                    created_at: Set(now_utc()),
                    last_used_at: Set(None),
                    revoked_at: Set(None),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok::<app_clients::Model, AdminError>(app)
            }
        })
        .map(|m| (to_app_info(m), plain))
    }

    /// All apps (newest first). Hashes omitted.
    pub fn list_apps(&self) -> AdminResult<Vec<AppInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = app_clients::Entity::find()
                    .order_by_desc(app_clients::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(to_app_info).collect())
            }
        })
    }

    /// Revoke an app (no replacement).
    pub fn revoke_app(&self, app_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let Some(app) = app_clients::Entity::find_by_id(app_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                else {
                    return Ok(false);
                };
                let mut active: app_clients::ActiveModel = app.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(true)
            }
        })
    }

    /// Validate a presented `cbm_app_` key and return its scope. Rejects
    /// unknown / revoked keys. Updates `last_used_at` best-effort.
    pub fn resolve_app(&self, presented: &str) -> AdminResult<AppScope> {
        let hash = keys::hash(presented);
        let app = run_async({
            let client = Arc::clone(&self.client);
            let hash = hash.clone();
            async move {
                app_clients::Entity::find()
                    .filter(app_clients::Column::ApiKeyHash.eq(hash))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })?;
        let app = app.ok_or(AdminError::InvalidKey)?;
        if app.revoked_at.is_some() {
            return Err(AdminError::RevokedKey);
        }
        let scopes: Vec<String> = serde_json::from_str(&app.scopes).unwrap_or_default();
        // Project range: owner's personal graphs, or the department's bound graphs.
        let projects = self.app_projects(app.owner_user_id, app.department_id)?;
        // best-effort last_used update
        let id = app.id;
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                if let Some(row) = app_clients::Entity::find_by_id(id)
                    .one(client.connection())
                    .await
                    .ok()
                    .flatten()
                {
                    let mut active: app_clients::ActiveModel = row.into();
                    active.last_used_at = Set(Some(now_utc()));
                    let _ = active.update(client.connection()).await;
                }
            }
        });
        Ok(AppScope {
            app_id: id,
            owner_user_id: app.owner_user_id,
            department_id: app.department_id,
            projects,
            scopes,
        })
    }

    fn app_projects(&self, owner_user_id: Option<i64>, department_id: Option<i64>) -> AdminResult<Vec<String>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let mut q = repositories::Entity::find();
                if let Some(owner) = owner_user_id {
                    q = q.filter(repositories::Column::OwnerUserId.eq(owner));
                } else if let Some(dept) = department_id {
                    q = q.filter(repositories::Column::DepartmentId.eq(dept));
                }
                let rows = q
                    .order_by_asc(repositories::Column::Project)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(|r| r.project).collect())
            }
        })
    }
}

fn to_app_info(m: app_clients::Model) -> AppInfo {
    let scopes: Vec<String> = serde_json::from_str(&m.scopes).unwrap_or_default();
    AppInfo {
        id: m.id,
        name: m.name,
        key_prefix: m.key_prefix,
        owner_user_id: m.owner_user_id,
        department_id: m.department_id,
        scopes,
        created_at: m.created_at.to_string(),
        last_used_at: m.last_used_at.map(|t| t.to_string()),
        revoked: m.revoked_at.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn test_db() -> AdminDb {
        let dir = tempfile::tempdir().expect("tempdir");
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("apps.db").to_string_lossy().replace('\\', "/")
        );
        AdminDb::connect(&Config {
            db_url: url,
            auth_required: true,
            admin_api_key: None,
            self_register: true,
        })
        .expect("connect test db")
    }

    #[test]
    fn app_registration_scope_and_revoke() {
        let db = test_db();
        // Unknown scope rejected.
        assert!(db
            .create_app("bad", &["graph:fly".into()], None, None)
            .is_err());

        // Valid registration → plaintext key + scopes.
        let (app, plain) = db
            .create_app("ci-bot", &["graph:read".into(), "graph:search".into()], None, None)
            .unwrap();
        assert!(plain.starts_with("cbm_app_"));
        assert_eq!(app.scopes, vec!["graph:read", "graph:search"]);

        // Resolve round-trip.
        let scope = db.resolve_app(&plain).unwrap();
        assert_eq!(scope.app_id, app.id);
        assert!(scope.scopes.contains(&"graph:search".to_string()));

        // Tool→scope mapping.
        assert_eq!(tool_required_scope("search_graph"), Some("graph:search"));
        assert_eq!(tool_required_scope("query_graph"), Some("graph:query"));
        assert!(tool_required_scope("admin_create_department").is_none());

        // Revoke → resolve fails.
        assert!(db.revoke_app(app.id).unwrap());
        assert!(matches!(db.resolve_app(&plain), Err(AdminError::RevokedKey)));

        // Listing shows revoked state.
        let listed = db.list_apps().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].revoked);
    }

    #[test]
    fn app_project_range_follows_owner() {
        let db = test_db();
        let owner = db.create_user("dev", "password123", "Dev").unwrap();
        db.register_user_repository(owner.id, "my-graph", "/repo").unwrap();
        db.register_user_repository(owner.id, "second", "/repo2").unwrap();

        let (app, plain) = db
            .create_app("dev-tool", &["graph:read".into()], Some(owner.id), None)
            .unwrap();
        let scope = db.resolve_app(&plain).unwrap();
        assert_eq!(scope.app_id, app.id);
        assert!(scope.projects.contains(&"my-graph".to_string()));
        assert!(scope.projects.contains(&"second".to_string()));
        // Two personal graphs, no others.
        assert_eq!(scope.projects.len(), 2);
    }
}
