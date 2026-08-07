//! File discovery: directory walk with hardcoded skip lists, gitignore, and
//! language detection. Mirrors `src/discover/discover.c` (walk + filters).

use crate::gitignore::Gitignore;
use crate::language::{language_for_filename, Language};
use std::path::{Path, PathBuf};

/// Indexing mode. `Full` and `Moderate` index the same file set in this build
/// (no similarity/semantic passes here); `Fast` applies the additional
/// fast-mode skip lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Full,
    Moderate,
    Fast,
}

impl Mode {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "full" => Some(Mode::Full),
            "moderate" => Some(Mode::Moderate),
            "fast" => Some(Mode::Fast),
            _ => None,
        }
    }
}

/// Directories ALWAYS skipped (VCS, build artifacts, caches, vendored). Mirror
/// of `ALWAYS_SKIP_DIRS` in discover.c.
pub const ALWAYS_SKIP_DIRS: &[&str] = &[
    // VCS
    ".git",
    ".hg",
    ".svn",
    ".worktrees",
    // IDE
    ".idea",
    ".vs",
    ".vscode",
    ".eclipse",
    ".claude",
    ".claude-worktrees",
    "Antigravity",
    // Python
    ".cache",
    ".eggs",
    ".env",
    ".mypy_cache",
    ".nox",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    ".venv",
    "__pycache__",
    "env",
    "htmlcov",
    "site-packages",
    "venv",
    // JS/TS
    ".npm",
    ".nyc_output",
    ".pnpm-store",
    ".yarn",
    "bower_components",
    "coverage",
    "node_modules",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".angular",
    ".turbo",
    ".parcel-cache",
    ".docusaurus",
    ".expo",
    // Build artifacts
    "dist",
    "obj",
    "Pods",
    "target",
    "temp",
    "tmp",
    ".terraform",
    ".serverless",
    "bazel-bin",
    "bazel-out",
    "bazel-testlogs",
    // Language caches
    ".cargo",
    ".stack-work",
    ".dart_tool",
    "zig-cache",
    "zig-out",
    ".metals",
    ".bloop",
    ".bsp",
    ".ccls-cache",
    ".clangd",
    "elm-stuff",
    "_opam",
    ".cpcache",
    ".shadow-cljs",
    // Deploy
    ".vercel",
    ".netlify",
    "deploy",
    "deployed",
    // Misc
    ".qdrant_code_embeddings",
    ".tmp",
    "vendor",
    "vendored",
];

/// Directories skipped only in MODERATE/FAST mode. Mirror of `FAST_SKIP_DIRS`.
pub const FAST_SKIP_DIRS: &[&str] = &[
    "generated",
    "gen",
    "auto-generated",
    "fixtures",
    "testdata",
    "test_data",
    "__tests__",
    "__mocks__",
    "__snapshots__",
    "__fixtures__",
    "__test__",
    "docs",
    "doc",
    "documentation",
    "examples",
    "example",
    "samples",
    "sample",
    "assets",
    "static",
    "public",
    "media",
    "third_party",
    "thirdparty",
    "3rdparty",
    "external",
    "migrations",
    "seeds",
    "e2e",
    "integration",
    "locale",
    "locales",
    "i18n",
    "l10n",
    "scripts",
    "tools",
    "hack",
    "bin",
    "build",
    "out",
];

/// Suffixes always ignored (binaries, images, archives). Mirror of
/// `ALWAYS_IGNORED_SUFFIXES`.
pub const ALWAYS_IGNORED_SUFFIXES: &[&str] = &[
    ".tmp", "~", ".pyc", ".pyo", ".o", ".a", ".so", ".dll", ".class", ".png", ".jpg", ".jpeg",
    ".gif", ".ico", ".bmp", ".tiff", ".webp", ".svg", ".wasm", ".node", ".exe", ".bin", ".dat",
    ".db", ".sqlite", ".sqlite3", ".woff", ".woff2", ".ttf", ".eot", ".otf",
];

/// Fast-mode-only ignored suffixes (archives, media, docs, generated).
pub const FAST_IGNORED_SUFFIXES: &[&str] = &[
    ".zip", ".tar", ".gz", ".bz2", ".xz", ".rar", ".7z", ".jar", ".war", ".ear", ".mp3", ".mp4",
    ".avi", ".mov", ".wav", ".flac", ".ogg", ".mkv", ".webm", ".pdf", ".doc", ".docx", ".xls",
    ".xlsx", ".ppt", ".pptx", ".odt", ".ods", ".map", ".min.js", ".min.css", ".pem", ".crt",
    ".key", ".cer", ".p12", ".pb", ".avro", ".parquet", ".beam", ".elc", ".rlib", ".coverage",
    ".prof", ".out", ".patch", ".diff",
];

/// Substring patterns that cause a file to be skipped in FAST mode only.
pub const FAST_PATTERNS: &[&str] = &[
    ".d.ts",
    ".bundle.",
    ".chunk.",
    ".generated.",
    ".pb.go",
    "_pb2.py",
    ".pb2.py",
    "_grpc.pb.go",
    "_string.go",
    "mock_",
    "_mock.",
    "_test_helpers.",
    ".stories.",
    ".spec.",
    ".test.",
];

/// A discovered source file.
#[derive(Debug, Clone)]
pub struct FileInfo {
    /// Absolute path.
    pub path: PathBuf,
    /// Repo-relative path with forward slashes.
    pub rel_path: String,
    pub language: Language,
    pub size: u64,
}

/// Discovery options.
#[derive(Debug, Clone)]
pub struct DiscoverOptions {
    pub mode: Mode,
    /// Optional path to a `.cbmignore` file (applies on top of gitignores).
    pub cbmignore: Option<PathBuf>,
    /// Maximum file size in bytes; larger files are skipped (0 = unlimited).
    /// Mirrors the C build's oversized-file skip.
    pub max_file_size: u64,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        DiscoverOptions {
            mode: Mode::Moderate,
            cbmignore: None,
            max_file_size: 8 * 1024 * 1024, // 8 MiB
        }
    }
}

/// Result of a discovery walk.
#[derive(Debug, Default)]
pub struct DiscoveredFiles {
    pub files: Vec<FileInfo>,
    /// Directories excluded by skip lists.
    pub excluded_dirs: Vec<String>,
    /// Per-file drops with reason.
    pub ignored_files: Vec<(String, String)>,
}

/// Walk `root` and return all supported source files. Stack-based (no
/// recursion), hierarchical gitignore merge — mirrors `walk_dir`.
pub fn discover(root: &Path, opts: &DiscoverOptions) -> DiscoveredFiles {
    let mut out = DiscoveredFiles::default();
    let root_canonical = root.to_path_buf();

    // Load cbmignore once.
    let cbmignore = opts
        .cbmignore
        .as_ref()
        .map(|p| crate::gitignore::load_file(p))
        .unwrap_or_default();

    // Stack frame: (dir, parent_ignore). The ignore set already includes
    // this dir's .gitignore + cbmignore (merged once at root).
    let root_ignore = {
        let mut g = crate::gitignore::load_file(&root_canonical.join(".gitignore"));
        g = Gitignore::merge(&Gitignore::empty(), &g);
        if !cbmignore.is_empty() {
            g = Gitignore::merge(&g, &cbmignore);
        }
        g
    };
    let mut stack: Vec<(PathBuf, Gitignore, usize)> =
        vec![(root_canonical.clone(), root_ignore, 0usize)];

    while let Some((dir, ignore, depth)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        // Compute this directory's rel prefix once.
        let dir_rel = rel_from(&root_canonical, &dir);
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = match name.to_str() {
                Some(n) => n.to_string(),
                None => continue,
            };
            let path = entry.path();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };

            // Compute rel path (forward slashes).
            let rel = if dir_rel.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", dir_rel, name)
            };

            if ft.is_dir() {
                // Hardcoded skip dirs.
                if ALWAYS_SKIP_DIRS.contains(&name.as_str()) {
                    out.excluded_dirs.push(rel.clone());
                    continue;
                }
                if opts.mode != Mode::Full && FAST_SKIP_DIRS.contains(&name.as_str()) {
                    out.excluded_dirs.push(rel.clone());
                    continue;
                }
                // gitignore (directories).
                if ignore.is_ignored(&rel, true) {
                    out.excluded_dirs.push(rel.clone());
                    continue;
                }
                // Merge child .gitignore.
                let child_gi =
                    crate::gitignore::load_file(&path.join(".gitignore"));
                let merged = if child_gi.is_empty() {
                    ignore.clone()
                } else {
                    Gitignore::merge(&ignore, &child_gi)
                };
                stack.push((path, merged, depth + 1));
            } else if ft.is_file() {
                // Hardcoded ignored suffixes.
                if ends_with_any(&name, ALWAYS_IGNORED_SUFFIXES) {
                    out.ignored_files
                        .push((rel.clone(), "binary/data suffix".into()));
                    continue;
                }
                if opts.mode != Mode::Full
                    && (ends_with_any(&name, FAST_IGNORED_SUFFIXES)
                        || FAST_PATTERNS.iter().any(|p| name.contains(p)))
                {
                    out.ignored_files
                        .push((rel.clone(), "fast-mode skip".into()));
                    continue;
                }
                // gitignore (files).
                if ignore.is_ignored(&rel, false) {
                    out.ignored_files
                        .push((rel.clone(), "gitignore".into()));
                    continue;
                }
                // Language detection.
                let lang = match language_for_filename(&name) {
                    Some(l) => l,
                    None => continue,
                };
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if opts.max_file_size > 0 && size > opts.max_file_size {
                    out.ignored_files
                        .push((rel.clone(), "oversized".into()));
                    continue;
                }
                out.files.push(FileInfo {
                    path,
                    rel_path: rel,
                    language: lang,
                    size,
                });
            }
        }
    }
    out
}

/// Compute the repo-relative path of `dir` from `root`, with '/' separators.
fn rel_from(root: &Path, dir: &Path) -> String {
    if dir == root {
        return String::new();
    }
    match dir.strip_prefix(root) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => dir.to_string_lossy().replace('\\', "/"),
    }
}

fn ends_with_any(s: &str, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|su| s.ends_with(su))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    // Tests in one process share the same pid — append a per-call sequence so
    // parallel tests don't collide in the same temp dir.
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn tmp() -> PathBuf {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cbm_disc_test_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn walks_python_project() {
        let root = tmp();
        fs::write(root.join("app.py"), "def f():\n    pass\n").unwrap();
        fs::create_dir_all(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/__init__.py"), "").unwrap();
        fs::write(root.join("pkg/util.py"), "x = 1\n").unwrap();
        // Skipped: binary
        fs::write(root.join("data.db"), "x").unwrap();
        // Skipped: node_modules dir
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::write(root.join("node_modules/x.js"), "// hi").unwrap();
        // Skipped: .md (unsupported)
        fs::write(root.join("readme.md"), "# hi").unwrap();

        let d = discover(&root, &DiscoverOptions::default());
        let names: Vec<&str> = d.files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(names.contains(&"app.py"));
        assert!(names.contains(&"pkg/util.py"));
        assert!(names.contains(&"pkg/__init__.py"));
        assert!(!names.iter().any(|n| n.ends_with("data.db")));
        assert!(!names.iter().any(|n| n.contains("node_modules")));
        assert!(!names.iter().any(|n| n.ends_with("readme.md")));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn honors_gitignore() {
        let root = tmp();
        fs::write(root.join(".gitignore"), "*.tmp\nbuild/\n").unwrap();
        fs::write(root.join("keep.py"), "x = 1\n").unwrap();
        fs::write(root.join("skip.tmp"), "x").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/x.py"), "x = 1\n").unwrap();

        let d = discover(&root, &DiscoverOptions::default());
        let names: Vec<&str> = d.files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(names.contains(&"keep.py"));
        assert!(!names.iter().any(|n| n.ends_with("skip.tmp")));
        assert!(!names.iter().any(|n| n.starts_with("build/")));
        fs::remove_dir_all(&root).ok();
    }
}
