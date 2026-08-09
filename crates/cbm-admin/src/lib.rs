//! `cbm-admin`: department / access-key management for codebase-memory-mcp.
//!
//! The knowledge graph is partitioned by **department** (租户): every project
//! belongs to a department (`repositories` table) and every tool call must
//! present a valid `access_key` issued to that department (`access_keys`).
//!
//! Keys are persisted in a relational database via `db-compat-sdk` (sea-orm
//! 1.1 underneath), defaulting to a local SQLite file `cbm_admin.db` next to
//! the graph caches.
//!
//! Layering:
//!   - [`config`] — env-driven settings (`CBM_DB_URL`, `CBM_AUTH_REQUIRED`,
//!     `CBM_ADMIN_API_KEY`).
//!   - [`keys`] — `cbm_`-prefixed key generation / SHA-256 hashing.
//!   - [`entities`] — sea-orm entities (departments / access_keys / repositories).
//!   - [`runtime`] — synchronous ↔ async bridge (tools are sync, sea-orm is async).
//!   - [`store`] — [`AdminDb`] sync facade over sea-orm + in-process auth cache.
//!
//! Usage: call [`init`] once at startup (any mode), then [`global`] returns the
//! process-wide handle. If the DB is unavailable, auth checks fail **closed**.

pub mod accounts;
pub mod apps;
pub mod audit;
pub mod config;
pub mod entities;
pub mod keys;
pub mod runtime;
pub mod store;

pub use accounts::{Directory, GrantInfo, KeyScope, PersonalKeyInfo, Presenter, RoleInfo, UserInfo};
pub use apps::{AppInfo, AppScope};
pub use audit::{AuditEntry, AuditFilter, AuditLogInfo};
pub use config::Config;
pub use store::{AdminDb, AdminError, AdminResult, Tenant};

use std::sync::OnceLock;

static GLOBAL: OnceLock<AdminDb> = OnceLock::new();
static GLOBAL_CONFIG: OnceLock<Config> = OnceLock::new();

/// Initialise the process-wide [`AdminDb`] from the given config.
///
/// Idempotent: calling twice returns the existing handle. Failing to connect
/// leaves the global unset — callers must then fail closed.
pub fn init(cfg: &Config) -> Result<&'static AdminDb, AdminError> {
    if let Some(existing) = GLOBAL.get() {
        return Ok(existing);
    }
    let db = AdminDb::connect(cfg)?;
    let _ = GLOBAL_CONFIG.set(cfg.clone());
    let _ = GLOBAL.set(db);
    Ok(GLOBAL.get().expect("just initialised"))
}

/// The process-wide admin handle, if initialised.
pub fn global() -> Option<&'static AdminDb> {
    GLOBAL.get()
}

/// The effective config (env flags used by the MCP/HTTP layers).
pub fn config() -> Option<&'static Config> {
    GLOBAL_CONFIG.get()
}
