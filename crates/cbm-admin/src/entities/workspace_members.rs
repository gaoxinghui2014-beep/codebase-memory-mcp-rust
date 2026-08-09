//! Workspace member entity — users pulled into a workspace by its manager.
//!
//! The composite primary key enforces "one membership per workspace"; the
//! same-department rule is enforced by the org service before insertion
//! (member.department_id must equal workspace.department_id).

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "workspace_members")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub workspace_id: i64,
    #[sea_orm(primary_key)]
    pub user_id: i64,
    /// User id that invited this member.
    pub joined_by: i64,
    pub joined_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
