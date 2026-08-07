//! SQLite-backed graph store. Mirrors the schema and key query surface of
//! `src/store/store.c`. The DDL is byte-compatible so a DB written by the C
//! build is readable here (and vice versa), but we read/write only through our
//! own code — there is no on-disk format coupling beyond the schema itself.

use crate::platform::resolve_cache_dir;
use anyhow::{anyhow, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub const CBM_DB_EXT: &str = ".db";

/// Core data model: a graph node (function, class, file, etc.).
#[derive(Debug, Clone, Default)]
pub struct Node {
    pub id: i64,
    pub project: String,
    pub label: String,
    pub name: String,
    pub qualified_name: String,
    pub file_path: String,
    pub start_line: i64,
    pub end_line: i64,
    /// JSON properties object string (defaults to "{}").
    pub properties: String,
}

/// A directed graph edge between two nodes.
#[derive(Debug, Clone, Default)]
pub struct Edge {
    pub id: i64,
    pub project: String,
    pub source_id: i64,
    pub target_id: i64,
    pub edge_type: String,
    pub properties: String,
}

#[derive(Debug, Clone, Default)]
pub struct Project {
    pub name: String,
    pub indexed_at: String,
    pub root_path: String,
}

#[derive(Debug, Clone, Default)]
pub struct FileHash {
    pub project: String,
    pub rel_path: String,
    pub sha256: String,
    pub mtime_ns: i64,
    pub size: i64,
}

/// One best-effort coverage row (a file the indexer could not fully cover).
#[derive(Debug, Clone, Default)]
pub struct CoverageRow {
    pub rel_path: String,
    pub kind: String,
    pub detail: String,
}

/// The store handle wraps a SQLite connection.
pub struct Store {
    pub conn: Connection,
    /// On-disk path, or None for an in-memory DB.
    pub path: Option<PathBuf>,
}

/// Full DDL. Mirrors `init_schema` in store.c exactly.
pub const SCHEMA_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  name TEXT PRIMARY KEY,
  indexed_at TEXT NOT NULL,
  root_path TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS file_hashes (
  project TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  rel_path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  mtime_ns INTEGER NOT NULL DEFAULT 0,
  size INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (project, rel_path)
);
CREATE TABLE IF NOT EXISTS nodes (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  label TEXT NOT NULL,
  name TEXT NOT NULL,
  qualified_name TEXT NOT NULL,
  file_path TEXT DEFAULT '',
  start_line INTEGER DEFAULT 0,
  end_line INTEGER DEFAULT 0,
  properties TEXT DEFAULT '{}',
  UNIQUE(project, qualified_name)
);
CREATE TABLE IF NOT EXISTS edges (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project TEXT NOT NULL REFERENCES projects(name) ON DELETE CASCADE,
  source_id INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
  target_id INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
  type TEXT NOT NULL,
  properties TEXT DEFAULT '{}',
  url_path_gen TEXT GENERATED ALWAYS AS (json_extract(properties,'$.url_path')),
  local_name_gen TEXT GENERATED ALWAYS AS (CASE WHEN type='IMPORTS'
    THEN coalesce(json_extract(properties,'$.local_name'),'') ELSE '' END),
  UNIQUE(source_id, target_id, type, local_name_gen)
);
CREATE TABLE IF NOT EXISTS project_summaries (
  project TEXT PRIMARY KEY,
  summary TEXT NOT NULL,
  source_hash TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS index_coverage (
  project TEXT NOT NULL,
  rel_path TEXT NOT NULL,
  kind TEXT NOT NULL,
  detail TEXT DEFAULT '',
  PRIMARY KEY (project, rel_path, kind)
);
CREATE TABLE IF NOT EXISTS index_coverage_meta (
  project TEXT PRIMARY KEY REFERENCES projects(name) ON DELETE CASCADE,
  generation TEXT NOT NULL,
  index_mode TEXT NOT NULL,
  recorded_at TEXT NOT NULL,
  recording_status TEXT NOT NULL,
  ignored_files_stored INTEGER NOT NULL DEFAULT 0,
  ignored_files_total INTEGER NOT NULL DEFAULT 0,
  coverage_version INTEGER NOT NULL DEFAULT 1,
  hash_records_complete INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS adr (
  project TEXT PRIMARY KEY REFERENCES projects(name) ON DELETE CASCADE,
  content TEXT NOT NULL DEFAULT '',
  updated_at TEXT NOT NULL DEFAULT ''
);
"#;

pub const INDEX_DDL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_nodes_label ON nodes(project, label);
CREATE INDEX IF NOT EXISTS idx_nodes_name ON nodes(project, name);
CREATE INDEX IF NOT EXISTS idx_nodes_file ON nodes(project, file_path);
CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_id, type);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id, type);
CREATE INDEX IF NOT EXISTS idx_edges_type ON edges(project, type);
CREATE INDEX IF NOT EXISTS idx_edges_target_type ON edges(project, target_id, type);
CREATE INDEX IF NOT EXISTS idx_edges_source_type ON edges(project, source_id, type);
CREATE INDEX IF NOT EXISTS idx_edges_url_path ON edges(project, url_path_gen);
"#;

/// The FTS5 contentless virtual table for BM25 search. The tokenizer is
/// `unicode61`; camelCase splitting is applied to the source text at insert
/// time (see `camel_split`). Byte-compatible with store.c.
pub const FTS_DDL: &str = r#"CREATE VIRTUAL TABLE IF NOT EXISTS nodes_fts USING fts5(
  name, qualified_name, label, file_path,
  content='',
  tokenize='unicode61 remove_diacritics 2'
);"#;

impl Store {
    /// Open an in-memory DB (for tests).
    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let mut s = Store { conn, path: None };
        s.init_schema()?;
        Ok(s)
    }

    /// Open or create a file-backed DB at `path`.
    pub fn open_path(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let mut s = Store {
            conn,
            path: Some(path.to_path_buf()),
        };
        s.configure_pragmas(false)?;
        s.init_schema()?;
        Ok(s)
    }

    /// Open the DB for a named project in the default cache dir.
    pub fn open(project: &str) -> Result<Self> {
        let dir = resolve_cache_dir()
            .ok_or_else(|| anyhow!("cannot resolve cache directory"))?;
        let path = dir.join(format!("{}{}", sanitize_db_name(project)?, CBM_DB_EXT));
        Self::open_path(&path)
    }

    /// Open an existing project DB read-only. Returns None if the file does
    /// not exist (mirrors cbm_store_open_path_query — never creates a DB).
    pub fn open_query(project: &str) -> Result<Option<Self>> {
        let dir = resolve_cache_dir()
            .ok_or_else(|| anyhow!("cannot resolve cache directory"))?;
        let path = dir.join(format!("{}{}", sanitize_db_name(project)?, CBM_DB_EXT));
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let mut s = Store {
            conn,
            path: Some(path),
        };
        s.configure_pragmas_readonly()?;
        Ok(Some(s))
    }

    fn configure_pragmas(&mut self, in_memory: bool) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        self.conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
        if in_memory {
            self.conn.execute_batch("PRAGMA synchronous = OFF;")?;
        } else {
            let _ = self.conn.execute_batch("PRAGMA busy_timeout = 10000;");
            let _ = self.conn.execute_batch("PRAGMA journal_mode = WAL;");
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
            self.conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
            let _ = self
                .conn
                .execute_batch("PRAGMA journal_size_limit = 268435456;");
            let _ = self.conn.execute_batch("PRAGMA mmap_size = 67108864;");
        }
        Ok(())
    }

    fn configure_pragmas_readonly(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        self.conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
        let _ = self.conn.execute_batch("PRAGMA busy_timeout = 10000;");
        let _ = self.conn.execute_batch("PRAGMA mmap_size = 67108864;");
        Ok(())
    }

    /// Create all tables and indexes. Idempotent.
    pub fn init_schema(&mut self) -> Result<()> {
        self.conn.execute_batch(SCHEMA_DDL)?;
        // local_name_gen compat probe — fail if the column is missing (legacy DB).
        self.conn.prepare("SELECT local_name_gen FROM edges LIMIT 0")?;
        // FTS5 — create_if_missing (may fail silently if FTS5 absent, but
        // rusqlite bundled includes it).
        let _ = self.conn.execute_batch(FTS_DDL);
        Ok(())
    }

    /// Create user indexes (call after bulk loads for performance, or at open
    /// for incremental use). Mirrors create_user_indexes.
    pub fn create_indexes(&mut self) -> Result<()> {
        self.conn.execute_batch(INDEX_DDL)?;
        Ok(())
    }

    /// Drop user indexes (for faster bulk inserts). Mirrors drop_indexes.
    pub fn drop_indexes(&mut self) -> Result<()> {
        for stmt in [
            "DROP INDEX IF EXISTS idx_nodes_label;",
            "DROP INDEX IF EXISTS idx_nodes_name;",
            "DROP INDEX IF EXISTS idx_nodes_file;",
            "DROP INDEX IF EXISTS idx_edges_source;",
            "DROP INDEX IF EXISTS idx_edges_target;",
            "DROP INDEX IF EXISTS idx_edges_type;",
            "DROP INDEX IF EXISTS idx_edges_target_type;",
            "DROP INDEX IF EXISTS idx_edges_source_type;",
            "DROP INDEX IF EXISTS idx_edges_url_path;",
        ] {
            let _ = self.conn.execute_batch(stmt);
        }
        Ok(())
    }

    pub fn begin(&mut self) -> Result<()> {
        self.conn.execute_batch("BEGIN")?;
        Ok(())
    }
    pub fn commit(&mut self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        Ok(())
    }
    pub fn rollback(&mut self) -> Result<()> {
        self.conn.execute_batch("ROLLBACK")?;
        Ok(())
    }

    /// Tune pragmas for bulk-write throughput.
    pub fn begin_bulk(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "PRAGMA synchronous = OFF; PRAGMA cache_size = -200000; PRAGMA temp_store = MEMORY;",
        )?;
        Ok(())
    }
    pub fn end_bulk(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "PRAGMA synchronous = NORMAL; PRAGMA cache_size = -2000; PRAGMA temp_store = MEMORY;",
        )?;
        Ok(())
    }

    /// Force WAL checkpoint + optimize.
    pub fn checkpoint(&mut self) -> Result<()> {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let _ = self.conn.execute_batch("PRAGMA optimize;");
        Ok(())
    }

    // ── Project CRUD ──────────────────────────────────────────────────

    pub fn upsert_project(&mut self, name: &str, root_path: &str) -> Result<()> {
        let now = iso_now();
        self.conn.execute(
            "INSERT INTO projects (name, indexed_at, root_path) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET indexed_at = excluded.indexed_at, root_path = excluded.root_path",
            params![name, now, root_path],
        )?;
        Ok(())
    }

    pub fn get_project(&self, name: &str) -> Result<Option<Project>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, indexed_at, root_path FROM projects WHERE name = ?1")?;
        let mut rows = stmt.query(params![name])?;
        if let Some(r) = rows.next()? {
            Ok(Some(Project {
                name: r.get::<_, String>(0)?,
                indexed_at: r.get::<_, String>(1)?,
                root_path: r.get::<_, String>(2)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, indexed_at, root_path FROM projects ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(Project {
                name: r.get::<_, String>(0)?,
                indexed_at: r.get::<_, String>(1)?,
                root_path: r.get::<_, String>(2)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// The project's Architecture Decision Record, if any:
    /// `(content, updated_at)`. `None` when the ADR table is absent (legacy
    /// DBs created before this feature) or the project has no ADR yet.
    pub fn get_adr(&self, project: &str) -> Result<Option<(String, String)>> {
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT content, updated_at FROM adr WHERE project = ?1")
        else {
            // Legacy DB without the adr table (read-only handles never run
            // init_schema) — treat as "no ADR".
            return Ok(None);
        };
        let mut rows = stmt.query(params![project])?;
        if let Some(r) = rows.next()? {
            Ok(Some((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
            )))
        } else {
            Ok(None)
        }
    }

    /// Upsert the project's ADR. Empty content deletes the record.
    pub fn set_adr(&mut self, project: &str, content: &str) -> Result<()> {
        if content.trim().is_empty() {
            self.conn
                .execute("DELETE FROM adr WHERE project = ?1", params![project])?;
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO adr (project, content, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(project) DO UPDATE SET content = excluded.content,
                                                updated_at = excluded.updated_at",
            params![project, content, iso_now()],
        )?;
        Ok(())
    }

    /// List project names from the cache directory by scanning for `.db`
    /// files (used by list_projects MCP tool when no DB is open).
    pub fn list_project_names_in_cache() -> Result<Vec<String>> {
        let dir = match resolve_cache_dir() {
            Some(d) => d,
            None => return Ok(Vec::new()),
        };
        let mut names = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                if let Some(name) = e.file_name().to_str() {
                    if let Some(stripped) = name.strip_suffix(CBM_DB_EXT) {
                        if !stripped.starts_with('_') && !stripped.is_empty() {
                            names.push(stripped.to_string());
                        }
                    }
                }
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn delete_project(&mut self, name: &str) -> Result<()> {
        self.conn.execute("DELETE FROM projects WHERE name = ?1", params![name])?;
        Ok(())
    }

    // ── Node CRUD ─────────────────────────────────────────────────────

    /// Upsert a node. Returns its rowid.
    pub fn upsert_node(&mut self, n: &Node) -> Result<i64> {
        let props = if n.properties.is_empty() {
            "{}"
        } else {
            &n.properties
        };
        self.conn.execute(
            "INSERT INTO nodes (project, label, name, qualified_name, file_path, start_line, end_line, properties)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(project, qualified_name) DO UPDATE SET
               label=excluded.label, name=excluded.name, file_path=excluded.file_path,
               start_line=excluded.start_line, end_line=excluded.end_line, properties=excluded.properties",
            params![
                n.project,
                n.label,
                n.name,
                n.qualified_name,
                n.file_path,
                n.start_line,
                n.end_line,
                props,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Batch upsert nodes; returns their rowids.
    pub fn upsert_node_batch(&mut self, nodes: &[Node]) -> Result<Vec<i64>> {
        let mut ids = Vec::with_capacity(nodes.len());
        let tx = self.conn.transaction()?;
        for n in nodes {
            let props = if n.properties.is_empty() {
                "{}"
            } else {
                &n.properties
            };
            tx.execute(
                "INSERT INTO nodes (project, label, name, qualified_name, file_path, start_line, end_line, properties)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(project, qualified_name) DO UPDATE SET
                   label=excluded.label, name=excluded.name, file_path=excluded.file_path,
                   start_line=excluded.start_line, end_line=excluded.end_line, properties=excluded.properties",
                params![
                    n.project, n.label, n.name, n.qualified_name, n.file_path, n.start_line, n.end_line, props,
                ],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn find_node_by_id(&self, id: i64) -> Result<Option<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id])?;
        if let Some(r) = rows.next()? {
            Ok(Some(row_to_node(r)?))
        } else {
            Ok(None)
        }
    }

    pub fn find_node_by_qn(&self, project: &str, qn: &str) -> Result<Option<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE project = ?1 AND qualified_name = ?2",
        )?;
        let mut rows = stmt.query(params![project, qn])?;
        if let Some(r) = rows.next()? {
            Ok(Some(row_to_node(r)?))
        } else {
            Ok(None)
        }
    }

    pub fn find_nodes_by_name(&self, project: &str, name: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE project = ?1 AND name = ?2 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![project, name], row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_nodes_by_label(&self, project: &str, label: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE project = ?1 AND label = ?2 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![project, label], row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_nodes_by_file(&self, project: &str, file_path: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE project = ?1 AND file_path = ?2 ORDER BY start_line",
        )?;
        let rows = stmt.query_map(params![project, file_path], row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Find nodes whose qualified_name ends with the given suffix at a
    /// dot-boundary (mirrors cbm_store_find_nodes_by_qn_suffix).
    pub fn find_nodes_by_qn_suffix(&self, project: &str, suffix: &str) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, label, name, qualified_name, file_path, start_line, end_line, properties
             FROM nodes WHERE project = ?1
               AND (qualified_name = ?2 OR qualified_name LIKE '%.' || ?2)
             ORDER BY length(qualified_name), id",
        )?;
        let rows = stmt.query_map(params![project, suffix], row_to_node)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_nodes(&self, project: &str) -> Result<i64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM nodes WHERE project = ?1", params![project], |r| {
                r.get(0)
            })?;
        Ok(n)
    }

    // ── Edge CRUD ─────────────────────────────────────────────────────

    pub fn insert_edge(&mut self, e: &Edge) -> Result<i64> {
        let props = if e.properties.is_empty() {
            "{}"
        } else {
            &e.properties
        };
        self.conn.execute(
            "INSERT INTO edges (project, source_id, target_id, type, properties)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(source_id, target_id, type, local_name_gen) DO UPDATE SET properties = excluded.properties",
            params![e.project, e.source_id, e.target_id, e.edge_type, props],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_edge_batch(&mut self, edges: &[Edge]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut count = 0;
        for e in edges {
            let props = if e.properties.is_empty() {
                "{}"
            } else {
                &e.properties
            };
            tx.execute(
                "INSERT INTO edges (project, source_id, target_id, type, properties)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(source_id, target_id, type, local_name_gen) DO UPDATE SET properties = excluded.properties",
                params![e.project, e.source_id, e.target_id, e.edge_type, props],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn count_edges(&self, project: &str) -> Result<i64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM edges WHERE project = ?1", params![project], |r| {
                r.get(0)
            })?;
        Ok(n)
    }

    pub fn count_edges_by_type(&self, project: &str, edge_type: &str) -> Result<i64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM edges WHERE project = ?1 AND type = ?2",
            params![project, edge_type],
            |r| r.get(0),
        )?;
        Ok(n)
    }

    /// Edges where `node_id` is the source (outbound).
    pub fn find_edges_by_source(&self, node_id: i64) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, source_id, target_id, type, properties
             FROM edges WHERE source_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![node_id], row_to_edge)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Edges where `node_id` is the target (inbound).
    pub fn find_edges_by_target(&self, node_id: i64) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, source_id, target_id, type, properties
             FROM edges WHERE target_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![node_id], row_to_edge)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_edges_by_source_type(&self, node_id: i64, edge_type: &str) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, source_id, target_id, type, properties
             FROM edges WHERE source_id = ?1 AND type = ?2 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![node_id, edge_type], row_to_edge)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_edges_by_target_type(&self, node_id: i64, edge_type: &str) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project, source_id, target_id, type, properties
             FROM edges WHERE target_id = ?1 AND type = ?2 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![node_id, edge_type], row_to_edge)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // ── File hashes ───────────────────────────────────────────────────

    pub fn upsert_file_hash(&mut self, h: &FileHash) -> Result<()> {
        self.conn.execute(
            "INSERT INTO file_hashes (project, rel_path, sha256, mtime_ns, size)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project, rel_path) DO UPDATE SET
               sha256=excluded.sha256, mtime_ns=excluded.mtime_ns, size=excluded.size",
            params![h.project, h.rel_path, h.sha256, h.mtime_ns, h.size],
        )?;
        Ok(())
    }

    pub fn delete_nodes_by_file(&mut self, project: &str, file_path: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM nodes WHERE project = ?1 AND file_path = ?2",
            params![project, file_path],
        )?;
        Ok(())
    }

    pub fn delete_nodes_by_project(&mut self, project: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM nodes WHERE project = ?1",
            params![project],
        )?;
        Ok(())
    }

    pub fn delete_edges_by_project(&mut self, project: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM edges WHERE project = ?1",
            params![project],
        )?;
        Ok(())
    }

    // ── Coverage ──────────────────────────────────────────────────────

    pub fn coverage_replace(&mut self, project: &str, rows: &[CoverageRow]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM index_coverage WHERE project = ?1", params![project])?;
        for r in rows {
            tx.execute(
                "INSERT INTO index_coverage (project, rel_path, kind, detail) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(project, rel_path, kind) DO UPDATE SET detail = excluded.detail",
                params![project, r.rel_path, r.kind, r.detail],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn coverage_get(&self, project: &str) -> Result<Vec<CoverageRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT rel_path, kind, detail FROM index_coverage WHERE project = ?1 ORDER BY rel_path",
        )?;
        let rows = stmt.query_map(params![project], |r| {
            Ok(CoverageRow {
                rel_path: r.get::<_, String>(0)?,
                kind: r.get::<_, String>(1)?,
                detail: r.get::<_, String>(2).unwrap_or_default(),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Backfill the FTS5 table from nodes, applying camelCase splitting to the
    /// name. Call after a full index run. Mirrors pipeline.c backfill.
    pub fn fts_backfill(&mut self) -> Result<()> {
        // Delete-all + rebuild. cbm_camel_split is emulated in Rust via a
        // precomputed column written per-row (FTS5 doesn't support custom SQL
        // functions directly, so we build a temp table of split names).
        self.conn.execute_batch("DELETE FROM nodes_fts;")?;
        // Insert in batches via a cursor — rusqlite can't SELECT from one
        // connection while writing to FTS on the same connection in a single
        // statement, so read all rows then insert.
        let rows: Vec<(i64, String, String, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, name, qualified_name, label, file_path FROM nodes",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4).unwrap_or_default(),
                ))
            })?;
            let mut out = Vec::new();
            for r in mapped {
                out.push(r?);
            }
            out
        };
        let tx = self.conn.transaction()?;
        for (id, name, qn, label, file_path) in rows {
            let split_name = camel_split(&name);
            tx.execute(
                "INSERT INTO nodes_fts (rowid, name, qualified_name, label, file_path)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, split_name, qn, label, file_path],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// BM25-ranked full-text search over nodes_fts for a project.
    /// Returns (node_id, bm25_score) pairs ordered by relevance (lower bm25 =
    /// more relevant). Mirrors the C FTS5 MATCH path.
    pub fn bm25_search(
        &self,
        project: &str,
        query: &str,
        limit: i64,
    ) -> Result<Vec<(i64, f64)>> {
        // FTS5 MATCH: split query into tokens joined by " " (implicit AND for
        // multi-token queries in FTS5 default). We use OR-style with '*' prefix
        // to be forgiving of partial matches, matching the BM25 discovery UX.
        let sanitized = fts_match_query(query);
        let sql = "SELECT n.id, bm25(nodes_fts) AS rank
                   FROM nodes_fts
                   JOIN nodes n ON n.id = nodes_fts.rowid
                   WHERE nodes_fts MATCH ?1 AND n.project = ?2
                   ORDER BY rank
                   LIMIT ?3";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![sanitized, project, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Run an arbitrary SQL statement.
    pub fn exec(&mut self, sql: &str) -> Result<()> {
        self.conn.execute_batch(sql)?;
        Ok(())
    }
}

/// Convert a rusqlite Row to a Node.
fn row_to_node(r: &rusqlite::Row) -> rusqlite::Result<Node> {
    Ok(Node {
        id: r.get(0)?,
        project: r.get(1)?,
        label: r.get(2)?,
        name: r.get(3)?,
        qualified_name: r.get(4)?,
        file_path: r.get::<_, String>(5).unwrap_or_default(),
        start_line: r.get::<_, i64>(6).unwrap_or(0),
        end_line: r.get::<_, i64>(7).unwrap_or(0),
        properties: r.get::<_, String>(8).unwrap_or_else(|_| "{}".to_string()),
    })
}

fn row_to_edge(r: &rusqlite::Row) -> rusqlite::Result<Edge> {
    Ok(Edge {
        id: r.get(0)?,
        project: r.get(1)?,
        source_id: r.get(2)?,
        target_id: r.get(3)?,
        edge_type: r.get(4)?,
        properties: r.get::<_, String>(5).unwrap_or_else(|_| "{}".to_string()),
    })
}

/// camelCase splitter: emits the original identifier plus a space-separated
/// split version, so the FTS5 whitespace tokenizer produces both
/// `updateCloudClient` and the word tokens `update`, `cloud`, `client`.
/// Mirrors `sqlite_camel_split`.
pub fn camel_split(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() * 2);
    out.extend_from_slice(bytes);
    // Insert spaces at camelCase boundaries by scanning left-to-right and
    // marking insertion points; we rebuild into a fresh buffer.
    let mut result: Vec<u8> = Vec::with_capacity(bytes.len() * 2);
    for (i, &c) in bytes.iter().enumerate() {
        if camel_should_split(bytes, i) {
            result.push(b' ');
        }
        result.push(c);
    }
    // Prepend the original token so exact matches still work, then the split
    // form. The C version concatenates original + " " + split.
    let original = std::str::from_utf8(&out).unwrap_or("").to_string();
    let split = String::from_utf8(result).unwrap_or_default();
    if split == original {
        original
    } else {
        format!("{} {}", original, split)
    }
}

/// Decide whether to insert a space BEFORE byte i to split a camelCase word
/// boundary. Mirrors `camel_should_split` (lowercase→uppercase, or
/// uppercase-run→uppercase-then-lowercase).
fn camel_should_split(input: &[u8], i: usize) -> bool {
    if i == 0 {
        return false;
    }
    let curr = input[i];
    let prev = input[i - 1];
    let next = if i + 1 < input.len() { input[i + 1] } else { 0 };
    let is_upper = |b: u8| b.is_ascii_uppercase();
    let is_lower = |b: u8| b.is_ascii_lowercase();
    if is_upper(curr) && is_lower(prev) {
        return true;
    }
    if is_upper(curr) && is_upper(prev) && is_lower(next) {
        return true;
    }
    false
}

/// Build a forgiving FTS5 MATCH expression from a free-text query. FTS5 syntax
/// requires quoting tokens; we wrap each whitespace-separated token as a
/// phrase prefix so partial matches work, and OR them together for recall.
fn fts_match_query(query: &str) -> String {
    let tokens: Vec<&str> = query
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        // Match nothing safely.
        return "\"\"".to_string();
    }
    // OR of phrase-prefix queries: "tok1"* OR "tok2"*
    tokens
        .iter()
        .map(|t| {
            // Escape double quotes inside the token.
            let escaped = t.replace('"', "\"\"");
            format!("\"{}\"*", escaped)
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Validate a DB-name candidate: must be [A-Za-z0-9._-], non-empty, no leading
/// dot or '..', after the project_name derivation. Mirrors the validator
/// referenced in fqn.c.
pub fn sanitize_db_name(name: &str) -> Result<String> {
    if name.is_empty() {
        return Err(anyhow!("project name is empty"));
    }
    if name.starts_with('.') {
        return Err(anyhow!("project name starts with '.'"));
    }
    if name.contains("..") {
        return Err(anyhow!("project name contains '..'"));
    }
    for b in name.bytes() {
        let safe = b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-';
        if !safe {
            return Err(anyhow!("project name has unsafe character"));
        }
    }
    Ok(name.to_string())
}

/// Current UTC ISO-8601 timestamp, e.g. "2026-07-26T12:34:56Z".
pub fn iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso_from_unix(secs as i64)
}

/// Format a Unix epoch second as "YYYY-MM-DDTHH:MM:SSZ" (UTC, proleptic).
pub fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let (y, mo, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, m, s)
}

/// Howard Hinnant's days→(y,m,d) algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Allow converting a SqlValue back to a Rust type where needed by tool code.
#[allow(dead_code)]
pub fn sql_value_to_string(v: &SqlValue) -> String {
    match v {
        SqlValue::Null => String::new(),
        SqlValue::Integer(i) => i.to_string(),
        SqlValue::Real(f) => f.to_string(),
        SqlValue::Text(s) => s.clone(),
        SqlValue::Blob(b) => String::from_utf8_lossy(b).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_memory_and_schema() {
        let mut s = Store::open_memory().unwrap();
        s.upsert_project("p1", "/tmp/repo").unwrap();
        let p = s.get_project("p1").unwrap().unwrap();
        assert_eq!(p.root_path, "/tmp/repo");
    }

    #[test]
    fn node_and_edge_crud() {
        let mut s = Store::open_memory().unwrap();
        s.upsert_project("p", "/r").unwrap();
        let a = s
            .upsert_node(&Node {
                project: "p".into(),
                label: "Function".into(),
                name: "foo".into(),
                qualified_name: "p.foo".into(),
                file_path: "a.py".into(),
                start_line: 1,
                end_line: 5,
                ..Default::default()
            })
            .unwrap();
        let b = s
            .upsert_node(&Node {
                project: "p".into(),
                label: "Function".into(),
                name: "bar".into(),
                qualified_name: "p.bar".into(),
                file_path: "b.py".into(),
                start_line: 1,
                end_line: 5,
                ..Default::default()
            })
            .unwrap();
        s.insert_edge(&Edge {
            project: "p".into(),
            source_id: a,
            target_id: b,
            edge_type: "CALLS".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.count_nodes("p").unwrap(), 2);
        assert_eq!(s.count_edges("p").unwrap(), 1);
        assert_eq!(s.find_edges_by_source(a).unwrap().len(), 1);
        assert_eq!(s.find_edges_by_target(b).unwrap().len(), 1);
    }

    #[test]
    fn qn_suffix_match() {
        let mut s = Store::open_memory().unwrap();
        s.upsert_project("p", "/r").unwrap();
        s.upsert_node(&Node {
            project: "p".into(),
            label: "Function".into(),
            name: "foo".into(),
            qualified_name: "p.a.b.foo".into(),
            ..Default::default()
        })
        .unwrap();
        let r = s.find_nodes_by_qn_suffix("p", "foo").unwrap();
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn camel_splitting() {
        assert_eq!(camel_split("foo"), "foo");
        assert_eq!(camel_split("updateCloudClient"), "updateCloudClient update Cloud Client");
        assert_eq!(camel_split("XMLParser"), "XMLParser XML Parser");
    }

    #[test]
    fn fts_search() {
        let mut s = Store::open_memory().unwrap();
        s.upsert_project("p", "/r").unwrap();
        let id = s
            .upsert_node(&Node {
                project: "p".into(),
                label: "Function".into(),
                name: "updateCloudClient".into(),
                qualified_name: "p.updateCloudClient".into(),
                ..Default::default()
            })
            .unwrap();
        s.fts_backfill().unwrap();
        let r = s.bm25_search("p", "update cloud", 10).unwrap();
        assert!(r.iter().any(|(nid, _)| *nid == id));
    }

    #[test]
    fn iso_format() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        // 178_486_8800 = 2026-07-24T04:53:20Z (verified)
        assert_eq!(iso_from_unix(178_486_8800), "2026-07-24T04:53:20Z");
    }
}
