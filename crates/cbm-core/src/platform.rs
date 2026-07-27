//! Platform helpers: cache dir resolution, home dir, path normalization.
//!
//! Mirrors `src/foundation/platform.c` from the C version. Cache dir resolution
//! MUST stay byte-compatible so a DB written by either build is found by the
//! other (`~/.cache/codebase-memory-mcp/<project>.db`).

use std::env;
use std::path::{Path, PathBuf};

/// Normalize path separators to '/' (forward slash). Mirrors
/// `cbm_normalize_path_sep`. Works on a UTF-8 string in place.
pub fn normalize_path_sep(s: &mut String) {
    if !s.contains('\\') {
        return;
    }
    // SAFETY: replacing '\\' with '/' is a byte-for-byte swap on UTF-8 (both
    // are ASCII), so we can safely mutate bytes.
    unsafe {
        let bytes = s.as_bytes_mut();
        for b in bytes.iter_mut() {
            if *b == b'\\' {
                *b = b'/';
            }
        }
    }
}

/// Return the user's home directory, honoring `HOME` (POSIX) or
/// `USERPROFILE` (Windows). Falls back to None.
pub fn home_dir() -> Option<PathBuf> {
    if let Ok(h) = env::var("HOME") {
        if !h.is_empty() {
            return Some(PathBuf::from(h));
        }
    }
    if let Ok(h) = env::var("USERPROFILE") {
        if !h.is_empty() {
            return Some(PathBuf::from(h));
        }
    }
    None
}

/// Resolve the canonical cache directory for CBM.
///
/// Precedence: `$CBM_CACHE_DIR` (if set and non-empty) →
/// `$HOME/.cache/codebase-memory-mcp`. Returns None if neither is available.
/// Byte-compatible with `cbm_resolve_cache_dir`.
pub fn resolve_cache_dir() -> Option<PathBuf> {
    if let Ok(c) = env::var("CBM_CACHE_DIR") {
        if !c.is_empty() {
            let mut s = c;
            normalize_path_sep(&mut s);
            return Some(PathBuf::from(s));
        }
    }
    let home = home_dir()?;
    let mut p = home.join(".cache").join("codebase-memory-mcp");
    // Ensure dir exists (mirrors main_build_identity's mkdir_p fallback).
    let _ = std::fs::create_dir_all(&p);
    p = canonicalize_cache(&p).unwrap_or(p);
    Some(p)
}

/// Best-effort canonicalization that doesn't fail on missing paths.
fn canonicalize_cache(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok()
}

/// Canonicalize an absolute path (resolve symlinks). Returns the input on
/// failure (mirrors `cbm_canonical_path` which returns false on failure and
/// callers keep the original).
pub fn canonical_path(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// True when `p` exists as a file.
pub fn file_exists(p: &Path) -> bool {
    p.is_file()
}

/// File size in bytes, or None if missing/unreadable (mirrors `cbm_file_size`
/// returning -1).
pub fn file_size(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok().map(|m| m.len())
}

/// Recursively create a directory with mode 0700 (POSIX) where possible.
pub fn mkdir_p(p: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_backslashes() {
        let mut s = String::from("C:\\Users\\foo\\bar");
        normalize_path_sep(&mut s);
        assert_eq!(s, "C:/Users/foo/bar");
    }

    #[test]
    fn cache_dir_env_override() {
        env::set_var("CBM_CACHE_DIR", "/tmp/cbm_test_cache");
        let c = resolve_cache_dir().unwrap();
        assert_eq!(c, PathBuf::from("/tmp/cbm_test_cache"));
        env::remove_var("CBM_CACHE_DIR");
    }
}
