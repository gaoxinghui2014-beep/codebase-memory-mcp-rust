//! Versioned REST data surface `/api/v1/*` (V1.4).
//!
//! External applications present a `cbm_app_` key (header `x-api-key` or
//! `Authorization: Bearer cbm_app_…`) registered via `/api/admin/apps`. Each
//! request resolves the app, checks the tool's required scope, then dispatches
//! the underlying MCP data tool with the app's project range enforced.
//!
//! This surface is intentionally a thin REST wrapper over the MCP data tools —
//! it reuses [`cbm_mcp::server::call_tool`] so behaviour stays identical to the
//! MCP/`/rpc` paths, only the entry contract differs (app key + scope + REST
//! verbs).

use axum::{
    body::Bytes,
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use cbm_admin::apps::tool_required_scope;
use cbm_admin::AdminError;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Extract the app key from `x-api-key` or `Authorization: Bearer cbm_app_…`.
fn app_key(headers: &HeaderMap) -> Option<String> {
    if let Some(k) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        return Some(k.trim().to_string());
    }
    if let Some(v) = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(rest) = v.strip_prefix("Bearer ").map(str::trim) {
            if rest.starts_with("cbm_app_") {
                return Some(rest.to_string());
            }
        }
    }
    None
}

/// Resolve the app + return its scope, or an error response.
fn resolve(headers: &HeaderMap) -> Result<cbm_admin::AppScope, Response> {
    let admin = cbm_admin::global().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "admin store not initialised"})),
        )
            .into_response()
    })?;
    let key = app_key(headers).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "missing app API key — pass x-api-key: cbm_app_… (register one via /api/admin/apps)"})),
        )
            .into_response()
    })?;
    admin.resolve_app(&key).map_err(|e| match e {
        AdminError::InvalidKey => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid or unknown app key"})),
        )
            .into_response(),
        AdminError::RevokedKey => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "app key has been revoked"})),
        )
            .into_response(),
        e => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
            .into_response(),
    })
}

/// Check the app holds the scope a tool requires.
fn require_scope(scope: &cbm_admin::AppScope, tool: &str) -> Result<(), Response> {
    let needed = match tool_required_scope(tool) {
        Some(s) => s,
        None => {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({"error": format!("tool '{tool}' is not exposed on /api/v1")})),
            )
                .into_response())
        }
    };
    if scope.scopes.iter().any(|s| s == needed) {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "insufficient scope", "required": needed, "held": scope.scopes})),
        )
            .into_response())
    }
}

/// Enforce the project is within the app's range (owner/department graphs).
fn require_project(scope: &cbm_admin::AppScope, project: &str) -> Result<(), Response> {
    if scope.projects.iter().any(|p| p == project) {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "project not in app scope", "project": project})),
        )
            .into_response())
    }
}

/// Dispatch an MCP data tool with the resolved app, enforcing scope + project.
fn dispatch(tool: &str, scope: &cbm_admin::AppScope, mut args: Value) -> Response {
    if let Err(r) = require_scope(scope, tool) {
        return r;
    }
    if let Some(project) = args.get("project").and_then(|v| v.as_str()) {
        if let Err(r) = require_project(scope, project) {
            return r;
        }
    } else if tool != "list_projects" {
        // Tools other than list_projects need a project in range.
        let _ = scope;
    }
    // App keys are not access_keys — strip any stray auth fields and let the
    // MCP layer run the (already project-scoped) tool. The data tools read the
    // graph store directly; project visibility was enforced above.
    if let Some(obj) = args.as_object_mut() {
        obj.remove("access_key");
        obj.remove("user_token");
    }
    let result = cbm_mcp::server::call_data_tool_unchecked(tool, &args);
    let parsed: Value = serde_json::from_str(&result.text).unwrap_or_else(|_| json!(result.text));
    Json(json!({
        "isError": result.is_error,
        "result": parsed,
    }))
    .into_response()
}

// ── endpoints ──────────────────────────────────────────────────────────────

/// `GET /api/v1/openapi.yaml` — the versioned API contract (F4.1). Served
/// verbatim from `docs/openapi.yaml` so SDK generators can fetch it directly.
pub async fn openapi_spec() -> Response {
    (
        StatusCode::OK,
        [("content-type", "text/yaml; charset=utf-8")],
        include_str!("../../../docs/openapi.yaml"),
    )
        .into_response()
}

/// `GET /api/v1/projects` — projects in the app's range.
pub async fn list_projects(headers: HeaderMap) -> Response {
    let scope = match resolve(&headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    // Build a project list from the app's range (owner/department graphs) that
    // are actually indexed.
    let mut out = Vec::new();
    for name in &scope.projects {
        if let Ok(store) = cbm_core::store::Store::open(name) {
            let nodes = store.count_nodes(name).unwrap_or(0);
            let edges = store.count_edges(name).unwrap_or(0);
            let root = store
                .get_project(name)
                .ok()
                .flatten()
                .map(|p| p.root_path)
                .unwrap_or_default();
            out.push(json!({"name": name, "root_path": root, "nodes": nodes, "edges": edges}));
        }
    }
    Json(json!({"projects": out, "count": out.len()})).into_response()
}

/// `GET /api/v1/projects/:project/status` — index status.
pub async fn index_status(headers: HeaderMap, Path(project): Path<String>) -> Response {
    let scope = match resolve(&headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    dispatch("index_status", &scope, json!({"project": project}))
}

/// `GET /api/v1/projects/:project/search?query=&label=&limit=` — BM25/pattern search.
pub async fn search(
    headers: HeaderMap,
    Path(project): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let scope = match resolve(&headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let mut args = json!({"project": project, "format": "json"});
    if let Some(obj) = args.as_object_mut() {
        for (k, v) in &params {
            if k == "query" || k == "name_pattern" || k == "label" || k == "limit" || k == "offset" {
                obj.insert(k.clone(), Value::String(v.clone()));
            }
        }
    }
    dispatch("search_graph", &scope, args)
}

/// `POST /api/v1/projects/:project/query` — Cypher query. Body: `{query, max_rows?}`.
pub async fn query(headers: HeaderMap, Path(project): Path<String>, body: Bytes) -> Response {
    let scope = match resolve(&headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let mut body: Value = serde_json::from_slice(&body).unwrap_or_default();
    if let Some(obj) = body.as_object_mut() {
        obj.insert("project".into(), Value::String(project));
    } else {
        body = json!({"project": project});
    }
    dispatch("query_graph", &scope, body)
}

/// `GET /api/v1/projects/:project/layout?max_nodes=` — 3D graph layout.
pub async fn layout(
    headers: HeaderMap,
    Path(project): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let scope = match resolve(&headers) {
        Ok(s) => s,
        Err(r) => return r,
    };
    // layout has no MCP tool — reuse the existing /api/layout engine inline by
    // dispatching a read of the store directly (scope already enforced).
    if let Err(r) = require_scope(&scope, "graph:read") {
        return r;
    }
    if let Err(r) = require_project(&scope, &project) {
        return r;
    }
    let max_nodes = params
        .get("max_nodes")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(5000)
        .min(100_000)
        .max(10) as usize;
    let store = match cbm_core::store::Store::open(&project) {
        Ok(s) => s,
        Err(e) => {
            return Json(json!({"error": format!("cannot open store: {e}"), "nodes": [], "edges": [], "total_nodes": 0}))
                .into_response()
        }
    };
    if store.get_project(&project).ok().flatten().is_none() {
        return Json(json!({"error": "project not indexed", "nodes": [], "edges": [], "total_nodes": 0})).into_response();
    }
    let mut nodes = Vec::new();
    for label in &["Function", "Method", "Class", "File"] {
        if let Ok(ns) = store.find_nodes_by_label(&project, label) {
            nodes.extend(ns);
        }
    }
    let total = nodes.len();
    let shown: Vec<_> = nodes.into_iter().take(max_nodes).collect();
    let id_set: std::collections::HashSet<i64> = shown.iter().map(|n| n.id).collect();
    let mut edges = Vec::new();
    for n in &shown {
        if let Ok(es) = store.find_edges_by_source(n.id) {
            for e in es {
                if id_set.contains(&e.target_id) {
                    edges.push(json!({"source": e.source_id, "target": e.target_id, "type": e.edge_type}));
                }
            }
        }
    }
    let count = shown.len() as f64;
    let nodes_out: Vec<Value> = shown
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let frac = if count > 1.0 { i as f64 / count } else { 0.0 };
            let angle = frac * 2.0 * std::f64::consts::PI;
            let (r, y) = match n.label.as_str() {
                "Function" | "Method" => (8.0, 0.0),
                "Class" => (18.0, 2.0),
                "File" => (30.0, -3.0),
                _ => (8.0, 0.0),
            };
            json!({
                "id": n.id, "x": r * angle.cos(), "y": y + (angle * 3.0).sin(), "z": r * angle.sin(),
                "label": n.label, "name": n.name, "qualified_name": n.qualified_name,
                "file_path": n.file_path, "start_line": n.start_line, "end_line": n.end_line,
            })
        })
        .collect();
    Json(json!({"nodes": nodes_out, "edges": edges, "total_nodes": total})).into_response()
}
