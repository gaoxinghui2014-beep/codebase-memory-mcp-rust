//! Project→department binding. This is what partitions the knowledge graph:
//! a project's graph DB is only visible to the department that owns it.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "repositories")]
pub struct Model {
    /// codebase-memory project name (graph DB `<project>.db`).
    #[sea_orm(primary_key, auto_increment = false)]
    pub project: String,
    /// Owning department for department-scoped projects (NULL for personal).
    pub department_id: Option<i64>,
    /// Absolute repo path used at index time (informational).
    #[sea_orm(default_value = "")]
    pub root_path: String,
    /// User that created/indexed this knowledge graph (NULL = legacy/admin).
    pub owner_user_id: Option<i64>,
    pub indexed_at: Option<DateTimeWithTimeZone>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
