//! User session (bearer token) entity. Only the SHA-256 token hash is stored.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "user_sessions")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub user_id: i64,
    /// SHA-256 hex of the bearer token (`cbm_ut_...`); plaintext never stored.
    pub token_hash: String,
    pub created_at: DateTimeWithTimeZone,
    /// NULL = never expires.
    pub expires_at: Option<DateTimeWithTimeZone>,
    /// Non-NULL = revoked (soft delete).
    pub revoked_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
