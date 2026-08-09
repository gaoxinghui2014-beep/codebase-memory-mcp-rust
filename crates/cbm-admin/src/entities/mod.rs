//! sea-orm entities for the CBM admin DB (departments / access_keys /
//! repositories / users / roles / key grants / workspaces / managers).
//! Mirrors the asa-db schema where the two systems overlap.

pub mod access_keys;
pub mod app_clients;
pub mod audit_logs;
pub mod department_managers;
pub mod departments;
pub mod invitations;
pub mod key_grants;
pub mod key_projects;
pub mod repositories;
pub mod roles;
pub mod user_roles;
pub mod user_sessions;
pub mod users;
pub mod workspace_members;
pub mod workspaces;

pub use access_keys::Entity as AccessKey;
pub use app_clients::Entity as AppClient;
pub use audit_logs::Entity as AuditLog;
pub use department_managers::Entity as DepartmentManager;
pub use departments::Entity as Department;
pub use invitations::Entity as Invitation;
pub use key_grants::Entity as KeyGrant;
pub use key_projects::Entity as KeyProject;
pub use repositories::Entity as Repository;
pub use roles::Entity as Role;
pub use user_roles::Entity as UserRole;
pub use user_sessions::Entity as UserSession;
pub use users::Entity as User;
pub use workspace_members::Entity as WorkspaceMember;
pub use workspaces::Entity as Workspace;
