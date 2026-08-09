//! Access-key entity. Only the SHA-256 hash is stored; the plain key is shown
//! exactly once at creation/reset time.

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "access_keys")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Owning department for department keys (NULL for personal keys).
    pub department_id: Option<i64>,
    /// User that created this key (NULL = department/admin key, legacy).
    pub owner_user_id: Option<i64>,
    /// Display prefix, e.g. `cbm_ab12****`.
    pub key_prefix: String,
    /// SHA-256 hex of the full access key.
    pub key_hash: String,
    pub created_at: DateTimeWithTimeZone,
    pub last_used_at: Option<DateTimeWithTimeZone>,
    /// Set when revoked (e.g. after a reset).
    pub revoked_at: Option<DateTimeWithTimeZone>,
    /// Key expiry (UTC); NULL = never expires. Expired keys are rejected at
    /// resolve time (V1.1 key lifecycle).
    pub expires_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
