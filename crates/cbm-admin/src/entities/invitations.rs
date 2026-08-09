//! Invitation entity — single-use registration codes (V1.2).
//!
//! A code registers the user as **active** immediately (optionally into the
//! invitation's department); without a code self-registration lands as
//! **pending** until approved. Codes are single-use, may expire, and are
//! stored plaintext (they are meant to be distributed; use is tracked).

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "invitations")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Department the invited user joins (None = platform-level invite).
    pub department_id: Option<i64>,
    /// `cbm_inv_` + 16 hex; unique.
    #[sea_orm(unique)]
    pub code: String,
    /// Admin/manager user id that created the code.
    pub created_by: i64,
    /// Code expiry (UTC); None = never expires.
    pub expires_at: Option<DateTimeWithTimeZone>,
    /// Filled when the code has been used.
    pub used_by: Option<i64>,
    pub used_at: Option<DateTimeWithTimeZone>,
    pub created_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
