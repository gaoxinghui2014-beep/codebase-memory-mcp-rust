//! Workspace entity — a department-scoped working group created by a
//! department manager. Members must belong to the same department as the
//! workspace (validated at write time by the org service).

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "workspaces")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Owning department — workspaces never span departments.
    pub department_id: i64,
    pub name: String,
    pub description: Option<String>,
    /// User id that created the workspace.
    pub created_by: i64,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
