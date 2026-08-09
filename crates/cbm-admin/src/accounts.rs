//! User accounts, roles, personal access keys and grants.
//!
//! Identity model (mirrors asa-db's accounts.rs where the two systems
//! overlap):
//!   - passwords: Argon2id PHC strings (`$argon2id$v=19$...`);
//!   - sessions:  bearer tokens `cbm_ut_` + 32 hex, only the SHA-256 hash is
//!     stored; `expires_at`/`revoked_at` dual-nullable timestamps;
//!   - roles:     named roles + user↔role assignments (admin-managed);
//!   - personal keys: access keys owned by a user, bound to a set of projects
//!     (`key_projects`) and shareable via grants to a department / role / user
//!     (`key_grants`).
//!
//! Authorization model ([`Presenter`] / [`AdminDb::resolve_presenter`]):
//!   - department key (owner NULL, legacy/ASA): presenter department must match
//!     the key's department; project scope = repositories binding;
//!   - personal key (owner set): presenter must be the owner or match a grant
//!     (`user`/`role`/`department`); project scope = `key_projects`.

use crate::entities::{
    access_keys, department_managers, departments, invitations, key_grants, key_projects,
    repositories, roles, user_roles, user_sessions, users, workspace_members, workspaces,
};
use crate::keys;
use crate::runtime::run_async;
use crate::store::{AdminDb, AdminError, AdminResult, DeptSummary, RepoSummary, Tenant};
use db_compat_sdk::prelude::*;
use db_compat_sdk::types::now_utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{QueryFilter, QueryOrder};
use std::sync::Arc;

// ── public shapes ──────────────────────────────────────────────────────────

/// A login account (no password hash ever leaves the store layer).
#[derive(Debug, Clone, serde::Serialize)]
pub struct UserInfo {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    /// Home department (None until assigned by an admin/manager).
    pub department_id: Option<i64>,
    /// "pending" | "active" | "disabled" | "rejected" (legacy rows → "active").
    pub status: String,
    pub created_at: String,
}

/// A registration invitation (single-use, optionally expiring, optionally
/// department-scoped).
#[derive(Debug, Clone, serde::Serialize)]
pub struct InvitationInfo {
    pub id: i64,
    pub department_id: Option<i64>,
    /// `cbm_inv_` + 16 hex. Plaintext on purpose — codes are meant to be
    /// distributed; usage is tracked (single-use).
    pub code: String,
    pub created_by: i64,
    pub expires_at: Option<String>,
    pub used_by: Option<i64>,
    pub used_at: Option<String>,
    pub created_at: String,
    /// "unused" | "used" | "expired"
    pub state: String,
}

/// A named role.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RoleInfo {
    pub id: i64,
    pub name: String,
    pub description: String,
}

/// A grant on a personal key: who it is shared with.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GrantInfo {
    pub id: i64,
    pub access_key_id: i64,
    /// "department" | "role" | "user" | "workspace"
    pub grant_type: String,
    pub target_id: i64,
    pub granted_by: i64,
    pub created_at: String,
}

/// A workspace (department-scoped working group created by a department
/// manager; members must belong to the same department).
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkspaceInfo {
    pub id: i64,
    pub department_id: i64,
    pub name: String,
    pub description: Option<String>,
    pub created_by: i64,
    pub created_at: String,
    pub member_count: u64,
}

/// A personal key with its bound projects and grants (for "我的密钥").
#[derive(Debug, Clone, serde::Serialize)]
pub struct PersonalKeyInfo {
    pub id: i64,
    pub key_prefix: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked: bool,
    /// Expiry (RFC 3339); None = never expires.
    pub expires_at: Option<String>,
    pub projects: Vec<String>,
    pub grants: Vec<GrantInfo>,
}

/// The presenter of a tool call: whatever identity could be established from
/// the presented access key + bearer token + declared department.
#[derive(Debug, Clone, Default)]
pub struct Presenter {
    /// Resolved from the bearer token, if provided.
    pub user: Option<UserInfo>,
    /// Roles of the presenter user.
    pub roles: Vec<RoleInfo>,
    /// Workspaces the presenter user is a member of (for grant checks).
    pub workspaces: Vec<WorkspaceInfo>,
    /// Resolved from a department access key (legacy/ASA path).
    pub department: Option<Tenant>,
    /// The resolved access key + its project scope.
    pub key: Option<KeyScope>,
    /// Open mode: no key presented and auth not enforced.
    pub open_mode: bool,
}

/// The resolved access key and what it can see.
#[derive(Debug, Clone)]
pub struct KeyScope {
    pub access_key_id: i64,
    pub owner_user_id: Option<i64>,
    pub department_id: Option<i64>,
    /// Project allow-list for personal keys (empty = department scope).
    pub projects: Vec<String>,
}

/// Grant target directory (for the share dialog).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Directory {
    pub departments: Vec<crate::store::DeptSummary>,
    pub roles: Vec<RoleInfo>,
    pub users: Vec<UserInfo>,
    /// All workspaces (grant targets; V1.1).
    pub workspaces: Vec<WorkspaceInfo>,
}

/// Bearer-token TTL.
pub const SESSION_TTL_DAYS: u32 = 30;

// ── passwords & tokens ─────────────────────────────────────────────────────

/// Hash a password with Argon2id → PHC string.
pub fn hash_password(password: &str) -> AdminResult<String> {
    use argon2::password_hash::{rand_core::OsRng, SaltString};
    use argon2::{Argon2, PasswordHasher};
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AdminError::Other(format!("hash password: {e}")))
}

/// Verify a password against a stored PHC string.
pub fn verify_password(password: &str, stored: &str) -> bool {
    use argon2::password_hash::PasswordHash;
    use argon2::{Argon2, PasswordVerifier};
    PasswordHash::new(stored)
        .map(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

/// Generate a bearer session token: `cbm_ut_` + 32 hex (plaintext only ever
/// returned at issue time; the DB stores its SHA-256).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS RNG available");
    format!("cbm_ut_{}", hex::encode(bytes))
}

// ── users & sessions ───────────────────────────────────────────────────────

impl AdminDb {
    /// Create a user (username unique; password ≥ 8 chars).
    pub fn create_user(
        &self,
        username: &str,
        password: &str,
        display_name: &str,
    ) -> AdminResult<UserInfo> {
        let username = username.trim();
        if username.is_empty() {
            return Err(AdminError::Other("username is required".into()));
        }
        if password.len() < 8 {
            return Err(AdminError::Other("password must be at least 8 characters".into()));
        }
        let hash = hash_password(password)?;
        run_async({
            let client = Arc::clone(&self.client);
            let username = username.to_string();
            let display_name = display_name.to_string();
            async move {
                let now = now_utc();
                let user = users::ActiveModel {
                    username: Set(username),
                    password_hash: Set(hash),
                    display_name: Set(display_name),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(client.connection())
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(to_user_info(user))
            }
        })
    }

    // ── registration & account status (V1.2) ───────────────────────────────

    /// Register a new account (V1.2).
    ///
    /// - with a valid `invite_code`: lands as **active** immediately (into the
    ///   invitation's department, if any); the code becomes single-use;
    /// - without a code: self-registration — lands as **pending** until an
    ///   admin approves (refused entirely when `CBM_SELF_REGISTER=false`).
    ///
    /// Returns the user plus an issued bearer token when the account is
    /// active (None while pending).
    pub fn register(
        &self,
        username: &str,
        password: &str,
        display_name: &str,
        invite_code: Option<&str>,
    ) -> AdminResult<(UserInfo, Option<String>)> {
        let username = username.trim();
        if username.is_empty() {
            return Err(AdminError::Other("username is required".into()));
        }
        if password.len() < 8 {
            return Err(AdminError::Other(
                "password must be at least 8 characters".into(),
            ));
        }
        // Resolve the invitation (if any).
        let invite = match invite_code.map(str::trim).filter(|c| !c.is_empty()) {
            Some(code) => {
                let inv = self
                    .find_invitation(code)?
                    .ok_or_else(|| AdminError::Other("invalid invitation code".into()))?;
                if inv.used_by.is_some() {
                    return Err(AdminError::Other("invitation code has already been used".into()));
                }
                if let Some(exp) = inv.expires_at {
                    if exp < now_utc() {
                        return Err(AdminError::Other("invitation code has expired".into()));
                    }
                }
                Some(inv)
            }
            None => {
                if !self.cfg.self_register {
                    return Err(AdminError::Other(
                        "self-registration is disabled — ask an admin for an invitation code".into(),
                    ));
                }
                None
            }
        };
        let status = if invite.is_some() { "active" } else { "pending" };
        let hash = hash_password(password)?;
        run_async({
            let client = Arc::clone(&self.client);
            let username = username.to_string();
            let display_name = display_name.to_string();
            let status = status.to_string();
            let invited_code = invite.as_ref().map(|i| i.code.clone());
            let department_id = invite.as_ref().and_then(|i| i.department_id);
            let inv_id = invite.as_ref().map(|i| i.id);
            async move {
                let db = client.connection();
                let now = now_utc();
                let user = users::ActiveModel {
                    username: Set(username),
                    password_hash: Set(hash),
                    display_name: Set(display_name),
                    department_id: Set(department_id),
                    status: Set(Some(status)),
                    invited_code: Set(invited_code),
                    approved_by: Set(None),
                    created_at: Set(now),
                    updated_at: Set(now),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                // Mark the invitation used (single-use).
                if let Some(id) = inv_id {
                    if let Some(inv) = invitations::Entity::find_by_id(id)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        let mut active: invitations::ActiveModel = inv.into();
                        active.used_by = Set(Some(user.id));
                        active.used_at = Set(Some(now));
                        active
                            .update(db)
                            .await
                            .map_err(|e| AdminError::Db(e.to_string()))?;
                    }
                }
                Ok(user)
            }
        })
        .map(|user| {
            let info = to_user_info(user.clone());
            let token = if info.status == "active" {
                self.issue_token(user.id).ok()
            } else {
                None
            };
            (info, token)
        })
    }

    /// Approve a pending account (sets status = active).
    pub fn approve_user(&self, user_id: i64, approved_by: i64) -> AdminResult<()> {
        self.set_user_status(user_id, "active").map(|_| {
            // Record the approver on the way out.
            run_async({
                let client = Arc::clone(&self.client);
                async move {
                    if let Some(user) = users::Entity::find_by_id(user_id)
                        .one(client.connection())
                        .await
                        .ok()
                        .flatten()
                    {
                        let mut active: users::ActiveModel = user.into();
                        active.approved_by = Set(Some(approved_by));
                        active.updated_at = Set(now_utc());
                        let _ = active.update(client.connection()).await;
                    }
                }
            });
            ()
        })
    }

    /// Set an account's status: "active" | "pending" | "disabled" | "rejected".
    /// Disabling/rejecting revokes all of the user's sessions (re-enabling
    /// does not resurrect old tokens).
    pub fn set_user_status(&self, user_id: i64, status: &str) -> AdminResult<()> {
        if !matches!(status, "active" | "pending" | "disabled" | "rejected") {
            return Err(AdminError::Other(format!("invalid status: {status}")));
        }
        run_async({
            let client = Arc::clone(&self.client);
            let status = status.to_string();
            async move {
                let db = client.connection();
                let user = users::Entity::find_by_id(user_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .ok_or_else(|| AdminError::NotFound(format!("user {user_id}")))?;
                if matches!(status.as_str(), "disabled" | "rejected") {
                    let sessions = user_sessions::Entity::find()
                        .filter(user_sessions::Column::UserId.eq(user_id))
                        .all(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                    for s in sessions {
                        let mut active: user_sessions::ActiveModel = s.into();
                        active.revoked_at = Set(Some(now_utc()));
                        active
                            .update(db)
                            .await
                            .map_err(|e| AdminError::Db(e.to_string()))?;
                    }
                }
                let mut active: users::ActiveModel = user.into();
                active.status = Set(Some(status));
                active.updated_at = Set(now_utc());
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })
    }

    /// Users awaiting approval.
    pub fn pending_users(&self) -> AdminResult<Vec<UserInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = users::Entity::find()
                    .filter(users::Column::Status.eq("pending"))
                    .order_by_asc(users::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(to_user_info).collect())
            }
        })
    }

    // ── invitations (V1.2) ─────────────────────────────────────────────────

    /// Create a single-use registration code. `department_id` binds the
    /// invited user to a department; `expires_in_days` (optional) limits the
    /// code's lifetime. Returns the plaintext code (meant to be distributed).
    pub fn create_invitation(
        &self,
        department_id: Option<i64>,
        expires_in_days: Option<u32>,
        created_by: i64,
    ) -> AdminResult<InvitationInfo> {
        let expires_at = expires_in_days.map(|days| {
            db_compat_sdk::types::from_timestamp(now_utc().timestamp() + (days as i64) * 86_400)
                .expect("valid expiry timestamp")
        });
        run_async({
            let client = Arc::clone(&self.client);
            let code = crate::keys::generate_invite_code();
            async move {
                let db = client.connection();
                if let Some(dept) = department_id {
                    departments::Entity::find_by_id(dept)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .ok_or_else(|| AdminError::NotFound(format!("department {dept}")))?;
                }
                let inv = invitations::ActiveModel {
                    department_id: Set(department_id),
                    code: Set(code),
                    created_by: Set(created_by),
                    expires_at: Set(expires_at),
                    used_by: Set(None),
                    used_at: Set(None),
                    created_at: Set(now_utc()),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(to_invitation_info(inv))
            }
        })
    }

    /// All invitations (newest first), with a derived state.
    pub fn list_invitations(&self) -> AdminResult<Vec<InvitationInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = invitations::Entity::find()
                    .order_by_desc(invitations::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(to_invitation_info).collect())
            }
        })
    }

    /// Look up an invitation by its code.
    fn find_invitation(&self, code: &str) -> AdminResult<Option<invitations::Model>> {
        run_async({
            let client = Arc::clone(&self.client);
            let code = code.to_string();
            async move {
                invitations::Entity::find()
                    .filter(invitations::Column::Code.eq(&code))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })
    }

    /// Verify credentials and issue a bearer token.
    /// Login failures are intentionally uniform ("invalid username or password")
    /// except for the account state: pending/disabled accounts get distinct
    /// errors so the UI can guide the user.
    pub fn login(&self, username: &str, password: &str) -> AdminResult<(UserInfo, String)> {
        let user = run_async({
            let client = Arc::clone(&self.client);
            let username = username.trim().to_string();
            async move {
                users::Entity::find()
                    .filter(users::Column::Username.eq(&username))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })?;
        let user = user.ok_or(AdminError::InvalidKey)?; // uniform failure
        match user.status.as_deref() {
            Some("pending") => return Err(AdminError::AccountPending),
            Some("disabled") | Some("rejected") => return Err(AdminError::AccountDisabled),
            _ => {}
        }
        if !verify_password(password, &user.password_hash) {
            return Err(AdminError::InvalidKey);
        }
        let token = self.issue_token(user.id)?;
        Ok((to_user_info(user), token))
    }

    /// Issue a session token for a user (plaintext returned once).
    pub fn issue_token(&self, user_id: i64) -> AdminResult<String> {
        let plain = generate_token();
        run_async({
            let client = Arc::clone(&self.client);
            let token_hash = keys::hash(&plain);
            async move {
                user_sessions::ActiveModel {
                    user_id: Set(user_id),
                    token_hash: Set(token_hash),
                    created_at: Set(now_utc()),
                    expires_at: Set(None),
                    revoked_at: Set(None),
                    ..Default::default()
                }
                .insert(client.connection())
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok::<(), AdminError>(())
            }
        })?;
        Ok(plain)
    }

    /// Resolve a bearer token to its user (rejects revoked/expired).
    pub fn verify_token(&self, token: &str) -> AdminResult<UserInfo> {
        let user = run_async({
            let client = Arc::clone(&self.client);
            let token_hash = keys::hash(token);
            async move {
                let db = client.connection();
                let session = user_sessions::Entity::find()
                    .filter(user_sessions::Column::TokenHash.eq(&token_hash))
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let Some(session) = session else {
                    return Ok(None);
                };
                if session.revoked_at.is_some() {
                    return Ok(None);
                }
                if let Some(exp) = session.expires_at {
                    if exp < now_utc() {
                        return Ok(None);
                    }
                }
                users::Entity::find_by_id(session.user_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
                    .map(|opt| {
                        // A disabled/rejected account's sessions die instantly.
                        opt.and_then(|u| match u.status.as_deref() {
                            Some("disabled") | Some("rejected") => None,
                            _ => Some(u),
                        })
                    })
            }
        })?;
        user.map(to_user_info)
            .ok_or(AdminError::InvalidToken)
    }

    /// Revoke a session token (logout).
    pub fn revoke_token(&self, token: &str) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let token_hash = keys::hash(token);
            async move {
                let db = client.connection();
                let Some(session) = user_sessions::Entity::find()
                    .filter(user_sessions::Column::TokenHash.eq(&token_hash))
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                else {
                    return Ok(());
                };
                let mut active: user_sessions::ActiveModel = session.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })
    }

    /// Change a user's password (old password required; revokes all sessions).
    pub fn change_password(&self, user_id: i64, old: &str, new: &str) -> AdminResult<()> {
        if new.len() < 8 {
            return Err(AdminError::Other("password must be at least 8 characters".into()));
        }
        run_async({
            let client = Arc::clone(&self.client);
            let old = old.to_string();
            let new = new.to_string();
            async move {
                let db = client.connection();
                let user = users::Entity::find_by_id(user_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .ok_or_else(|| AdminError::NotFound(format!("user {user_id}")))?;
                if !verify_password(&old, &user.password_hash) {
                    return Err(AdminError::InvalidKey);
                }
                let hash = hash_password(&new)?;
                let mut active: users::ActiveModel = user.into();
                active.password_hash = Set(hash);
                active.updated_at = Set(now_utc());
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                // Revoke all of the user's sessions.
                let sessions = user_sessions::Entity::find()
                    .filter(user_sessions::Column::UserId.eq(user_id))
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                for s in sessions {
                    let mut active: user_sessions::ActiveModel = s.into();
                    active.revoked_at = Set(Some(now_utc()));
                    active
                        .update(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// List all users (admin).
    pub fn list_users(&self) -> AdminResult<Vec<UserInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = users::Entity::find()
                    .order_by_asc(users::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(to_user_info).collect())
            }
        })
    }

    /// Delete a user (and their sessions).
    pub fn delete_user(&self, user_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                user_sessions::Entity::delete_many()
                    .filter(user_sessions::Column::UserId.eq(user_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let res = users::Entity::delete_by_id(user_id)
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(res.rows_affected > 0)
            }
        })
    }

    // ── roles ───────────────────────────────────────────────────────────────

    /// Built-in platform administrator role (超级用户).
    pub const SUPERUSER_ROLE: &str = "superuser";

    /// Ensure the built-in `superuser` role exists (idempotent). Called once
    /// at store connect; never removed by role management.
    pub fn ensure_superuser_role(&self) -> AdminResult<()> {
        let exists = run_async({
            let client = Arc::clone(&self.client);
            async move {
                roles::Entity::find()
                    .filter(roles::Column::Name.eq(Self::SUPERUSER_ROLE))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })?;
        if exists.is_none() {
            self.create_role(Self::SUPERUSER_ROLE, "平台超级用户 — 拥有全部管理权限（可经登录 Bearer 执行管理操作）")?;
        }
        Ok(())
    }

    /// Whether the user holds the `superuser` role (平台管理员账号).
    pub fn is_superuser(&self, user_id: i64) -> AdminResult<bool> {
        Ok(self
            .user_roles(user_id)?
            .iter()
            .any(|r| r.name == Self::SUPERUSER_ROLE))
    }

    /// The id of the `superuser` role, if it exists.
    fn superuser_role_id(&self) -> AdminResult<Option<i64>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let role = roles::Entity::find()
                    .filter(roles::Column::Name.eq(Self::SUPERUSER_ROLE))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(role.map(|r| r.id))
            }
        })
    }

    /// Look up a user by username.
    fn find_user_by_username(&self, username: &str) -> AdminResult<Option<UserInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            let username = username.trim().to_string();
            async move {
                users::Entity::find()
                    .filter(users::Column::Username.eq(&username))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
                    .map(|u| u.map(to_user_info))
            }
        })
    }

    /// Create a platform administrator account (超级用户). Idempotent:
    ///   - the built-in `superuser` role is seeded first;
    ///   - a missing account is created (Argon2id password, ≥ 8 chars);
    ///   - an existing account is promoted by adding the role — its password
    ///     is left untouched (reset via change_password).
    pub fn create_superuser(
        &self,
        username: &str,
        password: &str,
        display_name: &str,
    ) -> AdminResult<UserInfo> {
        self.ensure_superuser_role()?;
        let user = match self.find_user_by_username(username)? {
            Some(u) => u,
            None => self.create_user(username, password, display_name)?,
        };
        if !self.is_superuser(user.id)? {
            let role_id = self
                .superuser_role_id()?
                .ok_or_else(|| AdminError::Other("superuser role missing".into()))?;
            let mut ids: Vec<i64> = self.user_roles(user.id)?.into_iter().map(|r| r.id).collect();
            ids.push(role_id);
            self.set_user_roles(user.id, &ids)?;
        }
        Ok(user)
    }

    pub fn create_role(&self, name: &str, description: &str) -> AdminResult<RoleInfo> {
        run_async({
            let client = Arc::clone(&self.client);
            let name = name.trim().to_string();
            let description = description.to_string();
            async move {
                let role = roles::ActiveModel {
                    name: Set(name),
                    description: Set(description),
                    created_at: Set(now_utc()),
                    ..Default::default()
                }
                .insert(client.connection())
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(to_role_info(role))
            }
        })
    }

    pub fn list_roles(&self) -> AdminResult<Vec<RoleInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = roles::Entity::find()
                    .order_by_asc(roles::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(to_role_info).collect())
            }
        })
    }

    pub fn delete_role(&self, role_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                user_roles::Entity::delete_many()
                    .filter(user_roles::Column::RoleId.eq(role_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let res = roles::Entity::delete_by_id(role_id)
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(res.rows_affected > 0)
            }
        })
    }

    /// Replace a user's role set.
    pub fn set_user_roles(&self, user_id: i64, role_ids: &[i64]) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let role_ids = role_ids.to_vec();
            async move {
                let db = client.connection();
                user_roles::Entity::delete_many()
                    .filter(user_roles::Column::UserId.eq(user_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                for role_id in role_ids {
                    user_roles::ActiveModel {
                        user_id: Set(user_id),
                        role_id: Set(role_id),
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// A user's roles.
    pub fn user_roles(&self, user_id: i64) -> AdminResult<Vec<RoleInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let ids: Vec<i64> = user_roles::Entity::find()
                    .filter(user_roles::Column::UserId.eq(user_id))
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .into_iter()
                    .map(|r| r.role_id)
                    .collect();
                let mut out = Vec::new();
                for id in ids {
                    if let Some(role) = roles::Entity::find_by_id(id)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        out.push(to_role_info(role));
                    }
                }
                Ok(out)
            }
        })
    }

    // ── personal keys & grants ──────────────────────────────────────────────

    /// Create a personal access key bound to the given projects.
    /// `expires_in_days` (optional) sets `expires_at` for key rotation.
    /// Returns the plaintext key (shown exactly once).
    pub fn create_personal_key(
        &self,
        owner_user_id: i64,
        project_ids: &[String],
        expires_in_days: Option<u32>,
    ) -> AdminResult<(i64, String)> {
        let expires_at = expires_in_days.map(|days| {
            db_compat_sdk::types::from_timestamp(now_utc().timestamp() + (days as i64) * 86_400)
                .expect("valid expiry timestamp")
        });
        let plain = keys::generate();
        let key_prefix = keys::display_prefix(&plain);
        let key_hash = keys::hash(&plain);
        let key_id = run_async({
            let client = Arc::clone(&self.client);
            let project_ids = project_ids.to_vec();
            async move {
                let db = client.connection();
                let key = access_keys::ActiveModel {
                    department_id: Set(None),
                    owner_user_id: Set(Some(owner_user_id)),
                    key_prefix: Set(key_prefix),
                    key_hash: Set(key_hash),
                    created_at: Set(now_utc()),
                    last_used_at: Set(None),
                    revoked_at: Set(None),
                    expires_at: Set(expires_at),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                for project in project_ids {
                    key_projects::ActiveModel {
                        access_key_id: Set(key.id),
                        project: Set(project),
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok::<i64, AdminError>(key.id)
            }
        })?;
        Ok((key_id, plain))
    }

    /// A user's personal keys (with bound projects + grants).
    pub fn list_personal_keys(&self, owner_user_id: i64) -> AdminResult<Vec<PersonalKeyInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let keys = access_keys::Entity::find()
                    .filter(access_keys::Column::OwnerUserId.eq(owner_user_id))
                    .order_by_desc(access_keys::Column::Id)
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let mut out = Vec::with_capacity(keys.len());
                for k in keys {
                    let projects: Vec<String> = key_projects::Entity::find()
                        .filter(key_projects::Column::AccessKeyId.eq(k.id))
                        .all(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .into_iter()
                        .map(|p| p.project)
                        .collect();
                    let grants: Vec<GrantInfo> = key_grants::Entity::find()
                        .filter(key_grants::Column::AccessKeyId.eq(k.id))
                        .order_by_asc(key_grants::Column::Id)
                        .all(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .into_iter()
                        .map(|g| GrantInfo {
                            id: g.id,
                            access_key_id: g.access_key_id,
                            grant_type: g.grant_type,
                            target_id: g.target_id,
                            granted_by: g.granted_by,
                            created_at: g.created_at.to_string(),
                        })
                        .collect();
                    out.push(PersonalKeyInfo {
                        id: k.id,
                        key_prefix: k.key_prefix,
                        created_at: k.created_at.to_string(),
                        last_used_at: k.last_used_at.map(|t| t.to_string()),
                        revoked: k.revoked_at.is_some(),
                        expires_at: k.expires_at.map(|t| t.to_string()),
                        projects,
                        grants,
                    });
                }
                Ok(out)
            }
        })
    }

    /// Rebind a personal key's projects (owner-only).
    pub fn rebind_key_projects(
        &self,
        owner_user_id: i64,
        key_id: i64,
        project_ids: &[String],
    ) -> AdminResult<()> {
        self.require_own_key(owner_user_id, key_id)?;
        run_async({
            let client = Arc::clone(&self.client);
            let project_ids = project_ids.to_vec();
            async move {
                let db = client.connection();
                key_projects::Entity::delete_many()
                    .filter(key_projects::Column::AccessKeyId.eq(key_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                for project in project_ids {
                    key_projects::ActiveModel {
                        access_key_id: Set(key_id),
                        project: Set(project),
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// Reset a personal key: revoke the old one, issue a new one with the same
    /// bindings/grants/expiry (owner-only). Returns the new plaintext key.
    pub fn reset_personal_key(&self, owner_user_id: i64, key_id: i64) -> AdminResult<String> {
        let old = self.require_own_key(owner_user_id, key_id)?;
        let expires_at = old.expires_at;
        let (projects, grants) = run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let projects: Vec<String> = key_projects::Entity::find()
                    .filter(key_projects::Column::AccessKeyId.eq(key_id))
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .into_iter()
                    .map(|p| p.project)
                    .collect();
                let grants: Vec<(String, i64)> = key_grants::Entity::find()
                    .filter(key_grants::Column::AccessKeyId.eq(key_id))
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .into_iter()
                    .map(|g| (g.grant_type, g.target_id))
                    .collect();
                Ok((projects, grants))
            }
        })?;
        let plain = keys::generate();
        let key_prefix = keys::display_prefix(&plain);
        let key_hash = keys::hash(&plain);
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let mut old: access_keys::ActiveModel = old.into();
                old.revoked_at = Set(Some(now_utc()));
                old.update(db).await.map_err(|e| AdminError::Db(e.to_string()))?;

                let key = access_keys::ActiveModel {
                    department_id: Set(None),
                    owner_user_id: Set(Some(owner_user_id)),
                    key_prefix: Set(key_prefix),
                    key_hash: Set(key_hash),
                    created_at: Set(now_utc()),
                    last_used_at: Set(None),
                    revoked_at: Set(None),
                    expires_at: Set(expires_at),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                for project in projects {
                    key_projects::ActiveModel {
                        access_key_id: Set(key.id),
                        project: Set(project),
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                for (grant_type, target_id) in grants {
                    key_grants::ActiveModel {
                        access_key_id: Set(key.id),
                        grant_type: Set(grant_type),
                        target_id: Set(target_id),
                        granted_by: Set(owner_user_id),
                        created_at: Set(now_utc()),
                        ..Default::default()
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })?;
        self.invalidate_department_owner(owner_user_id);
        Ok(plain)
    }

    /// Revoke a personal key (owner-only).
    pub fn revoke_personal_key(&self, owner_user_id: i64, key_id: i64) -> AdminResult<()> {
        let key = self.require_own_key(owner_user_id, key_id)?;
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let mut active: access_keys::ActiveModel = key.into();
                active.revoked_at = Set(Some(now_utc()));
                active
                    .update(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })?;
        self.invalidate_department_owner(owner_user_id);
        Ok(())
    }

    /// Share a personal key with a department / role / user / workspace
    /// (owner-only). Workspace grants additionally require the owner to be a
    /// member of the workspace or a manager of its department.
    pub fn add_grant(
        &self,
        owner_user_id: i64,
        key_id: i64,
        grant_type: &str,
        target_id: i64,
    ) -> AdminResult<GrantInfo> {
        self.require_own_key(owner_user_id, key_id)?;
        match grant_type {
            "department" | "role" | "user" => {}
            "workspace" => {
                let ws = self.workspace_model(target_id)?;
                let ws = ws.ok_or_else(|| AdminError::NotFound(format!("workspace {target_id}")))?;
                let is_member = self.is_workspace_member(target_id, owner_user_id)?;
                let is_mgr = self.is_department_manager(ws.department_id, owner_user_id)?;
                if !is_member && !is_mgr {
                    return Err(AdminError::Other(format!(
                        "granting a key to workspace requires you to be a member of it \
                         (or a manager of its department)"
                    )));
                }
            }
            other => return Err(AdminError::Other(format!("invalid grant_type: {other}"))),
        }
        run_async({
            let client = Arc::clone(&self.client);
            let grant_type = grant_type.to_string();
            async move {
                let grant = key_grants::ActiveModel {
                    access_key_id: Set(key_id),
                    grant_type: Set(grant_type),
                    target_id: Set(target_id),
                    granted_by: Set(owner_user_id),
                    created_at: Set(now_utc()),
                    ..Default::default()
                }
                .insert(client.connection())
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(GrantInfo {
                    id: grant.id,
                    access_key_id: grant.access_key_id,
                    grant_type: grant.grant_type,
                    target_id: grant.target_id,
                    granted_by: grant.granted_by,
                    created_at: grant.created_at.to_string(),
                })
            }
        })
    }

    /// List grants on a key (owner-only).
    pub fn list_grants(&self, owner_user_id: i64, key_id: i64) -> AdminResult<Vec<GrantInfo>> {
        self.require_own_key(owner_user_id, key_id)?;
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = key_grants::Entity::find()
                    .filter(key_grants::Column::AccessKeyId.eq(key_id))
                    .order_by_asc(key_grants::Column::Id)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows
                    .into_iter()
                    .map(|g| GrantInfo {
                        id: g.id,
                        access_key_id: g.access_key_id,
                        grant_type: g.grant_type,
                        target_id: g.target_id,
                        granted_by: g.granted_by,
                        created_at: g.created_at.to_string(),
                    })
                    .collect())
            }
        })
    }

    /// Revoke a grant (owner-only).
    pub fn revoke_grant(
        &self,
        owner_user_id: i64,
        key_id: i64,
        grant_id: i64,
    ) -> AdminResult<()> {
        self.require_own_key(owner_user_id, key_id)?;
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                key_grants::Entity::delete_many()
                    .filter(key_grants::Column::Id.eq(grant_id))
                    .filter(key_grants::Column::AccessKeyId.eq(key_id))
                    .exec(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })
    }

    /// Load a key row, verifying it belongs to the user.
    fn require_own_key(&self, owner_user_id: i64, key_id: i64) -> AdminResult<access_keys::Model> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                access_keys::Entity::find_by_id(key_id)
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })?
        .filter(|k| k.owner_user_id == Some(owner_user_id))
        .ok_or_else(|| AdminError::NotFound(format!("key {key_id}")))
    }

    /// Drop auth-cache entries for a user's personal keys (after reset/revoke).
    fn invalidate_department_owner(&self, _owner_user_id: i64) {
        // The auth cache is keyed by key hash; reset/revoke already invalidates
        // via TTL (60s). Personal keys are resolved per call anyway — nothing
        // to do here beyond the TTL guard.
    }

    // ── presenter & authorization ───────────────────────────────────────────

    /// Resolve the presenter of a call from the presented access key + bearer
    /// token + optionally declared department (x-department-id header).
    ///
    /// Authorization matrix:
    ///   - personal key: presenter must be the owner or match a grant
    ///     (`user` / `role` / `department` / `workspace`); scope = bound
    ///     projects;
    ///   - department key: presenter department must match the key; scope =
    ///     the department's repositories (legacy/ASA path);
    ///   - expired keys are rejected for both kinds;
    ///   - no key: open mode (auth_required=false) or rejected.
    pub fn resolve_presenter(
        &self,
        access_key: Option<&str>,
        user_token: Option<&str>,
        declared_department: Option<i64>,
    ) -> AdminResult<Presenter> {
        let mut presenter = Presenter::default();

        // 1. Identity from the bearer token (optional).
        if let Some(token) = user_token.filter(|t| !t.trim().is_empty()) {
            let user = self.verify_token(token)?;
            let roles = self.user_roles(user.id)?;
            let workspaces = self.user_workspaces(user.id)?;
            presenter.user = Some(user);
            presenter.roles = roles;
            presenter.workspaces = workspaces;
        }

        // 2. Access key.
        match access_key {
            Some(key) if !key.trim().is_empty() => {
                let key_row = self.find_key_by_hash(&keys::hash(key))?;
                let key_row = key_row.ok_or(AdminError::InvalidKey)?;
                if key_row.revoked_at.is_some() {
                    return Err(AdminError::RevokedKey);
                }
                if let Some(exp) = key_row.expires_at {
                    if exp < now_utc() {
                        return Err(AdminError::ExpiredKey);
                    }
                }
                if let Some(owner) = key_row.owner_user_id {
                    // Personal key: owner or grantee only.
                    let user = presenter
                        .user
                        .clone()
                        .ok_or(AdminError::InvalidKey)?; // "personal key requires login"
                    let dept = declared_department.or(presenter.department.as_ref().map(|t| t.department_id));
                    if user.id != owner
                        && !self.key_granted_to(
                            key_row.id,
                            user.id,
                            &presenter.roles,
                            dept,
                            &presenter.workspaces,
                        )?
                    {
                        return Err(AdminError::Unauthorized);
                    }
                    let projects = self.key_bound_projects(key_row.id)?;
                    presenter.key = Some(KeyScope {
                        access_key_id: key_row.id,
                        owner_user_id: Some(owner),
                        department_id: None,
                        projects,
                    });
                } else {
                    // Department key (legacy/ASA path).
                    let dept_id = key_row
                        .department_id
                        .ok_or(AdminError::InvalidKey)?;
                    let dept = run_async({
                        let client = Arc::clone(&self.client);
                        async move {
                            departments::Entity::find_by_id(dept_id)
                                .one(client.connection())
                                .await
                                .map_err(|e| AdminError::Db(e.to_string()))
                        }
                    })?
                    .ok_or_else(|| AdminError::NotFound(format!("department {dept_id}")))?;
                    presenter.department = Some(Tenant {
                        department_id: dept.id,
                        department_name: dept.name,
                    });
                    presenter.key = Some(KeyScope {
                        access_key_id: key_row.id,
                        owner_user_id: None,
                        department_id: Some(dept_id),
                        projects: Vec::new(),
                    });
                }
            }
            _ if self.cfg.auth_required => {
                // No key: an authenticated user may still run create-type
                // operations (index_repository builds their own graph); every
                // project-scoped tool is rejected later by authorize_project
                // (no key scope).
                if presenter.user.is_some() {
                    return Ok(presenter);
                }
                return Err(AdminError::InvalidKey);
            }
            _ => presenter.open_mode = true,
        }
        Ok(presenter)
    }

    /// Whether a project is visible to the presenter.
    pub fn authorize_project(&self, presenter: &Presenter, project: &str) -> AdminResult<()> {
        if presenter.open_mode {
            return Ok(());
        }
        let Some(scope) = &presenter.key else {
            return Err(AdminError::Unauthorized);
        };
        if scope.owner_user_id.is_some() {
            // Personal key: project must be in the key's bound set.
            if scope.projects.iter().any(|p| p == project) {
                Ok(())
            } else {
                Err(AdminError::Unauthorized)
            }
        } else if let Some(dept) = &presenter.department {
            // Department key: repository binding (legacy).
            if self.can_access_project(project, dept)? {
                Ok(())
            } else {
                Err(AdminError::Unauthorized)
            }
        } else {
            Err(AdminError::Unauthorized)
        }
    }

    /// Projects visible to the presenter (for list_projects filtering).
    pub fn presenter_projects(&self, presenter: &Presenter) -> AdminResult<Vec<RepoSummary>> {
        if presenter.open_mode {
            return Ok(Vec::new()); // open mode = caller lists everything
        }
        let Some(scope) = &presenter.key else {
            return Ok(Vec::new());
        };
        if scope.owner_user_id.is_some() {
            let mut out = Vec::new();
            for project in &scope.projects {
                if let Ok(Some(repo)) = self.repo_summary(project) {
                    out.push(repo);
                }
            }
            Ok(out)
        } else if let Some(dept) = &presenter.department {
            self.list_projects_for(dept.department_id)
        } else {
            Ok(Vec::new())
        }
    }

    /// Register a repository owned by a user (personal knowledge graph).
    pub fn register_user_repository(
        &self,
        owner_user_id: i64,
        project: &str,
        root_path: &str,
    ) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let project = project.to_string();
            let root_path = root_path.to_string();
            async move {
                let db = client.connection();
                let existing = repositories::Entity::find_by_id(&project)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                if let Some(repo) = existing {
                    let mut active: repositories::ActiveModel = repo.into();
                    active.owner_user_id = Set(Some(owner_user_id));
                    active.root_path = Set(root_path);
                    active.indexed_at = Set(Some(now_utc()));
                    active
                        .update(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                } else {
                    repositories::ActiveModel {
                        project: Set(project),
                        department_id: Set(None),
                        owner_user_id: Set(Some(owner_user_id)),
                        root_path: Set(root_path),
                        indexed_at: Set(Some(now_utc())),
                        created_at: Set(now_utc()),
                        ..Default::default()
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// A user's own projects.
    pub fn my_projects(&self, owner_user_id: i64) -> AdminResult<Vec<RepoSummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let repos = repositories::Entity::find()
                    .filter(repositories::Column::OwnerUserId.eq(owner_user_id))
                    .order_by_asc(repositories::Column::Project)
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(repos
                    .into_iter()
                    .map(|r| RepoSummary {
                        project: r.project,
                        department_id: r.department_id,
                        root_path: r.root_path,
                        indexed_at: r.indexed_at,
                    })
                    .collect())
            }
        })
    }

    /// Grant-target directory for the share dialog (departments, roles,
    /// users, workspaces).
    pub fn directory(&self) -> AdminResult<Directory> {
        Ok(Directory {
            departments: self.list_departments()?,
            roles: self.list_roles()?,
            users: self.list_users()?,
            workspaces: self.list_workspaces(None)?,
        })
    }

    // ── organization: workspaces & department managers (V1.1) ───────────────

    /// Create a workspace under a department. The caller layer must verify the
    /// creator is a manager of the department (or an admin).
    pub fn create_workspace(
        &self,
        department_id: i64,
        name: &str,
        description: &str,
        created_by: i64,
    ) -> AdminResult<WorkspaceInfo> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AdminError::Other("workspace name is required".into()));
        }
        run_async({
            let client = Arc::clone(&self.client);
            let name = name.to_string();
            let description = description.to_string();
            async move {
                let db = client.connection();
                departments::Entity::find_by_id(department_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .ok_or_else(|| AdminError::NotFound(format!("department {department_id}")))?;
                let ws = workspaces::ActiveModel {
                    department_id: Set(department_id),
                    name: Set(name),
                    description: Set(if description.is_empty() {
                        None
                    } else {
                        Some(description)
                    }),
                    created_by: Set(created_by),
                    created_at: Set(now_utc()),
                    ..Default::default()
                }
                .insert(db)
                .await
                .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(WorkspaceInfo {
                    id: ws.id,
                    department_id: ws.department_id,
                    name: ws.name,
                    description: ws.description,
                    created_by: ws.created_by,
                    created_at: ws.created_at.to_string(),
                    member_count: 0,
                })
            }
        })
    }

    /// All workspaces of a department (or all, when `department_id` is None).
    pub fn list_workspaces(&self, department_id: Option<i64>) -> AdminResult<Vec<WorkspaceInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let mut query = workspaces::Entity::find();
                if let Some(dept) = department_id {
                    query = query.filter(workspaces::Column::DepartmentId.eq(dept));
                }
                let rows = query
                    .order_by_desc(workspaces::Column::Id)
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let mut out = Vec::with_capacity(rows.len());
                for ws in rows {
                    let count = workspace_members::Entity::find()
                        .filter(workspace_members::Column::WorkspaceId.eq(ws.id))
                        .count(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?;
                    out.push(WorkspaceInfo {
                        id: ws.id,
                        department_id: ws.department_id,
                        name: ws.name,
                        description: ws.description,
                        created_by: ws.created_by,
                        created_at: ws.created_at.to_string(),
                        member_count: count,
                    });
                }
                Ok(out)
            }
        })
    }

    /// One workspace with its member count.
    pub fn workspace_detail(&self, workspace_id: i64) -> AdminResult<WorkspaceInfo> {
        let ws = self
            .workspace_model(workspace_id)?
            .ok_or_else(|| AdminError::NotFound(format!("workspace {workspace_id}")))?;
        let members = self.list_workspace_members(workspace_id)?;
        Ok(WorkspaceInfo {
            id: ws.id,
            department_id: ws.department_id,
            name: ws.name,
            description: ws.description,
            created_by: ws.created_by,
            created_at: ws.created_at.to_string(),
            member_count: members.len() as u64,
        })
    }

    /// Delete a workspace and its memberships.
    pub fn delete_workspace(&self, workspace_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                workspace_members::Entity::delete_many()
                    .filter(workspace_members::Column::WorkspaceId.eq(workspace_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                let res = workspaces::Entity::delete_by_id(workspace_id)
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(res.rows_affected > 0)
            }
        })
    }

    /// Pull users into a workspace. Every member must belong to the
    /// workspace's department — workspaces never span departments (enforced
    /// here, not just in the UI). Already-invited users are skipped.
    /// Returns the number of members added.
    pub fn add_workspace_members(
        &self,
        workspace_id: i64,
        user_ids: &[i64],
        joined_by: i64,
    ) -> AdminResult<usize> {
        let ws = self
            .workspace_model(workspace_id)?
            .ok_or_else(|| AdminError::NotFound(format!("workspace {workspace_id}")))?;
        let mut added = 0usize;
        for &uid in user_ids {
            let user = run_async({
                let client = Arc::clone(&self.client);
                async move {
                    users::Entity::find_by_id(uid)
                        .one(client.connection())
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))
                }
            })?;
            let Some(user) = user else {
                return Err(AdminError::NotFound(format!("user {uid}")));
            };
            if user.department_id != Some(ws.department_id) {
                return Err(AdminError::Other(format!(
                    "user {uid} is not in the workspace's department — \
                     workspaces cannot span departments"
                )));
            }
            if self.is_workspace_member(workspace_id, uid)? {
                continue; // already invited
            }
            run_async({
                let client = Arc::clone(&self.client);
                async move {
                    workspace_members::ActiveModel {
                        workspace_id: Set(workspace_id),
                        user_id: Set(uid),
                        joined_by: Set(joined_by),
                        joined_at: Set(now_utc()),
                    }
                    .insert(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                    Ok::<(), AdminError>(())
                }
            })?;
            added += 1;
        }
        Ok(added)
    }

    /// Remove a member from a workspace. Returns false when the membership
    /// did not exist.
    pub fn remove_workspace_member(&self, workspace_id: i64, user_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let res = workspace_members::Entity::delete_many()
                    .filter(workspace_members::Column::WorkspaceId.eq(workspace_id))
                    .filter(workspace_members::Column::UserId.eq(user_id))
                    .exec(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(res.rows_affected > 0)
            }
        })
    }

    /// Members of a workspace.
    pub fn list_workspace_members(&self, workspace_id: i64) -> AdminResult<Vec<UserInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let ids: Vec<i64> = workspace_members::Entity::find()
                    .filter(workspace_members::Column::WorkspaceId.eq(workspace_id))
                    .order_by_asc(workspace_members::Column::UserId)
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .into_iter()
                    .map(|m| m.user_id)
                    .collect();
                let mut out = Vec::with_capacity(ids.len());
                for id in ids {
                    if let Some(user) = users::Entity::find_by_id(id)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        out.push(to_user_info(user));
                    }
                }
                Ok(out)
            }
        })
    }

    /// Workspaces the user is a member of.
    pub fn user_workspaces(&self, user_id: i64) -> AdminResult<Vec<WorkspaceInfo>> {
        let ids: Vec<i64> = run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = workspace_members::Entity::find()
                    .filter(workspace_members::Column::UserId.eq(user_id))
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(|m| m.workspace_id).collect::<Vec<i64>>())
            }
        })?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(ws) = self.workspace_detail(id) {
                out.push(ws);
            }
        }
        Ok(out)
    }

    /// Whether the user is a member of the workspace.
    pub fn is_workspace_member(&self, workspace_id: i64, user_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let count = workspace_members::Entity::find()
                    .filter(workspace_members::Column::WorkspaceId.eq(workspace_id))
                    .filter(workspace_members::Column::UserId.eq(user_id))
                    .count(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(count > 0)
            }
        })
    }

    /// Whether the user is a manager of the department (部门主管).
    pub fn is_department_manager(&self, department_id: i64, user_id: i64) -> AdminResult<bool> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let count = department_managers::Entity::find()
                    .filter(department_managers::Column::DepartmentId.eq(department_id))
                    .filter(department_managers::Column::UserId.eq(user_id))
                    .count(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(count > 0)
            }
        })
    }

    /// Replace a department's manager set (admin operation). All user ids must
    /// exist; the department must exist.
    pub fn set_department_managers(
        &self,
        department_id: i64,
        user_ids: &[i64],
        granted_by: i64,
    ) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            let user_ids = user_ids.to_vec();
            async move {
                let db = client.connection();
                departments::Entity::find_by_id(department_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .ok_or_else(|| AdminError::NotFound(format!("department {department_id}")))?;
                for &uid in &user_ids {
                    users::Entity::find_by_id(uid)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .ok_or_else(|| AdminError::NotFound(format!("user {uid}")))?;
                }
                department_managers::Entity::delete_many()
                    .filter(department_managers::Column::DepartmentId.eq(department_id))
                    .exec(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                for &uid in &user_ids {
                    department_managers::ActiveModel {
                        department_id: Set(department_id),
                        user_id: Set(uid),
                        granted_by: Set(granted_by),
                        created_at: Set(now_utc()),
                    }
                    .insert(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                }
                Ok(())
            }
        })
    }

    /// Managers of a department.
    pub fn department_managers(&self, department_id: i64) -> AdminResult<Vec<UserInfo>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let ids: Vec<i64> = department_managers::Entity::find()
                    .filter(department_managers::Column::DepartmentId.eq(department_id))
                    .order_by_asc(department_managers::Column::UserId)
                    .all(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .into_iter()
                    .map(|m| m.user_id)
                    .collect();
                let mut out = Vec::with_capacity(ids.len());
                for id in ids {
                    if let Some(user) = users::Entity::find_by_id(id)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                    {
                        out.push(to_user_info(user));
                    }
                }
                Ok(out)
            }
        })
    }

    /// Departments the user manages (for the Org UI "我是主管" view).
    pub fn managed_departments(&self, user_id: i64) -> AdminResult<Vec<DeptSummary>> {
        let ids: Vec<i64> = run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = department_managers::Entity::find()
                    .filter(department_managers::Column::UserId.eq(user_id))
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(|m| m.department_id).collect::<Vec<i64>>())
            }
        })?;
        let all = self.list_departments()?;
        Ok(all.into_iter().filter(|d| ids.contains(&d.id)).collect())
    }

    /// Assign (or clear) a user's home department. Validates both rows exist.
    pub fn set_user_department(
        &self,
        user_id: i64,
        department_id: Option<i64>,
    ) -> AdminResult<()> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let db = client.connection();
                let user = users::Entity::find_by_id(user_id)
                    .one(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?
                    .ok_or_else(|| AdminError::NotFound(format!("user {user_id}")))?;
                if let Some(dept) = department_id {
                    departments::Entity::find_by_id(dept)
                        .one(db)
                        .await
                        .map_err(|e| AdminError::Db(e.to_string()))?
                        .ok_or_else(|| AdminError::NotFound(format!("department {dept}")))?;
                }
                let mut active: users::ActiveModel = user.into();
                active.department_id = Set(department_id);
                active.updated_at = Set(now_utc());
                active
                    .update(db)
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(())
            }
        })
    }

    // ── internals ───────────────────────────────────────────────────────────

    fn workspace_model(&self, workspace_id: i64) -> AdminResult<Option<workspaces::Model>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                workspaces::Entity::find_by_id(workspace_id)
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })
    }

    fn find_key_by_hash(&self, key_hash: &str) -> AdminResult<Option<access_keys::Model>> {
        run_async({
            let client = Arc::clone(&self.client);
            let key_hash = key_hash.to_string();
            async move {
                access_keys::Entity::find()
                    .filter(access_keys::Column::KeyHash.eq(&key_hash))
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })
    }

    fn key_bound_projects(&self, key_id: i64) -> AdminResult<Vec<String>> {
        run_async({
            let client = Arc::clone(&self.client);
            async move {
                let rows = key_projects::Entity::find()
                    .filter(key_projects::Column::AccessKeyId.eq(key_id))
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(rows.into_iter().map(|p| p.project).collect())
            }
        })
    }

    /// Whether the key is granted to the presenter (user id / roles / dept /
    /// workspace memberships).
    fn key_granted_to(
        &self,
        key_id: i64,
        user_id: i64,
        roles: &[RoleInfo],
        department_id: Option<i64>,
        workspaces: &[WorkspaceInfo],
    ) -> AdminResult<bool> {
        let grants = run_async({
            let client = Arc::clone(&self.client);
            async move {
                key_grants::Entity::find()
                    .filter(key_grants::Column::AccessKeyId.eq(key_id))
                    .all(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))
            }
        })?;
        for g in grants {
            match g.grant_type.as_str() {
                "user" => {
                    if g.target_id == user_id {
                        return Ok(true);
                    }
                }
                "role" => {
                    if roles.iter().any(|r| r.id == g.target_id) {
                        return Ok(true);
                    }
                }
                "department" => {
                    if department_id == Some(g.target_id) {
                        return Ok(true);
                    }
                }
                "workspace" => {
                    if workspaces.iter().any(|w| w.id == g.target_id) {
                        return Ok(true);
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }

    fn repo_summary(&self, project: &str) -> AdminResult<Option<RepoSummary>> {
        run_async({
            let client = Arc::clone(&self.client);
            let project = project.to_string();
            async move {
                let repo = repositories::Entity::find_by_id(&project)
                    .one(client.connection())
                    .await
                    .map_err(|e| AdminError::Db(e.to_string()))?;
                Ok(repo.map(|r| RepoSummary {
                    project: r.project,
                    department_id: r.department_id,
                    root_path: r.root_path,
                    indexed_at: r.indexed_at,
                }))
            }
        })
    }
}

// ── conversions ─────────────────────────────────────────────────────────────

fn to_user_info(u: users::Model) -> UserInfo {
    UserInfo {
        id: u.id,
        username: u.username,
        display_name: u.display_name,
        department_id: u.department_id,
        status: u.status.unwrap_or_else(|| "active".to_string()),
        created_at: u.created_at.to_string(),
    }
}

fn to_invitation_info(i: invitations::Model) -> InvitationInfo {
    let now = now_utc();
    let state = if i.used_by.is_some() {
        "used"
    } else if i.expires_at.is_some_and(|exp| exp < now) {
        "expired"
    } else {
        "unused"
    };
    InvitationInfo {
        id: i.id,
        department_id: i.department_id,
        code: i.code,
        created_by: i.created_by,
        expires_at: i.expires_at.map(|t| t.to_string()),
        used_by: i.used_by,
        used_at: i.used_at.map(|t| t.to_string()),
        created_at: i.created_at.to_string(),
        state: state.to_string(),
    }
}

fn to_role_info(r: roles::Model) -> RoleInfo {
    RoleInfo {
        id: r.id,
        name: r.name,
        description: r.description,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use std::sync::Arc;

    fn test_db() -> AdminDb {
        let dir = tempfile::tempdir().expect("tempdir");
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("acct.db").to_string_lossy().replace('\\', "/")
        );
        AdminDb::connect(&Config {
            db_url: url,
            auth_required: true,
            admin_api_key: None,
            self_register: true,
        })
        .expect("connect test db")
    }

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password("s3cret-pass").unwrap();
        assert!(h.starts_with("$argon2"), "PHC format: {h}");
        assert!(verify_password("s3cret-pass", &h));
        assert!(!verify_password("wrong", &h));
    }

    #[test]
    fn user_login_and_token_lifecycle() {
        let db = test_db();
        let u = db.create_user("alice", "password123", "Alice").unwrap();
        assert_eq!(u.username, "alice");

        // Duplicate username rejected.
        assert!(db.create_user("alice", "password123", "x").is_err());
        // Short password rejected.
        assert!(db.create_user("bob", "short", "x").is_err());

        // Login → token works; wrong password uniformly rejected.
        let (_, token) = db.login("alice", "password123").unwrap();
        assert!(token.starts_with("cbm_ut_"));
        assert!(db.login("alice", "nope").is_err());
        assert!(db.login("ghost", "password123").is_err());

        let me = db.verify_token(&token).unwrap();
        assert_eq!(me.id, u.id);
        // Logout revokes.
        db.revoke_token(&token).unwrap();
        assert!(db.verify_token(&token).is_err());
    }

    #[test]
    fn roles_assignment_and_lookup() {
        let db = test_db();
        let role = db.create_role("engineer", "writes code").unwrap();
        let u = db.create_user("carol", "password123", "Carol").unwrap();
        assert!(db.user_roles(u.id).unwrap().is_empty());

        db.set_user_roles(u.id, &[role.id]).unwrap();
        let roles = db.user_roles(u.id).unwrap();
        assert_eq!(roles.len(), 1);
        assert_eq!(roles[0].name, "engineer");
    }

    #[test]
    fn personal_key_authorization_matrix() {
        let db = test_db();
        let owner = db.create_user("owner", "password123", "Owner").unwrap();
        let alice = db.create_user("alice", "password123", "Alice").unwrap();
        let bob = db.create_user("bob", "password123", "Bob").unwrap();
        let eng = db.create_role("engineer", "").unwrap();
        let (dept, _dept_key) = db.create_department("QA", "").unwrap();
        db.set_user_roles(bob.id, &[eng.id]).unwrap();

        // Owner creates a personal key bound to two projects.
        let (key_id, plain) = db
            .create_personal_key(owner.id, &["proj-a".into(), "proj-b".into()], None)
            .unwrap();
        assert!(plain.starts_with(crate::keys::KEY_PREFIX));

        // Owner can access; grants resolve from their own token.
        let owner_tok = db.issue_token(owner.id).unwrap();
        let alice_tok = db.issue_token(alice.id).unwrap();
        let bob_tok = db.issue_token(bob.id).unwrap();

        let p_owner = db
            .resolve_presenter(Some(&plain), Some(&owner_tok), None)
            .unwrap();
        assert!(db.authorize_project(&p_owner, "proj-a").is_ok());
        // Unbound project denied.
        assert!(db.authorize_project(&p_owner, "proj-x").is_err());

        // Alice (no grant) denied at resolution (fail-fast).
        assert!(db
            .resolve_presenter(Some(&plain), Some(&alice_tok), None)
            .is_err());

        // Grant to user alice → allowed.
        db.add_grant(owner.id, key_id, "user", alice.id).unwrap();
        let p_alice = db
            .resolve_presenter(Some(&plain), Some(&alice_tok), None)
            .unwrap();
        assert!(db.authorize_project(&p_alice, "proj-a").is_ok());

        // Grant to role engineer → bob (role holder) allowed.
        db.add_grant(owner.id, key_id, "role", eng.id).unwrap();
        let p_bob = db
            .resolve_presenter(Some(&plain), Some(&bob_tok), None)
            .unwrap();
        assert!(db.authorize_project(&p_bob, "proj-b").is_ok());

        // Grant to department → presenter declaring that department allowed.
        db.add_grant(owner.id, key_id, "department", dept.id).unwrap();
        let p_dept = db
            .resolve_presenter(Some(&plain), Some(&alice_tok), Some(dept.id))
            .unwrap();
        assert!(db.authorize_project(&p_dept, "proj-a").is_ok());

        // Revoke the user grant → alice denied again (no dept declared).
        let grants = db.list_grants(owner.id, key_id).unwrap();
        let user_grant = grants.iter().find(|g| g.grant_type == "user").unwrap();
        db.revoke_grant(owner.id, key_id, user_grant.id).unwrap();
        assert!(db
            .resolve_presenter(Some(&plain), Some(&alice_tok), None)
            .is_err());

        // Key without login rejected (personal key requires identity).
        assert!(db.resolve_presenter(Some(&plain), None, None).is_err());

        // Non-owner cannot manage the key.
        assert!(db.add_grant(alice.id, key_id, "user", bob.id).is_err());

        // Reset keeps bindings; old key dies.
        let new_plain = db.reset_personal_key(owner.id, key_id).unwrap();
        assert!(db.resolve_presenter(Some(&plain), Some(&owner_tok), None).is_err());
        let p_new = db
            .resolve_presenter(Some(&new_plain), Some(&owner_tok), None)
            .unwrap();
        assert!(db.authorize_project(&p_new, "proj-a").is_ok());
    }

    #[test]
    fn department_key_legacy_path_unchanged() {
        let db = test_db();
        let (dept, dept_key) = db.create_department("DeptA", "").unwrap();
        db.register_repository(dept.id, "proj-x", "/repo/x").unwrap();

        let p = db.resolve_presenter(Some(&dept_key), None, None).unwrap();
        assert!(p.department.is_some());
        assert!(db.authorize_project(&p, "proj-x").is_ok());
        assert!(db.authorize_project(&p, "other").is_err());

        // Wrong key rejected; missing key rejected under enforcement.
        assert!(db.resolve_presenter(Some("cbm_bogus"), None, None).is_err());
        assert!(db.resolve_presenter(None, None, None).is_err());
    }

    #[test]
    fn directory_lists_grant_targets() {
        let db = test_db();
        let _ = db.create_user("dave", "password123", "Dave").unwrap();
        let _ = db.create_role("viewer", "").unwrap();
        let _ = db.create_department("Ops", "").unwrap();
        let dir = db.directory().unwrap();
        assert_eq!(dir.users.len(), 1);
        assert_eq!(dir.roles.len(), 2); // seeded superuser + viewer
        assert_eq!(dir.departments.len(), 1);
        assert_eq!(dir.workspaces.len(), 0);
    }

    #[test]
    fn workspace_lifecycle_and_same_department_enforcement() {
        let db = test_db();
        let (dept_a, _) = db.create_department("研发部", "").unwrap();
        let (dept_b, _) = db.create_department("测试部", "").unwrap();

        let mgr = db.create_user("mgr", "password123", "主管").unwrap();
        let alice = db.create_user("alice", "password123", "Alice").unwrap();
        let bob = db.create_user("bob", "password123", "Bob").unwrap();

        // Users must be assigned to departments before joining workspaces.
        db.set_user_department(alice.id, Some(dept_a.id)).unwrap();
        db.set_user_department(bob.id, Some(dept_b.id)).unwrap();
        assert_eq!(db.list_users().unwrap()[0].department_id, None);

        // Manager role is explicit, not implicit.
        assert!(!db.is_department_manager(dept_a.id, mgr.id).unwrap());
        db.set_department_managers(dept_a.id, &[mgr.id], 0).unwrap();
        assert!(db.is_department_manager(dept_a.id, mgr.id).unwrap());
        assert_eq!(db.department_managers(dept_a.id).unwrap().len(), 1);
        assert_eq!(db.managed_departments(mgr.id).unwrap()[0].id, dept_a.id);

        // Create a workspace; creator is recorded.
        let ws = db
            .create_workspace(dept_a.id, "平台组", "", mgr.id)
            .unwrap();
        assert_eq!(ws.member_count, 0);
        assert_eq!(db.list_workspaces(Some(dept_a.id)).unwrap().len(), 1);
        assert_eq!(db.list_workspaces(None).unwrap().len(), 1);

        // Alice (same department) joins; Bob (other department) is rejected.
        db.add_workspace_members(ws.id, &[alice.id], mgr.id).unwrap();
        assert!(matches!(
            db.add_workspace_members(ws.id, &[bob.id], mgr.id),
            Err(AdminError::Other(_))
        ));
        // Duplicate invite is a no-op.
        db.add_workspace_members(ws.id, &[alice.id], mgr.id).unwrap();
        assert_eq!(db.list_workspace_members(ws.id).unwrap().len(), 1);

        let detail = db.workspace_detail(ws.id).unwrap();
        assert_eq!(detail.member_count, 1);
        // The member sees the workspace in their own list.
        assert_eq!(db.user_workspaces(alice.id).unwrap().len(), 1);
        assert!(db.user_workspaces(bob.id).unwrap().is_empty());
        assert!(db.is_workspace_member(ws.id, alice.id).unwrap());

        // Remove + delete.
        assert!(db.remove_workspace_member(ws.id, alice.id).unwrap());
        assert!(db.delete_workspace(ws.id).unwrap());
        assert!(db.workspace_detail(ws.id).is_err());
        assert!(db.list_workspaces(None).unwrap().is_empty());
    }

    #[test]
    fn workspace_grant_authorizes_members_only() {
        let db = test_db();
        let (dept, _) = db.create_department("部门A", "").unwrap();
        let owner = db.create_user("owner", "password123", "Owner").unwrap();
        let member = db.create_user("member", "password123", "Member").unwrap();
        let outsider = db.create_user("outsider", "password123", "Outsider").unwrap();
        db.set_user_department(owner.id, Some(dept.id)).unwrap();
        db.set_user_department(member.id, Some(dept.id)).unwrap();
        db.set_user_department(outsider.id, Some(dept.id)).unwrap();
        let ws = db.create_workspace(dept.id, "小组", "", owner.id).unwrap();
        db.add_workspace_members(ws.id, &[member.id], owner.id).unwrap();

        // Owner must be a member (or manager) of the workspace to grant to it.
        assert!(matches!(
            db.add_grant(owner.id, 1, "workspace", ws.id),
            Err(AdminError::NotFound(_)) // no such key yet
        ));

        let (key_id, plain) = db
            .create_personal_key(owner.id, &["proj-w".into()], None)
            .unwrap();

        // Owner is NOT a member of the workspace → cannot grant to it.
        assert!(matches!(
            db.add_grant(owner.id, key_id, "workspace", ws.id),
            Err(AdminError::Other(_))
        ));

        // Make the owner a manager of the department → grant succeeds.
        db.set_department_managers(dept.id, &[owner.id], 0).unwrap();
        db.add_grant(owner.id, key_id, "workspace", ws.id).unwrap();

        let member_tok = db.issue_token(member.id).unwrap();
        let outsider_tok = db.issue_token(outsider.id).unwrap();

        // Workspace member resolves the key; outsider is denied.
        let p_member = db
            .resolve_presenter(Some(&plain), Some(&member_tok), None)
            .unwrap();
        assert!(db.authorize_project(&p_member, "proj-w").is_ok());
        assert!(db
            .resolve_presenter(Some(&plain), Some(&outsider_tok), None)
            .is_err());

        // Remove the member → their access dies with the membership.
        db.remove_workspace_member(ws.id, member.id).unwrap();
        assert!(db
            .resolve_presenter(Some(&plain), Some(&member_tok), None)
            .is_err());
    }

    #[test]
    fn personal_key_expiry_is_enforced() {
        let db = test_db();
        let owner = db.create_user("expowner", "password123", "Owner").unwrap();

        // 30-day key: valid now.
        let (key30_id, plain30) = db
            .create_personal_key(owner.id, &["proj-e".into()], Some(30))
            .unwrap();
        let tok = db.issue_token(owner.id).unwrap();
        let p = db.resolve_presenter(Some(&plain30), Some(&tok), None).unwrap();
        assert!(db.authorize_project(&p, "proj-e").is_ok());

        // 0-day key: expired immediately (from_timestamp of "now" < now).
        let (_, plain0) = db
            .create_personal_key(owner.id, &["proj-e".into()], Some(0))
            .unwrap();
        assert!(matches!(
            db.resolve_presenter(Some(&plain0), Some(&tok), None),
            Err(AdminError::ExpiredKey)
        ));

        // Expiry survives a reset (rotation keeps the same lifecycle).
        let keys = db.list_personal_keys(owner.id).unwrap();
        let key30 = keys.iter().find(|k| k.id == key30_id).unwrap();
        assert!(key30.expires_at.is_some());
        let new_plain = db.reset_personal_key(owner.id, key30_id).unwrap();
        let p2 = db.resolve_presenter(Some(&new_plain), Some(&tok), None).unwrap();
        assert!(db.authorize_project(&p2, "proj-e").is_ok());
    }

    #[test]
    fn register_invite_vs_self_service_flow() {
        let db = test_db();
        let (dept, _) = db.create_department("研发部", "").unwrap();

        // Invite-scoped registration → active + department + auto token.
        let inv = db.create_invitation(Some(dept.id), None, 0).unwrap();
        assert!(inv.code.starts_with("cbm_inv_"));
        assert_eq!(inv.state, "unused");
        let (user, token) = db.register("newbie", "password123", "Newbie", Some(&inv.code)).unwrap();
        assert_eq!(user.status, "active");
        assert_eq!(user.department_id, Some(dept.id));
        let token = token.expect("active registration issues a token");
        assert!(db.verify_token(&token).is_ok());

        // Code is single-use: a second registration is rejected.
        assert!(matches!(
            db.register("sneaky", "password123", "X", Some(&inv.code)),
            Err(AdminError::Other(_))
        ));

        // Self-registration (no code) → pending, no token, login gated.
        let (user2, token2) = db.register("selfie", "password123", "Self", None).unwrap();
        assert_eq!(user2.status, "pending");
        assert!(token2.is_none());
        assert!(matches!(db.login("selfie", "password123"), Err(AdminError::AccountPending)));
        assert_eq!(db.pending_users().unwrap().len(), 1);

        // Approve → can log in.
        db.approve_user(user2.id, 0).unwrap();
        assert_eq!(db.list_users().unwrap().iter().find(|u| u.id == user2.id).unwrap().status, "active");
        assert!(db.login("selfie", "password123").is_ok());
        assert!(db.pending_users().unwrap().is_empty());

        // Disable → login refused AND existing token dies instantly.
        let (_, t2) = db.login("selfie", "password123").unwrap();
        db.set_user_status(user2.id, "disabled").unwrap();
        assert!(matches!(db.login("selfie", "password123"), Err(AdminError::AccountDisabled)));
        assert!(db.verify_token(&t2).is_err());
        db.set_user_status(user2.id, "active").unwrap();
        assert!(db.verify_token(&t2).is_err()); // sessions are not resurrected

        // CBM_SELF_REGISTER=false → no-code registration refused.
        let closed = AdminDb::connect(&Config {
            db_url: db.cfg.db_url.clone(),
            auth_required: true,
            admin_api_key: None,
            self_register: false,
        })
        .unwrap();
        assert!(matches!(
            closed.register("x", "password123", "X", None),
            Err(AdminError::Other(_))
        ));
        // …but a valid invite still works.
        let inv2 = closed.create_invitation(None, None, 0).unwrap();
        let (u3, _) = closed.register("invited", "password123", "Inv", Some(&inv2.code)).unwrap();
        assert_eq!(u3.status, "active");
    }

    #[test]
    fn invitation_expiry_and_states() {
        let db = test_db();
        // 0-day code → expired immediately.
        let inv0 = db.create_invitation(None, Some(0), 0).unwrap();
        assert_eq!(inv0.state, "expired");
        assert!(matches!(
            db.register("late", "password123", "Late", Some(&inv0.code)),
            Err(AdminError::Other(_))
        ));

        // 30-day code → unused until consumed, then used.
        let inv30 = db.create_invitation(None, Some(30), 0).unwrap();
        assert_eq!(inv30.state, "unused");
        let _ = db.register("ontime", "password123", "OnTime", Some(&inv30.code)).unwrap();
        let listed = db.list_invitations().unwrap();
        let used = listed.iter().find(|i| i.id == inv30.id).unwrap();
        assert_eq!(used.state, "used");
        assert!(used.used_by.is_some());
        assert!(used.used_at.is_some());

        // Bad code rejected.
        assert!(matches!(
            db.register("bogus", "password123", "B", Some("cbm_inv_deadbeef")),
            Err(AdminError::Other(_))
        ));
    }

    #[test]
    fn superuser_role_and_account_lifecycle() {
        let db = test_db();
        // Built-in role is seeded at connect.
        assert!(db.list_roles().unwrap().iter().any(|r| r.name == AdminDb::SUPERUSER_ROLE));
        // Idempotent seed.
        db.ensure_superuser_role().unwrap();
        assert_eq!(db.list_roles().unwrap().iter().filter(|r| r.name == AdminDb::SUPERUSER_ROLE).count(), 1);

        // Create a new superuser → has the role; can log in.
        let su = db.create_superuser("root", "password123", "平台管理员").unwrap();
        assert!(db.is_superuser(su.id).unwrap());
        let (_, token) = db.login("root", "password123").unwrap();
        assert!(db.verify_token(&token).is_ok());

        // Promote an existing (non-superuser) account without touching its password.
        let u = db.create_user("dev", "password123", "Dev").unwrap();
        assert!(!db.is_superuser(u.id).unwrap());
        let promoted = db.create_superuser("dev", "ignored-password", "").unwrap();
        assert!(db.is_superuser(promoted.id).unwrap());
        // Password unchanged — old one still works.
        assert!(db.login("dev", "password123").is_ok());

        // Re-running is idempotent (no duplicate role assignment).
        db.create_superuser("dev", "x", "").unwrap();
        assert!(db.is_superuser(promoted.id).unwrap());
        assert_eq!(db.user_roles(promoted.id).unwrap().iter().filter(|r| r.name == AdminDb::SUPERUSER_ROLE).count(), 1);
    }

    // Silence the unused-import lint for Arc in helper fns above.
    #[allow(dead_code)]
    fn _keep_arc(_: Arc<()>) {}
}
