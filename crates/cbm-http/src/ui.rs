//! Graph-UI support endpoints (previously "endpoint not implemented").
//!
//! The frontend (ported from the C build) calls these `/api/*` endpoints; the
//! Rust backend only implemented the graph core, so every other call fell
//! through to `handle_api_fallback`. This module implements them:
//!
//!   GET  /api/project-health?name=     — project health dot
//!   GET  /api/adr?project=             — Architecture Decision Record
//!   POST /api/adr                      — save/delete an ADR
//!   GET  /api/browse?path=             — directory listing for the index dialog
//!   POST /api/index                    — kick off a background index job
//!   GET  /api/index-status             — background index jobs (polled)
//!   DELETE /api/project?name=          — delete an indexed project
//!   GET  /api/logs?lines=N             — tail of the rolling log file
//!   GET  /api/processes                — process overview (self)
//!   GET  /api/ui-config                — UI configuration (language, URLs)

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::HeaderMap,
    response::Json,
};
use cbm_core::store::{iso_now, Store};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::AppState;
use crate::tenant;
use crate::inject_auth_headers;

// ── background index jobs (POST /api/index → GET /api/index-status) ───────

/// One background index job; the UI polls `/api/index-status` and shows the
/// running / failed ones.
#[derive(Debug, Clone, serde::Serialize)]
pub struct IndexJob {
    pub slot: u64,
    pub path: String,
    pub status: String, // "indexing" | "done" | "error"
    pub error: Option<String>,
}

static INDEX_JOBS: OnceLock<Mutex<Vec<IndexJob>>> = OnceLock::new();
static NEXT_SLOT: AtomicU64 = AtomicU64::new(1);

fn index_jobs() -> &'static Mutex<Vec<IndexJob>> {
    INDEX_JOBS.get_or_init(|| Mutex::new(Vec::new()))
}

fn add_index_job(path: String) -> u64 {
    let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
    let mut jobs = index_jobs().lock().expect("index jobs lock");
    jobs.push(IndexJob {
        slot,
        path,
        status: "indexing".into(),
        error: None,
    });
    // Keep the history bounded (finished jobs stay listed for the UI).
    if jobs.len() > 50 {
        let remove = jobs.len() - 50;
        jobs.drain(..remove);
    }
    slot
}

fn finish_index_job(slot: u64, ok: bool, error: Option<String>) {
    let mut jobs = index_jobs().lock().expect("index jobs lock");
    if let Some(job) = jobs.iter_mut().find(|j| j.slot == slot) {
        job.status = if ok { "done".into() } else { "error".into() };
        job.error = error;
    }
}

/// `POST /api/index` — start a background `index_repository` job.
/// Body: `{ "root_path": "...", "project_name": "..." }` (project_name optional).
///
/// Creating a knowledge graph is an **open** operation — no access_key/login
/// required (access keys gate *reading* a graph, not building one). If the
/// request carries `Authorization: Bearer` / `x-access-key`, they are passed
/// through so the indexed project is attributed to that user/department.
pub(crate) async fn handle_index(
    State(_state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Json<Value> {
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let Some(root_path) = body
        .get("root_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Json(json!({"isError": true, "error": "root_path is required"}));
    };

    let mut args = json!({
        "repo_path": root_path,
        "mode": "full",
    });
    if let Some(name) = body.get("project_name").and_then(|v| v.as_str()) {
        if !name.trim().is_empty() {
            args["name"] = json!(name.trim());
        }
    }
    // Optional credentials — attribution only, never a gate for creation.
    let args = inject_auth_headers(&headers, "index_repository", &args);

    let slot = add_index_job(root_path.to_string());
    std::thread::Builder::new()
        .name("cbm-index".into())
        .spawn(move || {
            let result = cbm_mcp::server::call_tool("index_repository", &args);
            if result.is_error {
                finish_index_job(slot, false, Some(result.text));
            } else {
                finish_index_job(slot, true, None);
            }
        })
        .expect("spawn index job thread");

    Json(json!({"status": "started", "slot": slot, "project": body.get("project_name")}))
}

/// `GET /api/index-status` — the list of index jobs (indexing/done/error).
pub(crate) async fn handle_index_status() -> Json<Value> {
    let jobs = index_jobs().lock().expect("index jobs lock").clone();
    Json(json!(jobs))
}

// ── project health (Projects tab dot) ──────────────────────────────────────

/// `GET /api/project-health?name=` → `{status, nodes?, edges?, size_bytes?}`
pub(crate) async fn handle_project_health(
    Query(params): Query<HashMap<String, String>>,
    t: tenant::Tenant,
) -> Json<Value> {
    let Some(name) = params.get("name").map(|s| s.as_str()).filter(|s| !s.is_empty()) else {
        return Json(json!({"status": "missing", "reason": "missing name"}));
    };
    if !tenant::can_access(&t, name) {
        return Json(json!({"status": "corrupt", "reason": "forbidden: project not bound to your department"}));
    }
    match Store::open_query(name) {
        Ok(Some(store)) => {
            let nodes = store.count_nodes(name).ok();
            let edges = store.count_edges(name).ok();
            let size_bytes = store
                .path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| m.len())
                .unwrap_or(0);
            match (nodes, edges) {
                (Some(n), Some(e)) => Json(json!({
                    "status": "healthy",
                    "nodes": n,
                    "edges": e,
                    "size_bytes": size_bytes,
                })),
                _ => Json(json!({
                    "status": "corrupt",
                    "reason": "cannot read graph counts",
                })),
            }
        }
        Ok(None) => Json(json!({"status": "missing", "reason": "not indexed yet"})),
        Err(e) => Json(json!({"status": "corrupt", "reason": e.to_string()})),
    }
}

// ── ADR (Architecture Decision Records) ────────────────────────────────────

/// `GET /api/adr?project=` → `{has_adr, content?, updated_at?}`
pub(crate) async fn handle_adr_get(
    Query(params): Query<HashMap<String, String>>,
    t: tenant::Tenant,
) -> Json<Value> {
    let Some(project) = params.get("project").map(|s| s.as_str()).filter(|s| !s.is_empty()) else {
        return Json(json!({"has_adr": false, "error": "missing project"}));
    };
    if !tenant::can_access(&t, project) {
        return Json(json!({"has_adr": false, "error": "forbidden"}));
    }
    match Store::open_query(project) {
        Ok(Some(store)) => match store.get_adr(project) {
            Ok(Some((content, updated_at))) => Json(json!({
                "has_adr": true,
                "content": content,
                "updated_at": updated_at,
            })),
            _ => Json(json!({"has_adr": false})),
        },
        _ => Json(json!({"has_adr": false})),
    }
}

/// `POST /api/adr` body `{project, content}` — upsert; empty content deletes.
pub(crate) async fn handle_adr_post(
    State(_state): State<Arc<AppState>>,
    t: tenant::Tenant,
    body: Bytes,
) -> Json<Value> {
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let Some(project) = body.get("project").and_then(|v| v.as_str()) else {
        return Json(json!({"status": "error", "error": "missing project"}));
    };
    if !tenant::can_access(&t, project) {
        return Json(json!({"status": "error", "error": "forbidden"}));
    }
    let content = body.get("content").and_then(|v| v.as_str()).unwrap_or("");
    match Store::open(project).and_then(|mut s| s.set_adr(project, content)) {
        Ok(()) => Json(json!({"status": "ok", "project": project})),
        Err(e) => Json(json!({"status": "error", "error": e.to_string()})),
    }
}

// ── filesystem browse (create-index dialog) ────────────────────────────────

/// `GET /api/browse?path=` → `{path, dirs, roots, parent}` (or `{error}`).
pub(crate) async fn handle_browse(Query(params): Query<HashMap<String, String>>) -> Json<Value> {
    let raw = params.get("path").cloned().unwrap_or_default();
    let path_str = if raw.is_empty() { "/".to_string() } else { raw };
    let roots = if cfg!(windows) { drive_roots() } else { vec!["/".to_string()] };

    let p = std::path::Path::new(&path_str);
    if !p.is_dir() {
        return Json(json!({
            "error": format!("not a directory: {path_str}"),
            "path": path_str,
            "dirs": [],
            "roots": roots,
            "parent": "/",
        }));
    }

    let mut dirs: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                dirs.push(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    dirs.sort();

    let parent = p
        .parent()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_else(|| "/".to_string());

    Json(json!({
        "path": path_str,
        "dirs": dirs,
        "roots": roots,
        "parent": parent,
    }))
}

/// Windows drive roots (`C:/`, `D:/`, …) that actually exist; POSIX gets `/`.
fn drive_roots() -> Vec<String> {
    let mut v = Vec::new();
    for c in b'A'..=b'Z' {
        let root = format!("{}:/", c as char);
        if std::path::Path::new(&root).exists() {
            v.push(root);
        }
    }
    v
}

// ── project deletion ───────────────────────────────────────────────────────

/// `DELETE /api/project?name=` — delete an indexed project (data tool: needs
/// the department access key from headers).
pub(crate) async fn handle_project_delete(
    Query(params): Query<HashMap<String, String>>,
    t: tenant::Tenant,
    headers: HeaderMap,
) -> Json<Value> {
    let Some(project) = params.get("name").map(|s| s.as_str()).filter(|s| !s.is_empty()) else {
        return Json(json!({"isError": true, "error": "missing name"}));
    };
    if !tenant::can_access(&t, project) {
        return Json(json!({"isError": true, "error": "forbidden"}));
    }
    let args = inject_auth_headers(&headers, "delete_project", &json!({"project": project}));
    let result = cbm_mcp::server::call_tool("delete_project", &args);
    Json(json!({
        "isError": result.is_error,
        "result": serde_json::from_str(&result.text).unwrap_or(json!(result.text)),
    }))
}

// ── logs (Control tab) ─────────────────────────────────────────────────────

/// `GET /api/logs?lines=200` → `{lines: [...]}` — tail of today's log file.
pub(crate) async fn handle_logs(Query(params): Query<HashMap<String, String>>) -> Json<Value> {
    let n = params
        .get("lines")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(200)
        .min(1000);
    let dir = resolve_log_dir();
    // tracing_appender rolling::daily("cbm.log") → cbm.log.YYYY-MM-DD
    let file = dir.join(format!("cbm.log.{}", &iso_now()[..10]));
    let lines = match std::fs::read_to_string(&file) {
        Ok(content) => {
            let all: Vec<&str> = content.lines().collect();
            let start = all.len().saturating_sub(n);
            all[start..].iter().map(|s| s.to_string()).collect()
        }
        Err(_) => Vec::new(),
    };
    Json(json!({ "lines": lines }))
}

/// Mirror of `logging::resolve_log_dir` (that fn lives in the binary crate,
/// which library crates cannot import): `CBM_LOG_DIR` → exe ancestors with a
/// `logs/` dir → `./logs`.
fn resolve_log_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("CBM_LOG_DIR") {
        if !dir.trim().is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = cur {
                if dir.join("logs").is_dir() {
                    return dir.join("logs");
                }
                cur = dir.parent();
            }
        }
    }
    std::path::PathBuf::from("logs")
}

// ── process overview (Control tab) ─────────────────────────────────────────

static STARTED_AT: OnceLock<std::time::Instant> = OnceLock::new();

/// Mark process start (called from `run()`).
pub fn mark_started() {
    STARTED_AT.get_or_init(std::time::Instant::now);
}

/// `GET /api/processes` → `{processes: [self], self_*}`.
/// Minimal honest implementation: reports only the current process (no
/// third-party process-listing dependency); gauges show 0 until a richer
/// backend lands.
pub(crate) async fn handle_processes() -> Json<Value> {
    let elapsed_secs = STARTED_AT
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs();
    let command = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "codebase-memory-mcp".into());
    Json(json!({
        "processes": [{
            "pid": std::process::id(),
            "cpu": 0.0,
            "rss_mb": 0.0,
            "elapsed": format!("{}m {}s", elapsed_secs / 60, elapsed_secs % 60),
            "command": command,
            "is_self": true,
        }],
        "self_rss_mb": 0,
        "self_user_cpu_s": 0,
        "self_sys_cpu_s": 0,
    }))
}

// ── ui-config (language / upstream tracker URL) ────────────────────────────

/// `GET /api/ui-config` → `{lang, upstream_issues_url}`.
pub(crate) async fn handle_ui_config(headers: HeaderMap) -> Json<Value> {
    let lang = headers
        .get("accept-language")
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            if v.to_ascii_lowercase().starts_with("zh") {
                "zh"
            } else {
                "en"
            }
        })
        .unwrap_or("en");
    Json(json!({
        "lang": lang,
        "upstream_issues_url": null,
    }))
}
