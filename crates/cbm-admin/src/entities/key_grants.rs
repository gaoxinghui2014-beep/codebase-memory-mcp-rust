//! Access-key grant entity — who a personal key is shared with.
//!
//! `grant_type` is one of `department` | `role` | `user`; `target_id` points
//! at the corresponding table. Only the key owner (or an admin) can create or
//! revoke grants.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "key_grants")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub access_key_id: i64,
    /// "department" | "role" | "user"
    pub grant_type: String,
    pub target_id: i64,
    /// User id that created the grant.
    pub granted_by: i64,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
