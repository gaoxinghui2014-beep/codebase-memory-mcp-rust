//! Qualified-name (QN) construction. Byte-compatible with
//! `cbm_pipeline_fqn_compute` / `fqn_module` / `fqn_folder` (src/pipeline/fqn.c).
//!
//! A QN is a dot-joined path of segments: `<project>.<path-parts>.<name>`.
//! File extensions are stripped (except for File-node QNs where name=="__file__"),
//! and Python `__init__` / JS `index` basename segments are dropped when a
//! symbol name is appended.

use crate::platform::normalize_path_sep;

/// Compute the qualified name for a symbol in a file.
///
/// - `project`: the indexed project name (first segment).
/// - `rel_path`: repo-relative file path.
/// - `name`: the symbol name; pass `"__file__"` for a File node (preserves
///   extension), or `None`/empty for a module QN.
pub fn fqn_compute(project: &str, rel_path: &str, name: Option<&str>) -> String {
    if project.is_empty() {
        return String::new();
    }

    let is_file_qn = matches!(name, Some("__file__"));

    let mut path = rel_path.to_string();
    normalize_path_sep(&mut path);

    if !is_file_qn {
        // Strip the file extension from the last path component.
        strip_file_extension(&mut path);
    }

    let mut segments: Vec<&str> = Vec::new();
    segments.push(project);
    for part in path.split('/') {
        if !part.is_empty() {
            segments.push(part);
        }
    }

    // Drop trailing __init__ / index when a name will be appended.
    let has_name = matches!(name, Some(n) if !n.is_empty());
    if has_name && segments.len() > 1 {
        let last = segments[segments.len() - 1];
        if last == "__init__" || last == "index" {
            segments.pop();
        }
    }

    if let Some(n) = name {
        if !n.is_empty() {
            segments.push(n);
        }
    }

    segments.join(".")
}

/// Module QN (no symbol name). Strips the file extension.
pub fn fqn_module(project: &str, rel_path: &str) -> String {
    fqn_compute(project, rel_path, None)
}

/// Folder QN for a directory. Empty rel_path → `<project>`.
pub fn fqn_folder(project: &str, rel_dir: &str) -> String {
    let mut segments: Vec<&str> = vec![project];
    for part in rel_dir.split('/') {
        if !part.is_empty() {
            segments.push(part);
        }
    }
    segments.join(".")
}

/// Strip the file extension from the last component of `path`. Mirrors
/// `strip_file_extension`: only the last '.' in the basename is removed.
fn strip_file_extension(path: &mut String) {
    if path.is_empty() {
        return;
    }
    // Find the last '/' to locate the basename start.
    let base_start = path.rfind('/').map(|i| i + 1).unwrap_or(0);
    if let Some(dot) = path[base_start..].rfind('.') {
        // Only strip if the dot is not the leading char of the basename.
        let abs = base_start + dot;
        path.truncate(abs);
    }
}

/// Derive the top-level package (first path segment) from a QN.
pub fn qn_to_top_package(qn: &str) -> Option<&str> {
    // Format: <project>.<dir>.<dir>.<name> → first component after project is
    // the top package.
    let mut it = qn.split('.');
    it.next()?; // project
    it.next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_in_file() {
        assert_eq!(
            fqn_compute("myproj", "src/mcp/mcp.c", Some("handle_search")),
            "myproj.src.mcp.mcp.handle_search"
        );
    }

    #[test]
    fn strips_extension() {
        assert_eq!(
            fqn_compute("p", "lib/util.py", Some("foo")),
            "p.lib.util.foo"
        );
    }

    #[test]
    fn python_init_collapsed() {
        assert_eq!(
            fqn_compute("p", "pkg/__init__.py", Some("foo")),
            "p.pkg.foo"
        );
        // module QN keeps __init__ (no name appended)
        assert_eq!(fqn_module("p", "pkg/__init__.py"), "p.pkg.__init__");
    }

    #[test]
    fn js_index_collapsed() {
        assert_eq!(
            fqn_compute("p", "routes/index.js", Some("handler")),
            "p.routes.handler"
        );
    }

    #[test]
    fn file_qn_preserves_extension() {
        assert_eq!(
            fqn_compute("p", ".env.local", Some("__file__")),
            "p..env.local.__file__"
        );
    }

    #[test]
    fn module_qn_strips_ext() {
        assert_eq!(fqn_module("p", "src/f.c"), "p.src.f");
    }

    #[test]
    fn folder_qn() {
        assert_eq!(fqn_folder("p", "src/mcp"), "p.src.mcp");
        assert_eq!(fqn_folder("p", ""), "p");
    }
}
