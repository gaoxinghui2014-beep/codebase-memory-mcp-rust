//! Environment-driven configuration for `cbm-admin`.
//!
//! | env var | default | meaning |
//! |---|---|---|
//! | `CBM_DB_URL` | `sqlite://<cache>/cbm_admin.db?mode=rwc` | relational DB for departments/keys |
//! | `CBM_AUTH_REQUIRED` | `true` | enforce access_key on every tool call |
//! | `CBM_ADMIN_API_KEY` | unset | key for admin operations (HTTP mode); unset = admin APIs refused on HTTP |
//! | `CBM_SELF_REGISTER` | `true` | allow self-registration without an invitation code (V1.2); false = invitation only |
//!
//! The default `CBM_DB_URL` lands the admin DB next to the graph caches
//! (`CBM_CACHE_DIR` or the default cache dir from `cbm-core`).

use cbm_core::platform::resolve_cache_dir;
use serde::{Deserialize, Serialize};

/// Effective settings for the admin store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Relational DB URL (sqlite / mysql / postgres).
    pub db_url: String,
    /// When true (default), every data tool call must carry a valid access_key.
    pub auth_required: bool,
    /// Admin API key for department/key management over HTTP.
    pub admin_api_key: Option<String>,
    /// When true (default), users may register without an invitation code
    /// (status = pending until approved). When false, an invitation code is
    /// required (registration lands directly as active).
    pub self_register: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            db_url: default_db_url(),
            auth_required: true,
            admin_api_key: None,
            self_register: true,
        }
    }
}

impl Config {
    /// Load from environment, falling back to defaults.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(url) = std::env::var("CBM_DB_URL") {
            if !url.trim().is_empty() {
                cfg.db_url = url;
            }
        }
        if let Ok(v) = std::env::var("CBM_AUTH_REQUIRED") {
            cfg.auth_required = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        cfg.admin_api_key = std::env::var("CBM_ADMIN_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty());
        if let Ok(v) = std::env::var("CBM_SELF_REGISTER") {
            cfg.self_register = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        cfg
    }

    /// Whether an admin key is configured for HTTP admin operations.
    pub fn admin_key_matches(&self, presented: Option<&str>) -> bool {
        match (&self.admin_api_key, presented) {
            (Some(expected), Some(given)) => {
                // Constant-time-ish compare of two strings.
                let a = expected.as_bytes();
                let b = given.as_bytes();
                if a.len() != b.len() {
                    return false;
                }
                a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
            }
            _ => false,
        }
    }
}

/// Default admin DB location: `<cache_dir>/admin/cbm_admin.db`.
///
/// Lives in an `admin/` subdirectory on purpose: the graph store scans the
/// cache dir top level for `*.db` project files, and the admin DB must not be
/// mistaken for a project.
fn default_db_url() -> String {
    let dir = resolve_cache_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    let path = dir.join("admin").join("cbm_admin.db");
    // Windows paths contain backslashes — sqlite URL needs forward slashes.
    let mut s = path.to_string_lossy().replace('\\', "/");
    // `resolve_cache_dir()` canonicalizes on the HOME fallback, which on
    // Windows yields extended-length paths `\\?\C:\...` → `//?/C:/...` after
    // the slash swap. sqlx parses that as a mangled URL (`sqlite:////?/C:...`),
    // so strip the prefix to get a plain `C:/...` path.
    for prefix in ["//?/", "/?/"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
            break;
        }
    }
    format!("sqlite://{s}?mode=rwc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_enforce_auth() {
        let cfg = Config::default();
        assert!(cfg.auth_required, "CBM_AUTH_REQUIRED defaults to true");
        assert!(cfg.db_url.starts_with("sqlite://"));
        // The URL must never carry the Windows extended-length prefix — sqlx
        // rejects `sqlite:////?/C:/...` with "unknown query parameter".
        assert!(
            !cfg.db_url.contains("//?/"),
            "extended-length prefix leaked into db URL: {}",
            cfg.db_url
        );
        assert!(!cfg.db_url.contains("\\\\?\\"), "backslash UNC prefix leaked");
    }

    #[test]
    fn admin_key_matches_is_exact() {
        let cfg = Config {
            admin_api_key: Some("s3cret".into()),
            ..Config::default()
        };
        assert!(cfg.admin_key_matches(Some("s3cret")));
        assert!(!cfg.admin_key_matches(Some("s3creT")));
        assert!(!cfg.admin_key_matches(None));
        let open = Config::default();
        assert!(!open.admin_key_matches(Some("s3cret")));
    }
}
