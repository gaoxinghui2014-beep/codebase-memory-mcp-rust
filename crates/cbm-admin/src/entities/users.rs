//! User entity (login identity for personal knowledge graphs).

use db_compat_sdk::prelude::*;

/// A login account. Passwords stored as Argon2id PHC strings, never plaintext.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "users")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Globally unique login name.
    #[sea_orm(unique)]
    pub username: String,
    /// Argon2id PHC string (`$argon2id$v=19$...`).
    pub password_hash: String,
    #[sea_orm(default_value = "")]
    pub display_name: String,
    /// Home department (nullable — assigned at registration/approval or by an
    /// admin/manager). Used for workspace membership validation and
    /// department grants.
    pub department_id: Option<i64>,
    /// Account status: "pending" (awaiting approval) | "active" | "disabled"
    /// | "rejected". None = legacy row → treated as "active".
    pub status: Option<String>,
    /// The invitation code used at registration, if any.
    pub invited_code: Option<String>,
    /// Admin user id that approved this account.
    pub approved_by: Option<i64>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
