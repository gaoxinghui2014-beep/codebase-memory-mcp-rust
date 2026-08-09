//! Access-key ↔ project binding entity (personal keys).
//!
//! A personal (user-owned) access key grants access to exactly the projects
//! listed here. Department keys (owner NULL) keep using the repositories
//! table's department binding instead.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "key_projects")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub access_key_id: i64,
    #[sea_orm(primary_key)]
    pub project: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
