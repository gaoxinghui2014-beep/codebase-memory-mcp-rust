//! Audit logging & search (V1.3).
//!
//! Every security-relevant mutation appends an [`AuditEntry`] via
//! [`AdminDb::audit`]. Auditing is **best-effort**: a logging failure never
//! breaks the operation it shadows (it is logged as a warning instead).
//!
//! Search is admin-global by default; the HTTP layer post-filters manager
//! requests to their own departments/workspaces/users.

use crate::entities::audit_logs;
use crate::runtime::run_async;
use crate::store::{AdminDb, AdminError, AdminResult};
use db_compat_sdk::prelude::*;
use db_compat_sdk::types::now_utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{QueryFilter, QueryOrder};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Process-wide counter of successful audit writes (exposed via `/metrics`).
static AUDIT_WRITES: AtomicU64 = AtomicU64::new(0);

/// Total audit rows written since process start.
pub fn audit_writes_total() -> u64 {
    AUDIT_WRITES.load(Ordering::Relaxed)
}

/// One audit event. `detail` should be a JSON-encoded string.
#[derive(Debug, Clone)]
pub struct AuditEntry {
    pub actor_type: &'static str, // "user" | "key" | "system" | "admin"
    pub actor_id: String,
    pub action: &'static str,
    pub target_type: &'static str,
    pub target_id: String,
    pub detail: Option<String>,
    pub ip: Option<String>,
}

/// A stored audit row (for listings).
#[derive(Debug, Clone, serde::Serialize)]
pub struct AuditLogInfo {
    pub id: i64,
    pub actor_type: String,
    pub actor_id: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub detail: Option<String>,
    pub ip: Option<String>,
    pub created_at: String,
}

/// Search filters. Leave fields `None` to ignore them.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    pub action: Option<String>,
    pub actor_type: Option<String>,
    pub target_type: Option<String>,
    pub actor_id: Option<String>,
    /// Only rows at/after this timestamp (retention-aware window).
    pub since: Option<DateTimeWithTimeZone>,
    /// Max rows to return (clamped 1..=1000). 0 → 200.
    pub limit: u64,
}

impl AdminDb {
    /// Append an audit entry (best-effort). Errors are logged, not returned.
    pub fn audit(&self, entry: AuditEntry) {
        if let Err(e) = self.audit_strict(&entry) {
            tracing::warn!(target: "cbm_admin::audit", error = %e, action = entry.action, "audit write failed");
        }
    }

    fn audit_strict(&self, entry: &AuditEntry) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let actor_type = entry.actor_type.to_string();
            let actor_id = entry.actor_id.clone();
            let action = entry.action.to_string();
            let target_type = entry.target_type.to_string();
            let target_id = entry.target_id.clone();
            let detail = entry.detail.clone();
            let ip = entry.ip.clone();
            async move {
                audit_logs::ActiveModel {
                    actor_type: Set(actor_type),
                    actor_id: Set(actor_id),
                    action: Set(action),
                    target_type: Set(target_type),
                    target_id: Set(target_id),
                    detail: Set(detail),
                    ip: Set(ip),
                    created_at: Set(now_utc()),
                    ..Default::default()
                }
                .insert(client.connection())
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                AUDIT_WRITES.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        })
    }

    /// Search the audit log (admin view). Newest first.
    pub fn search_audit(&self, filter: &AuditFilter) -> AdminResult<Vec<AuditLogInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            let action = filter.action.clone();
            let actor_type = filter.actor_type.clone();
            let target_type = filter.target_type.clone();
            let actor_id = filter.actor_id.clone();
            let since = filter.since;
            let limit = if filter.limit == 0 { 200 } else { Self::audit_limit(filter.limit) };
            async move {
                let mut query = audit_logs::Entity::find();
                if let Some(a) = action {
                    query = query.filter(audit_logs::Column::Action.eq(a));
                }
                if let Some(a) = actor_type {
                    query = query.filter(audit_logs::Column::ActorType.eq(a));
                }
                if let Some(t) = target_type {
                    query = query.filter(audit_logs::Column::TargetType.eq(t));
                }
                if let Some(id) = actor_id {
                    query = query.filter(audit_logs::Column::ActorId.eq(id));
                }
                if let Some(ts) = since {
                    query = query.filter(audit_logs::Column::CreatedAt.gte(ts));
                }
                // newest-first; cap in memory to limit. Append-only log, so
                // ordering by id desc mirrors time desc.
                let rows = query
                    .order_by_desc(audit_logs::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows
                    .into_iter()
                    .take(limit as usize)
                    .map(to_audit_info)
                    .collect())
            }
        })
    }

    /// Delete rows older than `before`. Returns rows deleted.
    pub fn cleanup_audit(&self, before: DateTimeWithTimeZone) -> AdminResult<u64> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let res = audit_logs::Entity::delete_many()
                    .filter(audit_logs::Column::CreatedAt.lt(before))
                    .exec(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(res.rows_affected)
            }
        })
    }

    fn audit_limit(n: u64) -> u64 {
        n.clamp(1, 1000)
    }
}

fn to_audit_info(m: audit_logs::Model) -> AuditLogInfo {
    AuditLogInfo {
        id: m.id,
        actor_type: m.actor_type,
        actor_id: m.actor_id,
        action: m.action,
        target_type: m.target_type,
        target_id: m.target_id,
        detail: m.detail,
        ip: m.ip,
        created_at: m.created_at.to_string(),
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
            dir.path().join("audit.db").to_string_lossy().replace('\\', "/")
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
    fn audit_writes_and_searches() {
        let db = test_db();
        db.audit(AuditEntry {
            actor_type: "user",
            actor_id: "1".into(),
            action: "login_ok",
            target_type: "session",
            target_id: "1".into(),
            detail: Some(r#"{"client":"web"}"#.into()),
            ip: Some("10.0.0.1".into()),
        });
        db.audit(AuditEntry {
            actor_type: "admin",
            actor_id: "admin-api".into(),
            action: "key_create",
            target_type: "key",
            target_id: "5".into(),
            detail: None,
            ip: None,
        });

        let all = db.search_audit(&AuditFilter { limit: 100, ..Default::default() }).unwrap();
        assert_eq!(all.len(), 2);
        // Newest first.
        assert_eq!(all[0].action, "key_create");
        assert_eq!(all[1].action, "login_ok");

        let by_action = db
            .search_audit(&AuditFilter {
                action: Some("login_ok".into()),
                limit: 100,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_action.len(), 1);
        assert_eq!(by_action[0].ip.as_deref(), Some("10.0.0.1"));

        let by_actor = db
            .search_audit(&AuditFilter {
                actor_type: Some("admin".into()),
                limit: 100,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_actor.len(), 1);
    }

    #[test]
    fn audit_cleanup_drops_old_rows() {
        let db = test_db();
        db.audit(AuditEntry {
            actor_type: "system",
            actor_id: "0".into(),
            action: "bootstrap",
            target_type: "department",
            target_id: "1".into(),
            detail: None,
            ip: None,
        });
        // Cutoff in the future → deletes everything.
        let future = db_compat_sdk::types::from_timestamp(now_utc().timestamp() + 86400).unwrap();
        let n = db.cleanup_audit(future).unwrap();
        assert_eq!(n, 1);
        assert!(db
            .search_audit(&AuditFilter { limit: 100, ..Default::default() })
            .unwrap()
            .is_empty());
    }
}
