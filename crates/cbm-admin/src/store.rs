//! `AdminDb` — synchronous facade over the sea-orm admin store.
//!
//! All public methods are **sync** (safe for the MCP/CLI/HTTP layers) and run
//! the actual async sea-orm work on the dedicated executor thread
//! ([`crate::runtime::run_async`]). An in-process auth cache avoids a DB hit on
//! every tool call; reset/revoke invalidate the affected entries immediately.

use crate::entities::{access_keys, departments, repositories};
use crate::keys;
use crate::runtime::run_async;
use crate::Config;
use db_compat_sdk::prelude::*;
use db_compat_sdk::{DatabaseClient, SdkError};
use sea_orm::ActiveValue::Set;
use sea_orm::{QueryFilter, QueryOrder};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Authenticated department context resolved from an access key.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tenant {
    pub department_id: i64,
    pub department_name: String,
}

/// Errors surfaced by the admin store (mapped to tool/HTTP errors by callers).
#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid access key")]
    InvalidKey,
    #[error("access key revoked")]
    RevokedKey,
    #[error("name already exists")]
    Duplicate,
    #[error("admin key required")]
    Unauthorized,
    #[error("admin store not initialised")]
    NotInitialized,
    #[error("database error: {0}")]
    Db(String),
}

pub type AdminResult<T> = Result<T, AdminError>;

impl From<SdkError> for AdminError {
    fn from(e: SdkError) -> Self {
        AdminError::Db(e.to_string())
    }
}

/// Department summary for admin listings (key_count included).
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeptSummary {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub key_count: u64,
    pub created_at: DateTimeWithTimeZone,
}

/// Access-key summary (never includes the hash / plaintext).
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeySummary {
    pub id: i64,
    pub department_id: i64,
    pub key_prefix: String,
    pub created_at: DateTimeWithTimeZone,
    pub last_used_at: Option<DateTimeWithTimeZone>,
    pub revoked: bool,
}

/// Repository (project→department) summary.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RepoSummary {
    pub project: String,
    pub department_id: i64,
    pub root_path: String,
    pub indexed_at: Option<DateTimeWithTimeZone>,
}

struct CachedTenant {
    tenant: Tenant,
    expires_at: Instant,
}

/// Auth-cache TTL: short enough that revocations propagate quickly, long
/// enough that the hot tool path rarely touches the DB.
const AUTH_CACHE_TTL: Duration = Duration::from_secs(60);

/// Process-wide admin DB facade.
#[derive(Clone)]
pub struct AdminDb {
    client: Arc<DatabaseClient>,
    /// key_hash → cached tenant.
    auth_cache: Arc<Mutex<HashMap<String, CachedTenant>>>,
    /// Effective env config (auth enforcement + admin key).
    pub cfg: Arc<Config>,
}

impl AdminDb {
    /// Connect (async, via the executor) and ensure the schema exists.
    pub fn connect(cfg: &Config) -> AdminResult<Self> {
        ensure_sqlite_parent_dir(&cfg.db_url)?;
        let client = run_async({
            let url = cfg.db_url.clone();
            async move {
                DatabaseClient::connect(db_compat_sdk::DatabaseConfig {
                    database_url: url,
                    ..Default::default()
                })
                .await
            }
        })
        .map_err(AdminError::from)?;
        let db = AdminDb {
            client: Arc::new(client),
            auth_cache: Arc::new(Mutex::new(HashMap::new())),
            cfg: Arc::new(cfg.clone()),
        };
        db.ensure_schema()?;
        Ok(db)
    }

    /// Idempotent schema creation (sqlite/mysql/pg compatible).
    fn ensure_schema(&self) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let db_type = client.database_type();
                let backend = db.get_database_backend();
                let schema = sea_orm::Schema::new(backend);

                for table in ["departments", "access_keys", "repositories"] {
                    if db_compat_sdk::migration::table_exists(db, db_type, table)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        continue;
                    }
                    let stmt = match table {
                        "departments" => schema.create_table_from_entity(departments::Entity),
                        "access_keys" => schema.create_table_from_entity(access_keys::Entity),
                        _ => schema.create_table_from_entity(repositories::Entity),
                    };
                    db.execute(backend.build(&stmt))
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok::<(), AdminError>(())
            }
        })
    }

    // ── tenant auth ────────────────────────────────────────────────────────

    /// Resolve a presented access key to a tenant.
    ///
    /// Under `auth_required` a missing key is rejected; otherwise `None` means
    /// "open mode" (no tenant bound).
    pub fn resolve_tenant(&self, access_key: Option<&str>) -> AdminResult<Option<Tenant>> {
        match access_key {
            Some(key) if !key.trim().is_empty() => Ok(Some(self.authenticate(key)?)),
            _ if self.cfg.auth_required => Err(AdminError::InvalidKey),
            _ => Ok(None),
        }
    }

    /// Validate a key against the DB (cache-aware), updating `last_used_at`
    /// best-effort. Rejected if revoked.
    pub fn authenticate(&self, presented: &str) -> AdminResult<Tenant> {
        let presented_hash = keys::hash(presented);

        // 1. Cache hit (still fresh) → done.
        {
            let cache = self.auth_cache.lock().expect("auth cache lock");
            if let Some(entry) = cache.get(&presented_hash) {
                if entry.expires_at > Instant::now() {
                    return Ok(entry.tenant.clone());
                }
            }
        }

        // 2. DB lookup.
        let found = run_async({
            let client = Arc::clone(&self.client);
            let presented_hash = presented_hash.clone();
            async move {
                access_keys::Entity::find()
                    .filter(access_keys::Column::KeyHash.eq(&presented_hash))
                    .one(client.connection())
                    .await
            }
        })
        .map_err(|e| AdminError::Db(e.to_string()))?;

        let key = found.ok_or(AdminError::InvalidKey)?;
        if key.revoked_at.is_some() {
            return Err(AdminError::RevokedKey);
        }

        let dept = run_async({
            let client = Arc::clone(&self.client);
            async move {
                departments::Entity::find_by_id(key.department_id)
                    .one(client.connection())
                    .await
            }
        })
        .map_err(|e| AdminError::Db(e.to_string()))?
        .ok_or_else(|| AdminError::NotFound(format!("department {}", key.department_id)))?;

        // 3. Best-effort last_used update.
        run_async({
            let client = Arc::clone(&self.client);
            let mut active: access_keys::ActiveModel = key.into();
            active.last_used_at = Set(Some(now_utc()));
            async move {
                let _ = active.update(client.connection()).await;
            }
        });

        let tenant = Tenant {
            department_id: dept.id,
            department_name: dept.name,
        };
        let mut cache = self.auth_cache.lock().expect("auth cache lock");
        cache.insert(
            presented_hash,
            CachedTenant {
                tenant: tenant.clone(),
                expires_at: Instant::now() + AUTH_CACHE_TTL,
            },
        );
        Ok(tenant)
    }

    /// Drop cached auth entries for a department (after reset/revoke).
    fn invalidate_department(&self, department_id: i64) {
        let mut cache = self.auth_cache.lock().expect("auth cache lock");
        cache.retain(|_, e| e.tenant.department_id != department_id);
    }

    // ── departments ────────────────────────────────────────────────────────

    /// Create a department + its first access key. Returns the plaintext key
    /// (shown exactly once).
    pub fn create_department(
        &self,
        name: &str,
        description: &str,
    ) -> AdminResult<(DeptSummary, String)> {
        run_async({
            let client = Arc::clone(&self.client);
            let name = name.to_string();
            let description = description.to_string();
            async move {
                let db = client.connection();
                let now = now_utc();
                let dept = departments::ActiveModel {
                    name: Set(name),
                    description: Set(description),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;

                let plain = keys::generate();
                access_keys::ActiveModel {
                    department_id: Set(dept.id),
                    key_prefix: Set(keys::display_prefix(&plain)),
                    key_hash: Set(keys::hash(&plain)),
                    created_at: Set(now_utc()),
                    last_used_at: Set(None),
                    revoked_at: Set(None),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;

                Ok((
                    DeptSummary {
                        id: dept.id,
                        name: dept.name,
                        description: dept.description,
                        key_count: 1,
                        created_at: dept.created_at,
                    },
                    plain,
                ))
            }
        })
    }

    /// List all departments with key counts.
    pub fn list_departments(&self) -> AdminResult<Vec<DeptSummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let depts = departments::Entity::find()
                    .order_by_asc(departments::Column::Id)
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let mut out = Vec::with_capacity(depts.len());
                for d in depts {
                    let count = access_keys::Entity::find()
                        .filter(access_keys::Column::DepartmentId.eq(d.id))
                        .count(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                    out.push(DeptSummary {
                        id: d.id,
                        name: d.name,
                        description: d.description,
                        key_count: count,
                        created_at: d.created_at,
                    });
                }
                Ok(out)
            }
        })
    }

    /// List access keys for a department (hash omitted; prefixes only).
    pub fn list_keys(&self, department_id: i64) -> AdminResult<Vec<KeySummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let keys = access_keys::Entity::find()
                    .filter(access_keys::Column::DepartmentId.eq(department_id))
                    .order_by_desc(access_keys::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(keys
                    .into_iter()
                    .map(|k| KeySummary {
                        id: k.id,
                        department_id: k.department_id,
                        key_prefix: k.key_prefix,
                        created_at: k.created_at,
                        last_used_at: k.last_used_at,
                        revoked: k.revoked_at.is_some(),
                    })
                    .collect())
            }
        })
    }

    /// Reset a department's key: revoke the old one, issue a new one.
    /// Returns the new plaintext key.
    pub fn reset_key(&self, department_id: i64, key_id: i64) -> AdminResult<String> {
        let plain = run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let key = access_keys::Entity::find_by_id(key_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .filter(|k| k.department_id == department_id)
                    .ok_or_else(|| AdminError::NotFound(format!("key {key_id}")))?;

                let mut active: access_keys::ActiveModel = key.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;

                let plain = keys::generate();
                access_keys::ActiveModel {
                    department_id: Set(department_id),
                    key_prefix: Set(keys::display_prefix(&plain)),
                    key_hash: Set(keys::hash(&plain)),
                    created_at: Set(now_utc()),
                    last_used_at: Set(None),
                    revoked_at: Set(None),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok::<String, AdminError>(plain)
            }
        })?;
        self.invalidate_department(department_id);
        Ok(plain)
    }

    /// Revoke a key (no replacement).
    pub fn revoke_key(&self, department_id: i64, key_id: i64) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let key = access_keys::Entity::find_by_id(key_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .filter(|k| k.department_id == department_id)
                    .ok_or_else(|| AdminError::NotFound(format!("key {key_id}")))?;
                let mut active: access_keys::ActiveModel = key.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok::<(), AdminError>(())
            }
        })?;
        self.invalidate_department(department_id);
        Ok(())
    }

    /// Whether the presented admin key is valid for admin operations.
    pub fn admin_ok(&self, admin_key: Option<&str>) -> bool {
        self.cfg.admin_key_matches(admin_key)
    }

    // ── repositories (project → department) ────────────────────────────────

    /// Bind (or rebind) a project to a department.
    pub fn register_repository(
        &self,
        department_id: i64,
        project: &str,
        root_path: &str,
    ) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let project = project.to_string();
            let root_path = root_path.to_string();
            async move {
                let db = client.connection();
                let existing = repositories::Entity::find_by_id(&project)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                if let Some(repo) = existing {
                    let mut active: repositories::ActiveModel = repo.into();
                    active.department_id = Set(department_id);
                    active.root_path = Set(root_path);
                    active
                        .update(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                } else {
                    repositories::ActiveModel {
                        project: Set(project),
                        department_id: Set(department_id),
                        root_path: Set(root_path),
                        indexed_at: Set(Some(now_utc())),
                        created_at: Set(now_utc()),
                        ..Default::default()
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// Owning department of a project, if bound.
    pub fn project_department(&self, project: &str) -> AdminResult<Option<i64>> {
        run_async({
            let client = Arc::clone(&self.client);
            let project = project.to_string();
            async move {
                let repo = repositories::Entity::find_by_id(&project)
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(repo.map(|r| r.department_id))
            }
        })
    }

    /// Whether a tenant may access a project. Unbound projects are **denied**
    /// under enforcement (admin must bind them first).
    pub fn can_access_project(&self, project: &str, tenant: &Tenant) -> AdminResult<bool> {
        Ok(self
            .project_department(project)?
            .map(|dept| dept == tenant.department_id)
            .unwrap_or(false))
    }

    /// Remove a project binding (used by delete_project).
    pub fn unregister_repository(&self, project: &str) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let project = project.to_string();
            async move {
                repositories::Entity::delete_by_id(&project)
                    .exec(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })
    }

    /// All project bindings (admin view).
    pub fn list_repositories(&self) -> AdminResult<Vec<RepoSummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let repos = repositories::Entity::find()
                    .order_by_asc(repositories::Column::Project)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(repos
                    .into_iter()
                    .map(|r| RepoSummary {
                        project: r.project,
                        department_id: r.department_id,
                        root_path: r.root_path,
                        indexed_at: r.indexed_at,
                    })
                    .collect())
            }
        })
    }

    /// Projects bound to one department.
    pub fn list_projects_for(&self, department_id: i64) -> AdminResult<Vec<RepoSummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let repos = repositories::Entity::find()
                    .filter(repositories::Column::DepartmentId.eq(department_id))
                    .order_by_asc(repositories::Column::Project)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(repos
                    .into_iter()
                    .map(|r| RepoSummary {
                        project: r.project,
                        department_id: r.department_id,
                        root_path: r.root_path,
                        indexed_at: r.indexed_at,
                    })
                    .collect())
            }
        })
    }
}

/// For sqlite URLs, create the parent directory so `?mode=rwc` can create the
/// file (sqlx does not create missing directories). No-op for other schemes.
fn ensure_sqlite_parent_dir(db_url: &str) -> AdminResult<()> {
    let Some(rest) = db_url.strip_prefix("sqlite://") else {
        return Ok(());
    };
    let path = rest.split('?').next().unwrap_or("");
    if path.is_empty() {
        return Ok(());
    }
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AdminError::Db(format!("create db parent dir: {e}")))?;
        }
    }
    Ok(())
}

// ── unit tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> AdminDb {
        let dir = tempfile::tempdir().expect("tempdir");
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("test_admin.db").to_string_lossy().replace('\\', "/")
        );
        AdminDb::connect(&Config {
            db_url: url,
            auth_required: true,
            admin_api_key: None,
        })
        .expect("connect test db")
    }

    #[test]
    fn department_lifecycle_and_key_auth() {
        let db = test_db();

        // Bootstrap: create a department, get the plaintext key once.
        let (dept, plain) = db
            .create_department("部门A", "test dept")
            .expect("create department");
        assert!(plain.starts_with(keys::KEY_PREFIX));
        assert_eq!(db.list_departments().unwrap().len(), 1);

        // Authenticate with the issued key (cache + DB paths).
        let tenant = db.authenticate(&plain).expect("auth ok");
        assert_eq!(tenant.department_id, dept.id);
        assert_eq!(tenant.department_name, "部门A");
        // Second call hits the cache — still fine.
        let tenant2 = db.authenticate(&plain).expect("auth cached");
        assert_eq!(tenant2, tenant);

        // Wrong key rejected; revoked key rejected.
        assert!(matches!(db.authenticate("cbm_wrong"), Err(AdminError::InvalidKey)));

        // Reset: old key stops working, new key works.
        let keys = db.list_keys(dept.id).unwrap();
        let new_plain = db.reset_key(dept.id, keys[0].id).expect("reset");
        assert!(matches!(db.authenticate(&plain), Err(_)));
        assert_eq!(db.authenticate(&new_plain).unwrap().department_id, dept.id);

        // Revoke: key dies.
        let keys = db.list_keys(dept.id).unwrap();
        db.revoke_key(dept.id, keys[0].id).expect("revoke");
        assert!(matches!(db.authenticate(&new_plain), Err(_)));
    }

    #[test]
    fn resolve_tenant_enforces_auth_when_required() {
        let db = test_db();
        // auth_required=true: missing key is rejected.
        assert!(matches!(db.resolve_tenant(None), Err(AdminError::InvalidKey)));
        assert!(matches!(
            db.resolve_tenant(Some("")),
            Err(AdminError::InvalidKey)
        ));

        let open = AdminDb::connect(&Config {
            db_url: db.cfg.db_url.clone(),
            auth_required: false,
            admin_api_key: None,
        })
        .unwrap();
        assert!(matches!(open.resolve_tenant(None), Ok(None)));
    }

    #[test]
    fn project_binding_partitions_access() {
        let db = test_db();
        let (dept_a, key_a) = db.create_department("A", "").unwrap();
        let (dept_b, key_b) = db.create_department("B", "").unwrap();

        db.register_repository(dept_a.id, "proj-x", "/repo/x")
            .expect("bind");

        let tenant_a = db.authenticate(&key_a).unwrap();
        let tenant_b = db.authenticate(&key_b).unwrap();

        assert!(db.can_access_project("proj-x", &tenant_a).unwrap());
        assert!(!db.can_access_project("proj-x", &tenant_b).unwrap());
        // Unbound project is denied for everyone.
        assert!(!db.can_access_project("proj-other", &tenant_a).unwrap());

        // Rebinding moves ownership.
        db.register_repository(dept_b.id, "proj-x", "/repo/x").unwrap();
        assert!(!db.can_access_project("proj-x", &tenant_a).unwrap());
        assert!(db.can_access_project("proj-x", &tenant_b).unwrap());
    }

    #[test]
    fn admin_key_gate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("admin.db").to_string_lossy().replace('\\', "/")
        );
        let db = AdminDb::connect(&Config {
            db_url: url,
            auth_required: true,
            admin_api_key: Some("adm1n".into()),
        })
        .unwrap();
        assert!(db.admin_ok(Some("adm1n")));
        assert!(!db.admin_ok(Some("nope")));
        assert!(!db.admin_ok(None));
    }
}
