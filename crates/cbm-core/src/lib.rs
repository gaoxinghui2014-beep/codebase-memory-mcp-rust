//! cbm-core: platform, project-name, FQN, and the SQLite graph store.
//!
//! These are the foundational types shared by the pipeline (indexing) and the
//! MCP server (querying). The store schema and project-name derivation are
//! byte-compatible with the C build so a `.db` written by either is usable by
//! the other.

pub mod fqn;
pub mod platform;
pub mod project_name;
pub mod store;

pub use fqn::{fqn_compute, fqn_folder, fqn_module};
pub use platform::resolve_cache_dir;
pub use project_name::project_name_from_path;
pub use store::{camel_split, Edge, Node, Project, Store};
