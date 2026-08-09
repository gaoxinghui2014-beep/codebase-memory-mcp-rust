//! Audit-log entity (V1.3). One row per security-relevant event.
//!
//! Every mutating operation (login, key lifecycle, grants, workspace/member
//! changes, user status, invitations, department/project bindings) appends a
//! row. The store is append-only; retention is governed by a cleanup task.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "audit_logs")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// "user" | "key" | "system" | "admin"
    pub actor_type: String,
    /// user_id / key_id / "admin-api" / "system"
    pub actor_id: String,
    /// e.g. login_ok | login_fail | key_create | grant_add | workspace_create
    pub action: String,
    /// user | key | project | workspace | department | role | invitation | session
    pub target_type: String,
    pub target_id: String,
    /// JSON-encoded extra detail (nullable).
    pub detail: Option<String>,
    pub ip: Option<String>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
