//! Project name derivation from an absolute path. Byte-compatible with
//! `cbm_project_name_from_path` (src/pipeline/fqn.c). The derived name is used
//! as the `<project>.db` filename, so any divergence means a DB written by the
//! C build is invisible to this build and vice versa.

use crate::platform::normalize_path_sep;

/// Cap on the derived project-name length (mirrors FQN_MAX_NAME_LEN in fqn.c).
const FQN_MAX_NAME_LEN: usize = 200;

/// True when every char in `p` is a path separator or drive-letter colon —
/// i.e. it denotes a filesystem root (mirrors `path_is_root_syntax`).
fn is_root_syntax(p: &str) -> bool {
    if p.is_empty() {
        return false;
    }
    p.bytes().all(|b| b == b'/' || b == b'\\' || b == b':')
}

/// Bound the name length to FQN_MAX_NAME_LEN, keeping a stable hash suffix so
/// two distinct long names cannot collide. Mirrors `fqn_bound_name_len`.
fn bound_name_len(name: &mut String) {
    if name.len() <= FQN_MAX_NAME_LEN {
        return;
    }
    // FNV-1a 32-bit over the full name.
    let mut h: u32 = 2_166_136_261u32;
    for &b in name.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16_777_519u32);
    }
    // Keep first (CAP-9) chars + "-" + 8 hex = CAP total.
    let keep = FQN_MAX_NAME_LEN - 9;
    name.truncate(keep);
    name.push('-');
    name.push_str(&format!("{:08x}", h));
}

/// Derive the project name from an absolute repo path.
///
/// Algorithm (byte-compatible with the C version):
/// 1. If empty or root-syntax (`/`, `\`, `:` only) → "root".
/// 2. Canonicalize + normalize separators.
/// 3. Map each byte: safe `[A-Za-z0-9._-]` kept; non-ASCII (≥0x80) → two
///    lowercase hex digits; everything else → '-'.
/// 4. Collapse runs of consecutive '-' and consecutive '.'.
/// 5. Trim leading '-' and '.', trailing '-'.
/// 6. If empty → "root".
/// 7. Bound length to FQN_MAX_NAME_LEN with a hash suffix.
pub fn project_name_from_path(abs_path: &str) -> String {
    if abs_path.is_empty() || is_root_syntax(abs_path) {
        return "root".to_string();
    }

    // Canonicalize + normalize. On failure, fall back to the input.
    let canonical = std::fs::canonicalize(abs_path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| abs_path.to_string());
    let mut path = canonical;
    normalize_path_sep(&mut path);

    let bytes = path.as_bytes();
    let hex_digits = b"0123456789abcdef";

    // Step 3: map each byte. Worst case every byte → 2 hex chars.
    let mut mapped: Vec<u8> = Vec::with_capacity(bytes.len() * 2);
    for &c in bytes {
        let safe = c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-';
        if safe {
            mapped.push(c);
        } else if c >= 0x80 {
            mapped.push(hex_digits[(c >> 4) as usize & 0xF]);
            mapped.push(hex_digits[c as usize & 0xF]);
        } else {
            mapped.push(b'-');
        }
    }

    // Step 4: collapse runs of consecutive '-' and consecutive '.'.
    let mut collapsed: Vec<u8> = Vec::with_capacity(mapped.len());
    let mut prev: u8 = 0;
    for &b in &mapped {
        if (b == b'-' && prev == b'-') || (b == b'.' && prev == b'.') {
            continue;
        }
        collapsed.push(b);
        prev = b;
    }

    // Step 5: trim leading '-' and '.', trailing '-'.
    let mut s = String::from_utf8(collapsed).unwrap_or_else(|_| "root".to_string());
    // leading
    while s.starts_with('-') || s.starts_with('.') {
        s.remove(0);
    }
    // trailing
    while s.ends_with('-') {
        s.pop();
    }

    if s.is_empty() {
        return "root".to_string();
    }

    bound_name_len(&mut s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_root() {
        assert_eq!(project_name_from_path(""), "root");
        assert_eq!(project_name_from_path("/"), "root");
        assert_eq!(project_name_from_path("\\"), "root");
        assert_eq!(project_name_from_path(":"), "root");
        assert_eq!(project_name_from_path("/\\"), "root");
    }

    #[test]
    fn simple_posix() {
        // /home/u/myrepo → home-u-myrepo
        let n = project_name_from_path("/home/u/myrepo");
        assert_eq!(n, "home-u-myrepo");
    }

    #[test]
    fn spaces_become_dashes() {
        let n = project_name_from_path("/home/u/my project");
        assert_eq!(n, "home-u-my-project");
    }

    #[test]
    fn collapses_consecutive_dashes_and_dots() {
        let n = project_name_from_path("/a//b");
        assert_eq!(n, "a-b");
    }

    #[test]
    fn trims_leading_and_trailing() {
        let n = project_name_from_path("/a/-");
        assert_eq!(n, "a");
    }
}
