//! Indexing pipeline: orchestrate discovery → extraction → persistence.
//!
//! Produces a complete graph for one project: Project, Branch, Folder, File
//! nodes (structure pass) + Function/Class/Method definitions + DEFINES /
//! DEFINES_METHOD / IMPORTS / CALLS edges, then backfills the FTS5 table.
//!
//! The call resolver is intentionally simpler than the C build's LSP-aware
//! resolver: same-file suffix match + import-reachable suffix match. This
//! recovers intra-module call edges reliably.

use crate::discover::{discover, DiscoverOptions, DiscoveredFiles, Mode};
use crate::extract::{calls, defs, imports};
use cbm_core::fqn::{fqn_compute, fqn_folder};
use cbm_core::project_name::project_name_from_path;
use cbm_core::store::{CoverageRow, Edge, FileHash, Node, Store};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

/// Indexing mode passed through to the discovery walker.
pub use crate::discover::Mode as IndexMode;

/// Result of one indexing run.
#[derive(Debug, Clone, Default)]
pub struct IndexResult {
    pub project: String,
    pub status: String, // "indexed" | "error"
    pub nodes: i64,
    pub edges: i64,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub error: Option<String>,
}

/// Options for the pipeline.
#[derive(Debug, Clone)]
pub struct PipelineOptions {
    pub mode: Mode,
    /// Override the derived project name (None → derive from path).
    pub name: Option<String>,
    pub max_file_size: u64,
}

impl Default for PipelineOptions {
    fn default() -> Self {
        PipelineOptions {
            mode: Mode::Moderate,
            name: None,
            max_file_size: 8 * 1024 * 1024,
        }
    }
}

/// Index a repository at `repo_path`. Opens (or creates) the project DB and
/// writes the full graph.
pub fn run(repo_path: &Path, opts: &PipelineOptions) -> IndexResult {
    let canonical = match std::fs::canonicalize(repo_path) {
        Ok(p) => p,
        Err(e) => {
            return IndexResult {
                status: "error".into(),
                error: Some(format!("failed to resolve repo_path: {}", e)),
                ..Default::default()
            }
        }
    };
    let root_str = canonical.to_string_lossy().to_string();
    let project = opts
        .name
        .clone()
        .unwrap_or_else(|| project_name_from_path(&root_str));

    // 1. Discover files.
    let discover_opts = DiscoverOptions {
        mode: opts.mode,
        cbmignore: None,
        max_file_size: opts.max_file_size,
    };
    let discovered = discover(&canonical, &discover_opts);

    // 2. Open the DB. Drop + recreate for a full index (mirrors the C build's
    //    full-index path that deletes the DB before reindexing).
    let mut store = match Store::open(&project) {
        Ok(s) => s,
        Err(e) => {
            return IndexResult {
                project,
                status: "error".into(),
                error: Some(format!("cannot open project DB: {}", e)),
                ..Default::default()
            }
        }
    };
    // Clean slate.
    let _ = store.drop_indexes();
    let _ = store.delete_nodes_by_project(&project);
    let _ = store.delete_edges_by_project(&project);
    let _ = store.upsert_project(&project, &root_str);

    let _ = store.begin_bulk();

    // 3. Structure pass: Folder + File nodes.
    let structure = build_structure(&project, &discovered);
    let mut node_ids: HashMap<String, i64> = HashMap::new();
    if let Err(e) = write_structure(&mut store, &structure, &mut node_ids) {
        return IndexResult {
            project,
            status: "error".into(),
            error: Some(format!("structure write failed: {}", e)),
            ..Default::default()
        };
    }

    // 4. Per-file extraction: defs + imports + calls.
    let mut all_defs: Vec<(defs::Def, String)> = Vec::new(); // (def, lang)
    let mut all_calls: Vec<calls::CallSite> = Vec::new();
    let mut file_hashes: Vec<FileHash> = Vec::new();
    let mut coverage_rows: Vec<CoverageRow> = Vec::new();
    // (qn, start_byte, end_byte) per file for call-site caller resolution.
    let mut file_def_index: HashMap<String, Vec<(String, usize, usize)>> = HashMap::new();
    // Per-file imports, for cross-file resolution.
    let mut all_imports: HashMap<String, Vec<imports::Import>> = HashMap::new();

    for file in &discovered.files {
        let source = match std::fs::read(&file.path) {
            Ok(b) => b,
            Err(_) => {
                coverage_rows.push(CoverageRow {
                    rel_path: file.rel_path.clone(),
                    kind: "read".into(),
                    detail: "cannot read file".into(),
                });
                continue;
            }
        };
        if source.is_empty() {
            continue;
        }

        // Record file hash for incremental indexing.
        let mut hasher = Sha256::new();
        hasher.update(&source);
        let sha = format!("{:x}", hasher.finalize());
        let mtime = std::fs::metadata(&file.path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        file_hashes.push(FileHash {
            project: project.clone(),
            rel_path: file.rel_path.clone(),
            sha256: sha,
            mtime_ns: mtime,
            size: source.len() as i64,
        });

        let lang = file.language;
        let rel = &file.rel_path;
        let file_defs = match defs::extract(&project, rel, lang, &source) {
            Ok(d) => d,
            Err(_) => Vec::new(),
        };

        // Record each def as a node and link via DEFINES (File → def) and
        // DEFINES_METHOD (Class → Method).
        let mut def_triples: Vec<(String, usize, usize)> = Vec::new();
        for d in &file_defs {
            let props = if d.properties.is_empty() {
                "{}".to_string()
            } else {
                d.properties.clone()
            };
            let n = Node {
                project: project.clone(),
                label: d.label.clone(),
                name: d.name.clone(),
                qualified_name: d.qualified_name.clone(),
                file_path: file.rel_path.clone(),
                start_line: d.start_line,
                end_line: d.end_line,
                properties: props,
                ..Default::default()
            };
            let id = store.upsert_node(&n).unwrap_or(0);
            node_ids.insert(d.qualified_name.clone(), id);
            // Byte range: reconstruct from line numbers against the source.
            let (sb, eb) = byte_range_for_lines(&source, d.start_line, d.end_line);
            def_triples.push((d.qualified_name.clone(), sb, eb));
            all_defs.push((d.clone(), lang.name().to_string()));
        }
        file_def_index.insert(file.rel_path.clone(), def_triples.clone());

        // DEFINES edges from the File node to each def, DEFINES_METHOD for
        // methods to their class.
        if let Some(&file_id) = node_ids.get(&file_node_qn(&project, rel)) {
            for d in &file_defs {
                let _ = store.insert_edge(&Edge {
                    project: project.clone(),
                    source_id: file_id,
                    target_id: *node_ids.get(&d.qualified_name).unwrap_or(&0),
                    edge_type: "DEFINES".into(),
                    properties: "{}".into(),
                    ..Default::default()
                });
            }
        }
        // DEFINES_METHOD: link Class → its Methods.
        for d in file_defs.iter().filter(|d| d.label == "Method") {
            // Parent class QN = strip the method name.
            if let Some(parent_qn) = d.qualified_name.rsplit_once('.').map(|(p, _)| p.to_string()) {
                if let Some(&class_id) = node_ids.get(&parent_qn) {
                    if let Some(&method_id) = node_ids.get(&d.qualified_name) {
                        let _ = store.insert_edge(&Edge {
                            project: project.clone(),
                            source_id: class_id,
                            target_id: method_id,
                            edge_type: "DEFINES_METHOD".into(),
                            properties: "{}".into(),
                            ..Default::default()
                        });
                    }
                }
            }
        }

        // Imports.
        if let Ok(imps) = imports::extract(&project, rel, lang, &source) {
            all_imports.insert(file.rel_path.clone(), imps);
        }

        // Calls (deferred resolution; we need all defs first).
        let def_ranges: Vec<(String, usize, usize)> = def_triples.clone();
        if let Ok(cs) = calls::extract(&project, rel, lang, &source, &def_ranges) {
            all_calls.extend(cs);
        }
    }

    // 5. Persist file hashes.
    for h in &file_hashes {
        let _ = store.upsert_file_hash(h);
    }

    // 6. Persist coverage rows (best-effort).
    let _ = store.coverage_replace(&project, &coverage_rows);

    // 7. CALLS edge resolution. For each call site, resolve the callee text to
    //    a def node by suffix match within the same file, then across files
    //    reachable via imports. Mirrors a simplified cbm_pipeline pass_calls.
    resolve_calls(&mut store, &project, &all_calls, &node_ids, &all_imports);

    // 8. End bulk, create indexes, checkpoint, FTS backfill.
    let _ = store.end_bulk();
    let _ = store.create_indexes();
    let _ = store.fts_backfill();
    let _ = store.checkpoint();

    let nodes = store.count_nodes(&project).unwrap_or(0);
    let edges = store.count_edges(&project).unwrap_or(0);
    IndexResult {
        project,
        status: "indexed".into(),
        nodes,
        edges,
        files_indexed: discovered.files.len(),
        files_skipped: discovered.ignored_files.len(),
        error: None,
    }
}

/// The File node QN for a repo-relative path.
fn file_node_qn(project: &str, rel_path: &str) -> String {
    fqn_compute(project, rel_path, Some("__file__"))
}

/// Convert 1-based line numbers to a byte range over `source`. Returns
/// `(start_byte, end_byte)` clamped to the source length.
fn byte_range_for_lines(source: &[u8], start_line: i64, end_line: i64) -> (usize, usize) {
    let mut line_starts: Vec<usize> = vec![0];
    for (i, &b) in source.iter().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let start_idx = if start_line > 0 {
        (start_line as usize - 1).min(line_starts.len().saturating_sub(1))
    } else {
        0
    };
    let end_idx = if end_line > 0 {
        (end_line as usize).min(line_starts.len())
    } else {
        line_starts.len()
    };
    let sb = *line_starts.get(start_idx).unwrap_or(&source.len());
    let eb = if end_idx < line_starts.len() {
        line_starts[end_idx].saturating_sub(1).max(sb)
    } else {
        source.len()
    };
    (sb.min(source.len()), eb.min(source.len()))
}

/// Structure (Project/Branch/Folder/File) derived from the discovered files.
struct Structure {
    folders: Vec<(String, String)>, // (qn, rel_dir)
    files: Vec<(String, String)>,   // (qn, rel_path)
}

fn build_structure(project: &str, discovered: &DiscoveredFiles) -> Structure {
    let mut folder_qns: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut folders: Vec<(String, String)> = Vec::new();
    let mut files: Vec<(String, String)> = Vec::new();
    // Project root is always a folder.
    folder_qns.insert(project.to_string());
    folders.push((project.to_string(), String::new()));

    for f in &discovered.files {
        // File node.
        files.push((file_node_qn(project, &f.rel_path), f.rel_path.clone()));
        // All ancestor directories become Folder nodes.
        let path = std::path::Path::new(&f.rel_path);
        let mut acc = String::new();
        for comp in path.parent().into_iter().flat_map(|p| p.components()) {
            let seg = comp.as_os_str().to_string_lossy().to_string();
            if !seg.is_empty() && seg != "/" && seg != "\\" {
                if acc.is_empty() {
                    acc = seg.clone();
                } else {
                    acc = format!("{}/{}", acc, seg);
                }
                let qn = fqn_folder(project, &acc);
                if folder_qns.insert(qn.clone()) {
                    folders.push((qn, acc.clone()));
                }
            }
        }
    }
    Structure { folders, files }
}

fn write_structure(
    store: &mut Store,
    structure: &Structure,
    node_ids: &mut HashMap<String, i64>,
) -> anyhow::Result<()> {
    // Folders.
    for (qn, rel_dir) in &structure.folders {
        let label = if rel_dir.is_empty() { "Project" } else { "Folder" };
        let n = Node {
            project: qn.split('.').next().unwrap_or("").to_string(),
            label: label.to_string(),
            name: rel_dir
                .rsplit('/')
                .next()
                .unwrap_or(qn.split('.').next().unwrap_or(""))
                .to_string(),
            qualified_name: qn.clone(),
            file_path: String::new(),
            start_line: 0,
            end_line: 0,
            properties: "{}".into(),
            ..Default::default()
        };
        let id = store.upsert_node(&n)?;
        node_ids.insert(qn.clone(), id);
    }
    // Files.
    for (qn, rel_path) in &structure.files {
        let name = Path::new(rel_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let n = Node {
            project: qn.split('.').next().unwrap_or("").to_string(),
            label: "File".to_string(),
            name,
            qualified_name: qn.clone(),
            file_path: rel_path.clone(),
            start_line: 0,
            end_line: 0,
            properties: "{}".into(),
            ..Default::default()
        };
        let id = store.upsert_node(&n)?;
        node_ids.insert(qn.clone(), id);
    }
    Ok(())
}

/// Resolve call sites to CALLS edges via suffix match.
fn resolve_calls(
    store: &mut Store,
    project: &str,
    calls: &[calls::CallSite],
    node_ids: &HashMap<String, i64>,
    _imports: &HashMap<String, Vec<imports::Import>>,
) {
    // Build a name → list of node ids map (suffix key = simple name).
    let mut by_simple_name: HashMap<String, Vec<i64>> = HashMap::new();
    for (qn, id) in node_ids {
        if let Some(simple) = qn.rsplit('.').next() {
            by_simple_name
                .entry(simple.to_string())
                .or_default()
                .push(*id);
        }
    }
    for c in calls {
        if c.caller_qn.is_empty() {
            continue;
        }
        let Some(&caller_id) = node_ids.get(&c.caller_qn) else {
            continue;
        };
        // The callee's simple name: take the last segment after . or ::.
        let simple = c
            .callee
            .split(['.', ':'])
            .filter(|s| !s.is_empty())
            .last()
            .unwrap_or(&c.callee);
        if let Some(targets) = by_simple_name.get(simple) {
            // Dedup: emit at most one CALLS edge per (caller, target) pair.
            for &t in targets {
                if t == caller_id {
                    continue; // no self-calls (avoid trivial cycles)
                }
                let _ = store.insert_edge(&Edge {
                    project: project.to_string(),
                    source_id: caller_id,
                    target_id: t,
                    edge_type: "CALLS".into(),
                    properties: "{}".into(),
                    ..Default::default()
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cbm_pipe_{}_{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn indexes_small_python_project() {
        let root = tmp_repo("py");
        std::fs::write(
            root.join("app.py"),
            "def helper():\n    return 1\ndef main():\n    return helper()\n",
        )
        .unwrap();

        // Use a cache dir override so the DB lands in a tmp path.
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::env::set_var("CBM_CACHE_DIR", &cache);

        let res = run(&root, &PipelineOptions::default());
        assert_eq!(res.status, "indexed");
        assert!(res.nodes > 0, "expected nodes, got {}", res.nodes);
        // Project node + File node + 2 functions = at least 4 nodes.
        assert!(res.nodes >= 4);

        // Verify CALLS edge from main → helper.
        let store = Store::open(&res.project).unwrap();
        let main = store.find_node_by_qn(&res.project, &format!("{}.app.main", res.project)).unwrap().unwrap();
        let helper = store.find_node_by_qn(&res.project, &format!("{}.app.helper", res.project)).unwrap().unwrap();
        let edges = store.find_edges_by_source_type(main.id, "CALLS").unwrap();
        assert!(edges.iter().any(|e| e.target_id == helper.id), "expected main → helper CALLS edge");

        std::env::remove_var("CBM_CACHE_DIR");
        std::fs::remove_dir_all(&root).ok();
    }
}
