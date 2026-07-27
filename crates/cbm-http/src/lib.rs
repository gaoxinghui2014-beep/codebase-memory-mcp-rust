//! cbm-http: the optional HTTP server for the graph UI build.
//!
//! Serves the React frontend on port 9749 (customizable) and exposes:
//!   POST /rpc   → JSON-RPC tool call dispatch
//!   GET  /api/layout  → 3D layout data for graph visualization
//!   GET  /api/repo-info → project metadata (git remote, branch, etc.)
//!   GET  /api/*   → other UI endpoints (stub)
//!   GET  /*      → static files (placeholder)

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::StatusCode,
    response::{Html, Json},
    routing::{get, post},
    Router,
};
use cbm_core::store::Store;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::collections::HashMap;
use utoipa::{OpenApi, ToSchema};
use utoipa_scalar::{Scalar, Servable};

struct AppState {}

/// OpenAPI 文档聚合：把对外暴露的接口（paths）和数据结构（schemas）登记进来，
/// 由 utoipa 在编译期生成 OpenAPI 规范，再通过 Scalar 渲染成交互式 UI。
#[derive(OpenApi)]
#[openapi(
    info(
        title = "codebase-memory-mcp HTTP API",
        version = "0.8.1",
        description = "Codebase knowledge graph HTTP API. Provides tool dispatch (JSON-RPC / RESTful), graph layout, project listing and repository metadata.",
    ),
    paths(
        handle_rpc,
        handle_projects,
        handle_layout,
        handle_repo_info,
        handle_tools_list,
        handle_tool_call,
    ),
    components(schemas(
        RpcRequest,
        RpcResponse,
        ProjectsResponse,
        ProjectSummary,
        LayoutResponse,
        GraphNode,
        GraphEdge,
        RepoInfo,
        ErrorResponse,
        ToolCallRequest,
        ToolCallResponse,
        ToolInfo,
    )),
    tags(
        (name = "rpc", description = "JSON-RPC tool dispatch"),
        (name = "projects", description = "Project listing"),
        (name = "layout", description = "3D graph layout"),
        (name = "repo", description = "Repository metadata"),
        (name = "tools", description = "RESTful tool calling (non-MCP)"),
    ),
)]
struct ApiDoc;

/// Start the HTTP server on the given port.
pub async fn run(port: u16) -> anyhow::Result<()> {
    let state = Arc::new(AppState {});

    let app = Router::new()
        .route("/rpc", post(handle_rpc))
        .route("/api/projects", get(handle_projects))
        .route("/api/layout", get(handle_layout))
        .route("/api/repo-info", get(handle_repo_info))
        // HTTP 工具调用（RESTful，非 MCP 协议）：必须在 /api/*path fallback 之前注册。
        .route("/api/tools", get(handle_tools_list))
        .route("/api/tools/call", post(handle_tool_call))
        .route("/api/*path", get(handle_api_fallback))
        // 交互式 API 文档（Scalar），访问 /apidocs。
        .merge(Scalar::with_url("/apidocs", ApiDoc::openapi()))
        .fallback(get(handle_static))
        .with_state(state);

    let addr = format!("127.0.0.1:{}", port);
    tracing::info!("codebase-memory-mcp UI server listening on http://{}", addr);
    tracing::info!("API docs (Scalar) available at http://{}/apidocs", addr);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

#[derive(Deserialize)]
struct LayoutParams {
    project: String,
    max_nodes: Option<i64>,
    graph: Option<String>,
}

// ──────────────────────────────────────────────────────────────
// OpenAPI schema 定义（仅用于文档生成，handler 仍返回 Json<Value>）
// ──────────────────────────────────────────────────────────────

/// JSON-RPC 请求体。
#[derive(ToSchema)]
struct RpcRequest {
    /// JSON-RPC 方法名，如 `tools/list`、`tools/call`。
    #[allow(dead_code)]
    method: String,
    /// 请求 id（可为 null）。
    #[allow(dead_code)]
    id: Option<Value>,
    /// 方法参数（结构随 method 变化）。
    #[allow(dead_code)]
    params: Option<Value>,
}

/// JSON-RPC 响应。
#[derive(ToSchema)]
struct RpcResponse {
    #[allow(dead_code)]
    jsonrpc: String,
    #[allow(dead_code)]
    id: Value,
    /// 结果对象，结构随方法变化（工具列表 / 调用结果）。
    #[allow(dead_code)]
    result: Value,
}

/// 项目列表响应。
#[derive(ToSchema)]
struct ProjectsResponse {
    #[allow(dead_code)]
    projects: Vec<ProjectSummary>,
}

/// 单个项目的概要信息。
#[derive(ToSchema)]
struct ProjectSummary {
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    root_path: String,
    #[allow(dead_code)]
    nodes: i64,
    #[allow(dead_code)]
    edges: i64,
}

/// 图布局响应。
#[derive(ToSchema)]
struct LayoutResponse {
    #[allow(dead_code)]
    nodes: Vec<GraphNode>,
    #[allow(dead_code)]
    edges: Vec<GraphEdge>,
    #[allow(dead_code)]
    total_nodes: usize,
}

/// 图节点（3D 布局坐标 + 元数据）。
#[derive(ToSchema)]
struct GraphNode {
    #[allow(dead_code)]
    id: i64,
    #[allow(dead_code)]
    x: f64,
    #[allow(dead_code)]
    y: f64,
    #[allow(dead_code)]
    z: f64,
    #[allow(dead_code)]
    label: String,
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    size: f64,
    #[allow(dead_code)]
    color: String,
}

/// 图边（节点间关系）。
#[derive(ToSchema)]
struct GraphEdge {
    #[allow(dead_code)]
    source: i64,
    #[allow(dead_code)]
    target: i64,
    #[allow(dead_code)]
    #[serde(rename = "type")]
    edge_type: String,
}

/// 仓库元数据。
#[derive(ToSchema)]
struct RepoInfo {
    #[allow(dead_code)]
    root_path: String,
    #[allow(dead_code)]
    branch: String,
    #[allow(dead_code)]
    remote_url: String,
    #[allow(dead_code)]
    web_base: String,
    #[allow(dead_code)]
    blob_base: String,
}

/// 通用错误响应。
#[derive(ToSchema)]
struct ErrorResponse {
    #[allow(dead_code)]
    error: String,
}

/// HTTP 工具调用请求体（`POST /api/tools/call`）。
#[derive(ToSchema)]
struct ToolCallRequest {
    /// 工具名，如 `search_graph`、`get_code_snippet`、`list_projects`。
    /// 完整列表见 `GET /api/tools`。
    #[allow(dead_code)]
    tool: String,
    /// 工具参数对象。大多数查询类工具需要 `project`（项目名），
    /// 建议传 `format=json` 以拿到结构化结果。
    #[allow(dead_code)]
    args: Value,
}

/// HTTP 工具调用响应（`POST /api/tools/call`）。
#[derive(ToSchema)]
struct ToolCallResponse {
    /// 工具是否返回错误。
    #[allow(dead_code)]
    is_error: bool,
    /// 工具结果。若工具 `text` 是合法 JSON 则解析后返回对象，否则返回原始字符串。
    #[allow(dead_code)]
    result: Value,
    /// 结构化内容（MCP 工具的 structuredContent，通常等同 result）。
    #[allow(dead_code)]
    structured_content: Value,
}

/// 工具元信息（`GET /api/tools` 列表项）。
#[derive(ToSchema)]
struct ToolInfo {
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    title: String,
    #[allow(dead_code)]
    description: String,
    /// 是否只读（不会修改图谱）。
    #[allow(dead_code)]
    read_only: bool,
    /// 是否破坏性操作（如删除项目）。
    #[allow(dead_code)]
    destructive: bool,
}

/// JSON-RPC 工具调用入口。
///
/// 支持的 method：
/// - `tools/list`：返回所有可用工具及其 input/output schema。
/// - `tools/call`：调用指定工具，参数 `params.name` 为工具名，`params.arguments` 为参数对象。
#[utoipa::path(
    post,
    path = "/rpc",
    tag = "rpc",
    request_body = RpcRequest,
    responses(
        (status = 200, description = "JSON-RPC 响应", body = RpcResponse),
    )
)]
async fn handle_rpc(
    State(_state): State<Arc<AppState>>,
    body: Bytes,
) -> Json<Value> {
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let method = request.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = request.get("id");
    tracing::info!(target: "cbm_http::rpc", method = %method, "POST /rpc received");

    let result = match method {
        "tools/list" => {
            let tools = cbm_mcp::schema::TOOLS;
            let tools_list: Vec<Value> = tools
                .iter()
                .map(|t| {
                    let input_schema: Value =
                        serde_json::from_str(t.input_schema).unwrap_or_default();
                    let output_schema: Value =
                        serde_json::from_str(cbm_mcp::schema::OUTPUT_SCHEMA).unwrap_or_default();
                    json!({
                        "name": t.name,
                        "title": t.title,
                        "description": t.description,
                        "inputSchema": input_schema,
                        "outputSchema": output_schema,
                        "annotations": {
                            "readOnlyHint": t.read_only,
                            "destructiveHint": t.destructive,
                            "idempotentHint": t.idempotent,
                            "openWorldHint": t.open_world,
                        }
                    })
                })
                .collect();
            tracing::info!(target: "cbm_http::rpc", count = tools_list.len(), "tools/list served");
            json!({ "tools": tools_list })
        }
        "tools/call" => {
            let params = request.get("params").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_default();
            tracing::info!(target: "cbm_http::rpc", tool = %tool_name, "tools/call dispatching");
            let result = cbm_mcp::server::call_tool(tool_name, &args);
            if result.is_error {
                tracing::warn!(target: "cbm_http::rpc", tool = %tool_name, "tools/call returned error");
            } else {
                tracing::info!(target: "cbm_http::rpc", tool = %tool_name, "tools/call succeeded");
            }
            json!({
                "content": [ { "type": "text", "text": result.text } ],
                "structuredContent": result.structured_content,
                "isError": result.is_error,
            })
        }
        other => {
            tracing::warn!(target: "cbm_http::rpc", method = %other, "unknown rpc method");
            json!({ "error": "method not found" })
        }
    };

    let mut resp = serde_json::Map::new();
    resp.insert("jsonrpc".into(), Value::String("2.0".into()));
    if let Some(id_val) = id {
        resp.insert("id".into(), id_val.clone());
    } else {
        resp.insert("id".into(), Value::Null);
    }
    resp.insert("result".into(), result);
    Json(Value::Object(resp))
}

/// 获取图谱 3D 布局数据。
///
/// 返回指定项目的节点（带 3D 坐标、颜色、大小）和边，供前端渲染力导向图。
#[utoipa::path(
    get,
    path = "/api/layout",
    tag = "layout",
    params(
        ("project" = String, Query, description = "项目名（存储索引 key）"),
        ("max_nodes" = Option<i64>, Query, description = "最多返回的节点数（默认 5000，上限 100000）"),
        ("graph" = Option<String>, Query, description = "图谱筛选，如 `missed`"),
    ),
    responses(
        (status = 200, description = "布局数据", body = LayoutResponse),
        (status = 200, description = "项目未索引或存储打开失败", body = ErrorResponse),
    )
)]
async fn handle_layout(
    Query(params): Query<LayoutParams>,
) -> Json<Value> {
    let project = &params.project;
    let max_nodes = params.max_nodes.unwrap_or(5000).min(100_000).max(10) as usize;
    let _is_missed = params.graph.as_deref() == Some("missed");
    tracing::info!(
        target: "cbm_http::layout",
        project = %project, max_nodes, "GET /api/layout received"
    );

    let store = match Store::open(project) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(target: "cbm_http::layout", project = %project, error = %e, "cannot open store");
            return Json(json!({
                "error": format!("cannot open store: {}", e),
                "nodes": [], "edges": [], "total_nodes": 0
            }));
        }
    };

    // Verify project exists.
    if store.get_project(project).ok().flatten().is_none() {
        tracing::warn!(target: "cbm_http::layout", project = %project, "project not indexed");
        return Json(json!({
            "error": "project not indexed",
            "nodes": [], "edges": [], "total_nodes": 0
        }));
    }

    // Gather all interesting nodes: Function/Method/Class.
    let mut all_nodes = Vec::new();
    for label in &["Function", "Method", "Class", "File", "Folder", "Project"] {
        if let Ok(nodes) = store.find_nodes_by_label(project, label) {
            all_nodes.extend(nodes);
        }
    }

    let total = all_nodes.len();
    let shown: Vec<_> = all_nodes.into_iter().take(max_nodes).collect();

    // Build a node-id lookup for edge extraction.
    let node_id_set: std::collections::HashSet<i64> =
        shown.iter().map(|n| n.id).collect();

    // Collect edges where both endpoints are in the shown set.
    let mut edges_out = Vec::new();
    for n in &shown {
        if let Ok(edge_list) = store.find_edges_by_source(n.id) {
            for e in edge_list {
                if node_id_set.contains(&e.target_id) {
                    edges_out.push(json!({
                        "source": e.source_id,
                        "target": e.target_id,
                        "type": e.edge_type,
                    }));
                }
            }
        }
    }

    // Compute a simple 3D layout: spiral/cylindrical positioning.
    // Functions/Methods in a ring, Classes out a bit, Files further out.
    let radius = 8.0f64;
    let class_radius = 18.0f64;
    let file_radius = 30.0f64;
    let count = shown.len() as f64;

    let mut nodes_out: Vec<Value> = Vec::with_capacity(shown.len());
    for (i, n) in shown.iter().enumerate() {
        let i_f = i as f64;
        let frac = if count > 1.0 { i_f / count } else { 0.0 };
        let angle = frac * 2.0 * std::f64::consts::PI;

        let (r, y_offset) = match n.label.as_str() {
            "Function" | "Method" => (radius, 0.0),
            "Class" => (class_radius, 2.0),
            "File" => (file_radius, -3.0),
            _ => (radius, 0.0),
        };

        let x = r * angle.cos();
        let z = r * angle.sin();
        let y = y_offset + (angle * 3.0).sin(); // slight vertical variation

        // Color by label (simple palette).
        let color = match n.label.as_str() {
            "Function" => "#4a9eff",
            "Method" => "#7cb9ff",
            "Class" => "#ff9a4a",
            "File" => "#90a4ae",
            "Folder" => "#b0bec5",
            "Project" => "#78909c",
            _ => "#cfd8dc",
        };

        // Size based on degree.
        let call_count = store.find_edges_by_source(n.id)
            .map(|v| v.iter().filter(|e| e.edge_type == "CALLS").count())
            .unwrap_or(0);
        let callee_count = store.find_edges_by_target(n.id)
            .map(|v| v.iter().filter(|e| e.edge_type == "CALLS").count())
            .unwrap_or(0);
        let size = (call_count.max(callee_count) as f64).sqrt().max(4.0).min(12.0);

        nodes_out.push(json!({
            "id": n.id,
            "x": x,
            "y": y,
            "z": z,
            "label": n.label,
            "name": n.name,
            "qualified_name": n.qualified_name,
            "file_path": n.file_path,
            "start_line": n.start_line,
            "end_line": n.end_line,
            "size": size,
            "color": color,
            "status": if call_count == 0 && callee_count == 0 { "single" } else { "normal" },
            "in_calls": callee_count,
        }));
    }

    tracing::info!(
        target: "cbm_http::layout",
        project = %project, shown_nodes = nodes_out.len(),
        edges = edges_out.len(), total_nodes = total,
        "GET /api/layout served"
    );
    Json(json!({
        "nodes": nodes_out,
        "edges": edges_out,
        "total_nodes": total,
    }))
}

/// 获取仓库元数据（根路径、分支、远程地址等）。
#[utoipa::path(
    get,
    path = "/api/repo-info",
    tag = "repo",
    params(
        ("project" = String, Query, description = "项目名"),
    ),
    responses(
        (status = 200, description = "仓库元数据", body = RepoInfo),
        (status = 200, description = "缺少 project 参数", body = ErrorResponse),
    )
)]
async fn handle_repo_info(
    Query(params): Query<HashMap<String, String>>,
) -> Json<Value> {
    let project = params.get("project").map(|s| s.as_str()).unwrap_or("");
    tracing::info!(target: "cbm_http::repo", project = %project, "GET /api/repo-info received");
    if project.is_empty() {
        tracing::warn!(target: "cbm_http::repo", "missing project parameter");
        return Json(json!({"error": "missing project"}));
    }

    if let Ok(store) = Store::open(project) {
        if let Ok(Some(p)) = store.get_project(project) {
            tracing::info!(target: "cbm_http::repo", project = %project, root = %p.root_path, "repo-info served");
            return Json(json!({
                "root_path": p.root_path,
                "branch": "main",
                "remote_url": "",
                "web_base": "",
                "blob_base": "",
            }));
        }
    }
    tracing::warn!(target: "cbm_http::repo", project = %project, "project not found / store unavailable");
    Json(json!({"root_path": "", "branch": "main", "remote_url": "", "web_base": "", "blob_base": ""}))
}

/// 列出所有已索引的项目。
#[utoipa::path(
    get,
    path = "/api/projects",
    tag = "projects",
    responses(
        (status = 200, description = "项目列表", body = ProjectsResponse),
    )
)]
async fn handle_projects() -> Json<Value> {
    tracing::info!(target: "cbm_http::projects", "GET /api/projects received");
    let names = match Store::list_project_names_in_cache() {
        Ok(n) => n,
        Err(e) => {
            tracing::error!(target: "cbm_http::projects", error = %e, "cannot read cache directory");
            return Json(json!({
                "projects": [],
                "error": format!("cannot read cache directory: {}", e)
            }));
        }
    };

    let mut projects: Vec<Value> = Vec::new();
    for name in &names {
        let root_path = if let Ok(s) = Store::open(name) {
            s.get_project(name)
                .ok()
                .flatten()
                .map(|p| p.root_path)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let node_count = Store::open(name)
            .ok()
            .and_then(|s| s.count_nodes(name).ok())
            .unwrap_or(0);
        let edge_count = Store::open(name)
            .ok()
            .and_then(|s| s.count_edges(name).ok())
            .unwrap_or(0);
        projects.push(json!({
            "name": name,
            "root_path": root_path,
            "nodes": node_count,
            "edges": edge_count,
        }));
    }

    tracing::info!(target: "cbm_http::projects", count = projects.len(), "GET /api/projects served");
    Json(json!({ "projects": projects }))
}

/// 列出所有可用工具（与 MCP `tools/list` 同源）。
///
/// 供 HTTP 调用方发现可用工具及其参数 schema，再通过 `POST /api/tools/call` 调用。
#[utoipa::path(
    get,
    path = "/api/tools",
    tag = "tools",
    responses(
        (status = 200, description = "工具列表", body = serde_json::Value),
    )
)]
async fn handle_tools_list() -> Json<Value> {
    tracing::info!(target: "cbm_http::tools", "GET /api/tools received");
    let tools = cbm_mcp::schema::TOOLS;
    let tools_list: Vec<Value> = tools
        .iter()
        .map(|t| {
            let input_schema: Value =
                serde_json::from_str(t.input_schema).unwrap_or(json!({}));
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": input_schema,
                "readOnly": t.read_only,
                "destructive": t.destructive,
                "idempotent": t.idempotent,
            })
        })
        .collect();
    tracing::info!(target: "cbm_http::tools", count = tools_list.len(), "GET /api/tools served");
    Json(json!({ "tools": tools_list }))
}

/// HTTP 工具调用入口（RESTful，非 MCP 协议）。
///
/// 调用方在 body 里指定工具名和参数，直接拿到工具结果（已尝试 JSON 解析），
/// 不需要构造 JSON-RPC 信封。适合脚本、curl、其他服务直接调用。
#[utoipa::path(
    post,
    path = "/api/tools/call",
    tag = "tools",
    request_body = ToolCallRequest,
    responses(
        (status = 200, description = "工具调用结果", body = ToolCallResponse),
    )
)]
async fn handle_tool_call(
    State(_state): State<Arc<AppState>>,
    body: Bytes,
) -> Json<Value> {
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let tool_name = request.get("tool").and_then(|v| v.as_str()).unwrap_or("");
    let args = request.get("args").cloned().unwrap_or(json!({}));
    tracing::info!(target: "cbm_http::tools", tool = %tool_name, "POST /api/tools/call received");

    if tool_name.is_empty() {
        tracing::warn!(target: "cbm_http::tools", "missing tool name");
        return Json(json!({ "isError": true, "error": "missing 'tool' field" }));
    }

    let result = cbm_mcp::server::call_tool(tool_name, &args);
    if result.is_error {
        tracing::warn!(target: "cbm_http::tools", tool = %tool_name, "tool call returned error");
    } else {
        tracing::info!(target: "cbm_http::tools", tool = %tool_name, "tool call succeeded");
    }

    // 对 text 尝试 JSON 解析：合法则返回解析后的对象，否则返回原始字符串。
    // 这样 HTTP 调用方拿到的 result 字段对 JSON 类工具（format=json）是结构化对象，
    // 对文本类工具是字符串，比 MCP 的 content-block 信封更友好。
    let parsed: Value = serde_json::from_str(&result.text).unwrap_or_else(|_| {
        json!(result.text)
    });

    Json(json!({
        "isError": result.is_error,
        "result": parsed,
        "structuredContent": result.structured_content,
    }))
}

async fn handle_api_fallback() -> Json<Value> {
    tracing::warn!(target: "cbm_http", "GET /api/* hit unimplemented fallback endpoint");
    Json(json!({ "error": "endpoint not implemented" }))
}

async fn handle_static() -> (StatusCode, Html<&'static str>) {
    tracing::debug!(target: "cbm_http::static", "serving static placeholder page");
    (
        StatusCode::OK,
        Html(r#"<!DOCTYPE html><html><head><title>CBM UI (Rust)</title><meta charset="utf-8"></head>
<body><h1>codebase-memory-mcp UI (Rust port)</h1>
<p>The graph visualization UI is running via Vite dev server on <a href="http://localhost:5173">port 5173</a>.</p>
<p>This static server is used when the frontend is embedded in the binary.</p>
</body></html>"#),
    )
}
