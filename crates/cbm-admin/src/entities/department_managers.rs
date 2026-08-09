//! Department manager entity — binds a user to a department as its manager
//! (部门主管). A role is global, a manager is department-scoped, so the
//! binding is an explicit table (multiple managers per department allowed).

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "department_managers")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub department_id: i64,
    #[sea_orm(primary_key)]
    pub user_id: i64,
    /// Admin user id that granted the manager role.
    pub granted_by: i64,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
