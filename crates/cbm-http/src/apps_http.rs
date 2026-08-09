//! App-client admin endpoints (V1.4) — thin re-export of the handlers defined
//! in [`crate::account`] so the router module list stays tidy.
//!
//!   GET    /api/admin/apps       → list (x-admin-key)
//!   POST   /api/admin/apps       {name, scopes[], owner_user_id?, department_id?} → app + api_key
//!   DELETE /api/admin/apps/:id   → revoke

pub use crate::account::{handle_admin_create_app, handle_admin_list_apps, handle_admin_revoke_app};
