//! sea-orm entities for the CBM admin DB (departments / access_keys /
//! repositories). Mirrors the asa-db schema so the two systems stay aligned.

pub mod access_keys;
pub mod departments;
pub mod repositories;

pub use access_keys::Entity as AccessKey;
pub use departments::Entity as Department;
pub use repositories::Entity as Repository;
