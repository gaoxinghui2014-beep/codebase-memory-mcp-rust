//! App-client entity (V1.4) — registered external applications that access
//! the knowledge graph over the versioned REST API (`/api/v1`).
//!
//! An app presents a `cbm_app_` key; only its SHA-256 hash is stored. The app
//! is scoped to a set of capabilities (`scopes`) and a project range (its
//! owner's personal graphs or its department's graphs).

use db_compat_sdk::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, serde::Serialize, serde::Deserialize)]
#[sea_orm(table_name = "app_clients")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    /// SHA-256 hex of the `cbm_app_` key.
    pub api_key_hash: String,
    /// Display prefix, e.g. `cbm_app_ab12****`.
    pub key_prefix: String,
    /// Owning user (None = platform-level app).
    pub owner_user_id: Option<i64>,
    /// Owning department (scopes the app to that department's graphs).
    pub department_id: Option<i64>,
    /// JSON array of scope strings, e.g. `["graph:read","graph:search"]`.
    pub scopes: String,
    pub created_at: DateTimeWithTimeZone,
    pub last_used_at: Option<DateTimeWithTimeZone>,
    pub revoked_at: Option<DateTimeWithTimeZone>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
