//! Access-key lifecycle helpers (CBM side).
//!
//! Format: `cbm_<32 hex chars>`. Only the SHA-256 hash is persisted; the plain
//! key is returned exactly once (creation / reset). Generation uses a CSPRNG
//! (`getrandom`), unlike the dev-grade PRNG in asa-db.

use sha2::{Digest, Sha256};

/// Prefix that identifies codebase-memory access keys.
pub const KEY_PREFIX: &str = "cbm_";

/// Prefix that identifies registered app API keys (`/api/v1` callers).
pub const APP_KEY_PREFIX: &str = "cbm_app_";

/// Generate a new plaintext access key (16 random bytes → 32 hex chars).
pub fn generate() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS RNG available");
    format!("{KEY_PREFIX}{}", hex::encode(bytes))
}

/// Generate a registered-app API key: `cbm_app_` + 32 hex. Only its SHA-256
/// hash is persisted; the plaintext is returned once at registration.
pub fn generate_app_key() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS RNG available");
    format!("{APP_KEY_PREFIX}{}", hex::encode(bytes))
}

/// Whether `s` looks like a registered-app key (V1.4).
pub fn is_app_key(s: &str) -> bool {
    s.starts_with(APP_KEY_PREFIX)
}

/// Registration invitation code: `cbm_inv_` + 16 hex (single-use, plaintext).
pub fn generate_invite_code() -> String {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("OS RNG available");
    format!("cbm_inv_{}", hex::encode(bytes))
}

/// SHA-256 hex digest of a key — what gets persisted.
pub fn hash(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hex::encode(hasher.finalize())
}

/// Verify a presented key against a stored hash.
pub fn verify(presented: &str, stored_hash: &str) -> bool {
    hash(presented) == stored_hash
}

/// Display prefix: first 8 chars + `****`.
pub fn display_prefix(key: &str) -> String {
    let visible: String = key.chars().take(8).collect();
    format!("{visible}****")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_have_prefix_and_length() {
        let k = generate();
        assert!(k.starts_with(KEY_PREFIX));
        assert_eq!(k.len(), KEY_PREFIX.len() + 32);
    }

    #[test]
    fn generated_keys_are_unique() {
        let a = generate();
        let b = generate();
        assert_ne!(a, b);
    }

    #[test]
    fn hash_is_deterministic_and_verify_works() {
        let k = generate();
        let h = hash(&k);
        assert_eq!(h.len(), 64, "sha256 hex");
        assert!(verify(&k, &h));
        assert!(!verify(&format!("{k}x"), &h));
        assert!(!verify("cbm_wrong", &h));
    }

    #[test]
    fn display_prefix_hides_rest() {
        let k = generate();
        let p = display_prefix(&k);
        assert!(p.ends_with("****"));
        assert!(p.len() < k.len());
    }
}
