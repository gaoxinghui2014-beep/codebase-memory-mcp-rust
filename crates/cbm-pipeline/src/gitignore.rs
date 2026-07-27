//! Hierarchical `.gitignore` matcher. Mirrors the parent→child merge
//! semantics of `src/discover/gitignore.c`. A child .gitignore extends (and
//! can negate with `!`) the parent's patterns.

use std::path::Path;

/// One parsed gitignore pattern.
#[derive(Debug, Clone)]
struct Pattern {
    /// The glob, with no leading `!` or `/`.
    glob: String,
    /// True if anchored to the directory of the .gitignore file (no `**`
    /// prefix). Patterns containing `/` are directory-anchored.
    anchored: bool,
    /// True if matched only against directories (trailing `/`).
    dir_only: bool,
    /// True if a negation (`!`) — un-ignores.
    negate: bool,
}

impl Pattern {
    fn parse(line: &str) -> Option<Self> {
        // Trim trailing whitespace and inline comments. Trailing spaces are
        // significant only when backslash-escaped; git treats a trailing run
        // of unescaped spaces as ignorable. We strip them (good enough).
        let mut s = line.trim_end_matches(['\r']).to_string();
        // Skip full-line comments and empty lines.
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        // Negation.
        let negate = s.starts_with('!');
        if negate {
            s.remove(0);
        }
        // Trailing slash → dir-only.
        let dir_only = s.ends_with('/');
        if dir_only {
            s.pop();
        }
        // Anchored if it contains a '/' anywhere except a trailing one.
        let anchored = s.contains('/');
        // Strip a leading '/' (absolute within this dir).
        let glob = if let Some(rest) = s.strip_prefix('/') {
            rest.to_string()
        } else {
            s
        };
        if glob.is_empty() {
            return None;
        }
        Some(Pattern {
            glob,
            anchored,
            dir_only,
            negate,
        })
    }

    /// Test whether this pattern matches the relative path. `rel` uses '/'
    /// separators and is relative to the .gitignore's directory. `is_dir`
    /// is true when the candidate is a directory.
    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        // The basename is the segment after the last '/'.
        let basename = rel.rsplit('/').next().unwrap_or(rel);
        if self.anchored {
            // Anchored: match against the full relative path, possibly with
            // internal '**'.
            glob_match_anchored(&self.glob, rel)
        } else {
            // Non-anchored: match against ANY path segment (basename only is
            // the common case; git also matches intermediate segments, but
            // matching the basename plus a '**/' prefix covers the common
            // cases).
            glob_match(&self.glob, basename) || rel.split('/').any(|seg| glob_match(&self.glob, seg))
        }
    }
}

/// A compiled .gitignore file, bound to its directory depth for ordering.
#[derive(Debug, Clone, Default)]
pub struct Gitignore {
    patterns: Vec<Pattern>,
}

impl Gitignore {
    /// Parse a .gitignore file body.
    pub fn parse(body: &str) -> Self {
        let mut patterns = Vec::new();
        for line in body.lines() {
            if let Some(p) = Pattern::parse(line) {
                patterns.push(p);
            }
        }
        Gitignore { patterns }
    }

    /// Combine parent + child. The child's patterns are appended so later
    /// negations override earlier ignores.
    pub fn merge(parent: &Gitignore, child: &Gitignore) -> Gitignore {
        let mut p = parent.patterns.clone();
        p.extend(child.patterns.iter().cloned());
        Gitignore { patterns: p }
    }

    /// An empty ignore-set (matches nothing).
    pub fn empty() -> Self {
        Gitignore { patterns: Vec::new() }
    }

    /// True if there are no patterns (matches nothing).
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// True if `rel` (relative to the .gitignore dir, '/' separators) is
    /// ignored. Walks patterns in order; the last match wins (negation
    /// un-ignores).
    pub fn is_ignored(&self, rel: &str, is_dir: bool) -> bool {
        let mut ignored = false;
        for p in &self.patterns {
            if p.matches(rel, is_dir) {
                ignored = !p.negate;
            }
        }
        ignored
    }
}

/// Load a .gitignore file from `path` if present.
pub fn load_file(path: &Path) -> Gitignore {
    match std::fs::read_to_string(path) {
        Ok(body) => Gitignore::parse(&body),
        Err(_) => Gitignore::empty(),
    }
}

/// POSIX-style glob match supporting `*`, `?`, `[...]`, and `**`.
fn glob_match(pattern: &str, text: &str) -> bool {
    glob_match_inner(pattern.as_bytes(), text.as_bytes())
}

fn glob_match_anchored(pattern: &str, text: &str) -> bool {
    // For anchored patterns, support `**` as a path-spanning wildcard.
    let mut p = pattern;
    let mut t = text;
    glob_match_double_star(&mut p, &mut t)
}

fn glob_match_double_star(p: &mut &str, t: &mut &str) -> bool {
    let p_bytes = p.as_bytes();
    let t_bytes = t.as_bytes();
    let mut pi = 0usize;
    let mut ti = 0usize;
    // Standard two-pointer backtracking glob, with `**` spanning '/'.
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;
    let mut double_star: bool = false;
    while ti < t_bytes.len() {
        if pi < p_bytes.len() {
            // Detect `**`.
            if p_bytes[pi] == b'*' && pi + 1 < p_bytes.len() && p_bytes[pi + 1] == b'*' {
                double_star = true;
                pi += 2;
                // optional following '/'
                if pi < p_bytes.len() && p_bytes[pi] == b'/' {
                    pi += 1;
                }
                star_p = Some(pi);
                star_t = ti;
                continue;
            }
            let pc = p_bytes[pi];
            if pc == b'*' {
                star_p = Some(pi + 1);
                star_t = ti;
                pi += 1;
                double_star = false;
                continue;
            } else if pc == b'?' || pc == t_bytes[ti] || pc == b'[' {
                if pc == b'[' {
                    // Character class: find matching ']'.
                    if let Some(end) = p_bytes[pi..].iter().position(|&b| b == b']') {
                        let class = &p_bytes[pi + 1..pi + end];
                        let neg = !class.is_empty() && class[0] == b'!';
                        let class_inner = if neg { &class[1..] } else { class };
                        let c = t_bytes[ti];
                        let mut matched = false;
                        let mut i = 0;
                        while i < class_inner.len() {
                            if i + 2 < class_inner.len() && class_inner[i + 1] == b'-' {
                                if c >= class_inner[i] && c <= class_inner[i + 2] {
                                    matched = true;
                                }
                                i += 3;
                            } else {
                                if c == class_inner[i] {
                                    matched = true;
                                }
                                i += 1;
                            }
                        }
                        let hit = if neg { !matched } else { matched };
                        if hit {
                            pi += end + 1;
                            ti += 1;
                            continue;
                        }
                    }
                    // Malformed class → fall through to backtrack.
                } else {
                    pi += 1;
                    ti += 1;
                    continue;
                }
            }
        }
        // Backtrack.
        if let Some(sp) = star_p {
            pi = sp;
            // For single `*`, do not cross '/'.
            if !double_star && t_bytes[star_t] == b'/' {
                return false;
            }
            star_t += 1;
            ti = star_t;
            continue;
        }
        return false;
    }
    // Consume trailing '*' in the pattern.
    while pi < p_bytes.len() && (p_bytes[pi] == b'*') {
        pi += 1;
    }
    pi == p_bytes.len()
}

/// Simple single-segment glob (no '/'), used for non-anchored basename match.
/// Supports `*`, `?`, and `[...]` character classes (with optional leading `!`).
fn glob_match_inner(pattern: &[u8], text: &[u8]) -> bool {
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star_p: Option<usize> = None;
    let mut star_t: usize = 0;
    while ti < text.len() {
        if pi < pattern.len() {
            let pc = pattern[pi];
            if pc == b'*' {
                star_p = Some(pi + 1);
                star_t = ti;
                pi += 1;
                continue;
            } else if pc == b'?' {
                pi += 1;
                ti += 1;
                continue;
            } else if pc == b'[' {
                // Character class: find matching ']'.
                if let Some(rel_end) = pattern[pi..].iter().position(|&b| b == b']') {
                    let end = pi + rel_end;
                    let class = &pattern[pi + 1..end];
                    let neg = !class.is_empty() && class[0] == b'!';
                    let class_inner = if neg { &class[1..] } else { class };
                    let c = text[ti];
                    let mut matched = false;
                    let mut i = 0;
                    while i < class_inner.len() {
                        if i + 2 < class_inner.len() && class_inner[i + 1] == b'-' {
                            if c >= class_inner[i] && c <= class_inner[i + 2] {
                                matched = true;
                            }
                            i += 3;
                        } else {
                            if c == class_inner[i] {
                                matched = true;
                            }
                            i += 1;
                        }
                    }
                    let hit = if neg { !matched } else { matched };
                    if hit {
                        pi = end + 1;
                        ti += 1;
                        continue;
                    }
                    // No match → fall through to backtrack.
                }
            } else if pc == text[ti] {
                pi += 1;
                ti += 1;
                continue;
            }
        }
        if let Some(sp) = star_p {
            pi = sp;
            star_t += 1;
            ti = star_t;
            continue;
        }
        return false;
    }
    while pi < pattern.len() && pattern[pi] == b'*' {
        pi += 1;
    }
    pi == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_patterns() {
        let gi = Gitignore::parse("*.pyc\n*.go\nbuild/\n!important.go\n");
        // *.pyc ignored
        assert!(gi.is_ignored("foo.pyc", false));
        // build/ dir ignored
        assert!(gi.is_ignored("build", true));
        // *.go would ignore, but !important.go un-ignores it.
        assert!(!gi.is_ignored("important.go", false));
        // other.go is still ignored by *.go.
        assert!(gi.is_ignored("other.go", false));
    }

    #[test]
    fn anchored_pattern() {
        let gi = Gitignore::parse("/build\n");
        assert!(gi.is_ignored("build", true));
        // Anchored: nested build/ NOT matched by /build
        assert!(!gi.is_ignored("src/build", true));
    }

    #[test]
    fn merge_child_extends_parent() {
        let parent = Gitignore::parse("*.tmp\n");
        let child = Gitignore::parse("!keep.tmp\n");
        let merged = Gitignore::merge(&parent, &child);
        assert!(!merged.is_ignored("keep.tmp", false));
        assert!(merged.is_ignored("other.tmp", false));
    }

    #[test]
    fn double_star_pattern() {
        let gi = Gitignore::parse("node_modules/**\n");
        assert!(gi.is_ignored("node_modules/foo/bar.js", false));
        assert!(gi.is_ignored("node_modules/x", false));
        assert!(!gi.is_ignored("src/foo.js", false));
    }

    #[test]
    fn glob_basics() {
        assert!(glob_match("*.go", "main.go"));
        assert!(!glob_match("*.go", "main.py"));
        assert!(glob_match("foo?bar", "foo_bar"));
        assert!(glob_match("[abc].ts", "a.ts"));
        assert!(glob_match("[!abc].ts", "z.ts"));
        assert!(!glob_match("[!abc].ts", "a.ts"));
    }
}
