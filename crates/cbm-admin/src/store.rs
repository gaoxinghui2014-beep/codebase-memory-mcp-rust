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
use db_compat_sdk::{DatabaseClient, DatabaseType};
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
    #[error("access key expired")]
    ExpiredKey,
    #[error("account pending approval")]
    AccountPending,
    #[error("account disabled")]
    AccountDisabled,
    #[error("invalid or expired session token")]
    InvalidToken,
    #[error("name already exists")]
    Duplicate,
    #[error("unauthorized")]
    Unauthorized,
    #[error("admin key required")]
    AdminKeyRequired,
    #[error("admin store not initialised")]
    NotInitialized,
    #[error("database error: {0}")]
    Db(String),
    #[error("{0}")]
    Other(String),
}

pub type AdminResult<T> = Result<T, AdminError>;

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
    pub department_id: Option<i64>,
    pub key_prefix: String,
    pub created_at: DateTimeWithTimeZone,
    pub last_used_at: Option<DateTimeWithTimeZone>,
    pub revoked: bool,
    pub expires_at: Option<DateTimeWithTimeZone>,
}

/// Repository (project→department) summary.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RepoSummary {
    pub project: String,
    pub department_id: Option<i64>,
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
    pub(crate) client: Arc<DatabaseClient>,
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
        .map_err(|e| AdminError::Db(e.to_string()))?;
        let db = AdminDb {
            client: Arc::new(client),
            auth_cache: Arc::new(Mutex::new(HashMap::new())),
            cfg: Arc::new(cfg.clone()),
        };
        db.ensure_schema()?;
        // Seed the built-in superuser role (idempotent).
        if let Err(e) = db.ensure_superuser_role() {
            tracing::warn!(target: "cbm_admin", error = %e, "could not seed built-in superuser role");
        }
        Ok(db)
    }

    /// Idempotent schema creation + evolution (sqlite/mysql/pg compatible).
    ///
    /// Creates the 13 tables from the entities, adds the newer nullable columns
    /// to legacy tables, and relaxes `department_id` to NULL for personal
    /// keys/projects (SQLite needs a table rebuild; MySQL/PG alter in place).
    fn ensure_schema(&self) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let db_type = client.database_type();
                let backend = db.get_database_backend();
                let schema = sea_orm::Schema::new(backend);

                // 1. Create missing tables (all 15).
                for (table, entity) in [
                    ("departments", 0usize),
                    ("access_keys", 1),
                    ("repositories", 2),
                    ("users", 3),
                    ("user_sessions", 4),
                    ("roles", 5),
                    ("user_roles", 6),
                    ("key_projects", 7),
                    ("key_grants", 8),
                    ("workspaces", 9),
                    ("workspace_members", 10),
                    ("department_managers", 11),
                    ("invitations", 12),
                    ("audit_logs", 13),
                    ("app_clients", 14),
                ] {
                    if db_compat_sdk::migration::table_exists(db, db_type, table)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        continue;
                    }
                    let stmt = match entity {
                        0 => schema.create_table_from_entity(departments::Entity),
                        1 => schema.create_table_from_entity(access_keys::Entity),
                        2 => schema.create_table_from_entity(repositories::Entity),
                        3 => schema.create_table_from_entity(crate::entities::users::Entity),
                        4 => schema.create_table_from_entity(crate::entities::user_sessions::Entity),
                        5 => schema.create_table_from_entity(crate::entities::roles::Entity),
                        6 => schema.create_table_from_entity(crate::entities::user_roles::Entity),
                        7 => schema.create_table_from_entity(crate::entities::key_projects::Entity),
                        8 => schema.create_table_from_entity(crate::entities::key_grants::Entity),
                        9 => schema.create_table_from_entity(crate::entities::workspaces::Entity),
                        10 => schema.create_table_from_entity(crate::entities::workspace_members::Entity),
                        11 => schema.create_table_from_entity(crate::entities::department_managers::Entity),
                        12 => schema.create_table_from_entity(crate::entities::invitations::Entity),
                        13 => schema.create_table_from_entity(crate::entities::audit_logs::Entity),
                        _ => schema.create_table_from_entity(crate::entities::app_clients::Entity),
                    };
                    db.execute(backend.build(&stmt))
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                }

                // 2. Column evolution on legacy tables.
                ensure_column(db, db_type, "repositories", "owner_user_id", "INTEGER").await?;
                ensure_column(db, db_type, "access_keys", "owner_user_id", "INTEGER").await?;
                ensure_column(db, db_type, "access_keys", "expires_at", "DATETIME").await?;
                ensure_column(db, db_type, "users", "department_id", "INTEGER").await?;
                ensure_column(db, db_type, "users", "status", "VARCHAR(16)").await?;
                ensure_column(db, db_type, "users", "invited_code", "VARCHAR(64)").await?;
                ensure_column(db, db_type, "users", "approved_by", "INTEGER").await?;
                ensure_nullable(db, db_type, "access_keys", "department_id").await?;
                ensure_nullable(db, db_type, "repositories", "department_id").await?;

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
        // Personal (user-owned) keys resolve through resolve_presenter — the
        // legacy department path only serves department keys.
        let Some(dept_id) = key.department_id else {
            return Err(AdminError::InvalidKey);
        };

        let dept = run_async({
            let client = Arc::clone(&self.client);
            async move {
                departments::Entity::find_by_id(dept_id)
                    .one(client.connection())
                    .await
            }
        })
        .map_err(|e| AdminError::Db(e.to_string()))?
        .ok_or_else(|| AdminError::NotFound(format!("department {dept_id}")))?;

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
                    department_id: Set(Some(dept.id)),
                    owner_user_id: Set(None),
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
                        expires_at: k.expires_at,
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
                    .filter(|k| k.department_id == Some(department_id))
                    .ok_or_else(|| AdminError::NotFound(format!("key {key_id}")))?;

                let mut active: access_keys::ActiveModel = key.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;

                let plain = keys::generate();
                access_keys::ActiveModel {
                    department_id: Set(Some(department_id)),
                    owner_user_id: Set(None),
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
                    .filter(|k| k.department_id == Some(department_id))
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
                    active.department_id = Set(Some(department_id));
                    active.root_path = Set(root_path);
                    active
                        .update(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                } else {
                    repositories::ActiveModel {
                        project: Set(project),
                        department_id: Set(Some(department_id)),
                        owner_user_id: Set(None),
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
                Ok(repo.and_then(|r| r.department_id))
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

/// Add a nullable column to a table if it does not exist (all backends).
async fn ensure_column(
    db: &sea_orm::DatabaseConnection,
    db_type: DatabaseType,
    table: &str,
    column: &str,
    col_type: &str,
) -> Result<(), AdminError> {
    let cols = db_compat_sdk::migration::get_table_columns(db, db_type, table)
        .await
        .map_err(|e| AdminError::Db(e.to_string()))?;
    if cols.iter().any(|c| c.eq_ignore_ascii_case(column)) {
        return Ok(());
    }
    let sql = match db_type {
        DatabaseType::Sqlite => format!("ALTER TABLE `{table}` ADD COLUMN `{column}` {col_type}"),
        DatabaseType::Mysql => format!("ALTER TABLE `{table}` ADD COLUMN `{column}` {col_type} NULL"),
        DatabaseType::Postgres => format!("ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" {col_type}"),
    };
    db.execute(sea_orm::Statement::from_string(db.get_database_backend(), sql))
        .await
        .map_err(|e| AdminError::Db(e.to_string()))?;
    Ok(())
}

/// Relax a NOT NULL column to nullable (personal keys/projects have no
/// department). SQLite rebuilds the table (it cannot alter nullability in
/// place); MySQL/PG alter in place.
async fn ensure_nullable(
    db: &sea_orm::DatabaseConnection,
    db_type: DatabaseType,
    table: &str,
    column: &str,
) -> Result<(), AdminError> {
    if !column_not_null(db, db_type, table, column).await? {
        return Ok(());
    }
    match db_type {
        DatabaseType::Mysql => {
            let sql = format!("ALTER TABLE `{table}` MODIFY `{column}` BIGINT NULL");
            db.execute(sea_orm::Statement::from_string(db.get_database_backend(), sql))
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
        }
        DatabaseType::Postgres => {
            let sql = format!("ALTER TABLE \"{table}\" ALTER COLUMN \"{column}\" DROP NOT NULL");
            db.execute(sea_orm::Statement::from_string(db.get_database_backend(), sql))
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
        }
        DatabaseType::Sqlite => {
            rebuild_sqlite_table(db, table).await?;
        }
    }
    Ok(())
}

/// SQLite: `department_id` NOT NULL legacy tables get rebuilt with the new
/// nullable schema (copy rows, swap tables). Runs at most once per DB.
async fn rebuild_sqlite_table(
    db: &sea_orm::DatabaseConnection,
    table: &str,
) -> Result<(), AdminError> {
    let (create_new, copy_from, copy_cols) = match table {
        "access_keys" => (
            "CREATE TABLE access_keys_new (
                id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
                department_id BIGINT,
                owner_user_id BIGINT,
                key_prefix VARCHAR NOT NULL,
                key_hash VARCHAR NOT NULL,
                created_at TEXT NOT NULL,
                last_used_at TEXT,
                revoked_at TEXT,
                expires_at TEXT
            )",
            "INSERT INTO access_keys_new (id, department_id, owner_user_id, key_prefix, key_hash, created_at, last_used_at, revoked_at, expires_at)
             SELECT id, department_id, NULL, key_prefix, key_hash, created_at, last_used_at, revoked_at, expires_at FROM access_keys",
            "",
        ),
        "repositories" => (
            "CREATE TABLE repositories_new (
                project VARCHAR NOT NULL PRIMARY KEY,
                department_id BIGINT,
                root_path VARCHAR NOT NULL DEFAULT '',
                owner_user_id BIGINT,
                indexed_at TEXT,
                created_at TEXT NOT NULL
            )",
            "INSERT INTO repositories_new (project, department_id, root_path, owner_user_id, indexed_at, created_at)
             SELECT project, department_id, root_path, NULL, indexed_at, created_at FROM repositories",
            "",
        ),
        _ => return Ok(()),
    };
    let _ = copy_cols;
    let backend = db.get_database_backend();
    let exec = |sql: &str| {
        let stmt = sea_orm::Statement::from_string(backend, sql.to_string());
        async move { db.execute(stmt).await.map_err(|e| AdminError::Db(e.to_string())) }
    };
    exec("PRAGMA foreign_keys = OFF;").await?;
    exec(create_new).await?;
    exec(copy_from).await?;
    exec(&format!("DROP TABLE {table}")).await?;
    exec(&format!("ALTER TABLE {table}_new RENAME TO {table}")).await?;
    exec("PRAGMA foreign_keys = ON;").await?;
    Ok(())
}

/// Whether a column is declared NOT NULL (per-backend introspection).
async fn column_not_null(
    db: &sea_orm::DatabaseConnection,
    db_type: DatabaseType,
    table: &str,
    column: &str,
) -> Result<bool, AdminError> {
    let backend = db.get_database_backend();
    match db_type {
        DatabaseType::Sqlite => {
            let rows = db
                .query_all(sea_orm::Statement::from_string(
                    backend,
                    format!("PRAGMA table_info({table})"),
                ))
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
            for row in rows {
                let name: String = row.try_get_by_index(1).unwrap_or_default();
                if name.eq_ignore_ascii_case(column) {
                    let notnull: i64 = row.try_get_by_index(3).unwrap_or(0);
                    return Ok(notnull != 0);
                }
            }
            Ok(false)
        }
        DatabaseType::Mysql => {
            let sql = format!(
                "SELECT IS_NULLABLE FROM information_schema.columns \
                 WHERE table_schema = DATABASE() AND table_name = '{table}' AND column_name = '{column}'"
            );
            let rows = db
                .query_all(sea_orm::Statement::from_string(backend, sql))
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
            Ok(rows.first().map(|r| {
                let v: String = r.try_get_by_index(0).unwrap_or_default();
                v == "NO"
            }).unwrap_or(false))
        }
        DatabaseType::Postgres => {
            let sql = format!(
                "SELECT is_nullable FROM information_schema.columns \
                 WHERE table_schema = 'public' AND table_name = '{table}' AND column_name = '{column}'"
            );
            let rows = db
                .query_all(sea_orm::Statement::from_string(backend, sql))
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
            Ok(rows.first().map(|r| {
                let v: String = r.try_get_by_index(0).unwrap_or_default();
                v == "NO"
            }).unwrap_or(false))
        }
    }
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
            self_register: true,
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
            self_register: true,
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
            self_register: true,
        })
        .unwrap();
        assert!(db.admin_ok(Some("adm1n")));
        assert!(!db.admin_ok(Some("nope")));
        assert!(!db.admin_ok(None));
    }
}
