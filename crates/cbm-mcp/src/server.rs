//! MCP server: reads JSON-RPC 2.0 requests from stdin (Content-Length framed),
//! dispatches to the tools and returns responses. Mirrors the C build's
//! `cbm_mcp_server_handle`.
//!
//! Department enforcement (see [`crate::auth`]): every data tool call must
//! carry a valid `access_key` (default `CBM_AUTH_REQUIRED=true`); projects are
//! only visible to the department they are bound to.

use crate::auth;
use crate::prompts;
use crate::protocol;
use crate::result::{self, ToolResult};
use crate::schema;
use cbm_admin::AdminDb;
use cbm_core::store::Store;
use cbm_pipeline::pipeline::{self, IndexMode, PipelineOptions};
use serde_json::{json, Value};
use std::path::Path;

/// Run the MCP server loop on stdin/stdout.
pub fn run() {
    loop {
        let Some((method, params_json, id, id_str)) = protocol::read_request() else {
            break; // EOF
        };
        // MCP 协议：notification（method 以 "notifications/" 开头）不需要回复。
        // 对它们回 error 响应会被客户端的 stdout reader 当成非法 JSON-RPC 帧解析失败（告警噪音）。
        if method.starts_with("notifications/") {
            continue;
        }
        let response = match method.as_str() {
            "initialize" => {
                let p = params_json.as_deref().unwrap_or("{}");
                let result = protocol::initialize_response(p);
                protocol::format_response(id, id_str, &result)
            }
            "ping" => protocol::format_response(id, id_str, &json!({})),
            "resources/list" => {
                protocol::format_response(id, id_str, &json!({"resources": []}))
            }
            "resources/templates/list" => {
                protocol::format_response(id, id_str, &json!({"resourceTemplates": []}))
            }
            "prompts/list" => {
                protocol::format_response(id, id_str, &prompts::list())
            }
            "prompts/get" => {
                let params = params_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let (result_val, error_val) = prompts::get(&params);
                if let Some(e) = error_val {
                    let code = e.get("code").and_then(|v| v.as_i64()).unwrap_or(-32602);
                    let msg = e
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Invalid parameters");
                    protocol::format_error(id, id_str, code, msg)
                } else {
                    protocol::format_response(
                        id,
                        id_str,
                        &result_val.unwrap_or(json!({})),
                    )
                }
            }
            "tools/list" => {
                let result = tools_list_result();
                protocol::format_response(id, id_str, &result)
            }
            "tools/call" => {
                let params: Value = params_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let tool_name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or(json!({}));
                // 经 call_tool（带日志埋点）而非直接 dispatch_tool，
                // 保证 stdio MCP 模式下工具调用也在日志里留痕。
                let result = call_tool(tool_name, &args);
                // Format as MCP result envelope
                let envelope = result.envelope();
                protocol::format_response(id, id_str, &envelope)
            }
            "notifications/cancelled" => {
                // 已被循环顶部的 notifications/* 通用规则拦截，此处不会到达。
                continue;
            }
            _ => {
                protocol::format_error(
                    id,
                    id_str,
                    protocol::JSONRPC_METHOD_NOT_FOUND,
                    "Method not found",
                )
            }
        };
        protocol::write_response(&response);
    }
}

/// Build `tools/list` result: the 15 data tools (with `access_key` injected)
/// plus the admin tools.
fn tools_list_result() -> Value {
    let tools: Vec<Value> = schema::all_tools()
        .map(|t| {
            // Data tools advertise the access_key property; admin tools carry
            // their own admin_key property (schema defines it directly).
            let schema_json = if schema::is_admin_tool(t.name) {
                t.input_schema.to_string()
            } else {
                schema::inject_access_key(t.input_schema)
            };
            let input_schema: Value =
                serde_json::from_str(&schema_json).unwrap_or(json!({}));
            let output_schema: Value =
                serde_json::from_str(schema::OUTPUT_SCHEMA).unwrap_or(json!({}));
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
    json!({ "tools": tools })
}

/// Dispatch a tool call to its handler and return a ToolResult.
///
/// 这是所有工具调用的统一入口（HTTP `/rpc` 的 `tools/call` 与 CLI `cli <tool>` 都经此），
/// 在此埋点可保证任一调用路径都在日志里留痕。
pub fn call_tool(name: &str, args: &Value) -> ToolResult {
    let project = get_project(args).unwrap_or_default();
    tracing::info!(
        target: "cbm_mcp::call_tool",
        tool = %name,
        project = %project,
        "tool call received"
    );
    let started = std::time::Instant::now();
    let result = dispatch_tool(name, args);
    let elapsed_ms = started.elapsed().as_millis();
    if result.is_error {
        tracing::warn!(
            target: "cbm_mcp::call_tool",
            tool = %name, project = %project, elapsed_ms, size = result.text.len(),
            "tool call returned error"
        );
    } else {
        tracing::info!(
            target: "cbm_mcp::call_tool",
            tool = %name, project = %project, elapsed_ms, size = result.text.len(),
            "tool call succeeded"
        );
    }
    result
}

pub fn dispatch_tool(name: &str, args: &Value) -> ToolResult {
    match cbm_admin::global() {
        Some(admin) => dispatch_with_admin(admin, name, args),
        None => auth::not_initialized_error(),
    }
}

/// Dispatch with an explicit admin store (used by the HTTP layer and tests).
fn dispatch_with_admin(admin: &AdminDb, name: &str, args: &Value) -> ToolResult {
    // Admin tools manage tenants — they are not tenant-scoped.
    if schema::is_admin_tool(name) {
        return dispatch_admin_tool(admin, name, args);
    }

    // Creating a knowledge graph (index_repository) is an OPEN operation:
    // access_key controls *reading/searching* an existing graph, not the
    // ability to build a new one. With no credentials presented, index runs
    // without auth (the resulting project has no owner/department until
    // someone binds it); with credentials, the presenter path below validates
    // them and attributes the project.
    let no_credentials = arg_str(args, "access_key").is_none() && arg_str(args, "user_token").is_none();
    if name == "index_repository" && no_credentials {
        let result = tool_index_repository(args);
        if !result.is_error {
            tracing::info!(
                "index_repository ran in open mode — the project is unowned until \
                 bound to a department or re-indexed by a logged-in user"
            );
        }
        return result;
    }

    // Presenter resolution for data tools (access_key + optional user_token).
    let (presenter, args) = match auth::resolve_presenter(admin, args, None) {
        Ok(v) => v,
        Err(e) => return e,
    };

    // Project-scoped enforcement (list_projects is filtered instead).
    if name != "list_projects" {
        if let Some(project) = get_project(&args) {
            if let Err(e) = auth::check_project_access(admin, &presenter, &project) {
                return e;
            }
        }
    }

    match name {
        "list_projects" => tool_list_projects(admin, &args, &presenter),
        "index_repository" => {
            let result = tool_index_repository(&args);
            // Bind the indexed project: personal keys → owner attribution;
            // department keys → department binding (existing behaviour).
            if !result.is_error {
                if let Some(project) = result
                    .structured_content
                    .get("project")
                    .and_then(|v| v.as_str())
                {
                    let repo_path = arg_str(&args, "repo_path").unwrap_or("");
                    if let Some(owner) = presenter
                        .user
                        .as_ref()
                        .map(|u| u.id)
                        .or(presenter.key.as_ref().and_then(|k| k.owner_user_id))
                    {
                        if let Err(e) = admin.register_user_repository(owner, project, repo_path) {
                            tracing::warn!(
                                project,
                                error = %e,
                                "failed to register user repository"
                            );
                        }
                    } else if let Some(dept) = &presenter.department {
                        if let Err(e) =
                            admin.register_repository(dept.department_id, project, repo_path)
                        {
                            tracing::warn!(
                                project,
                                error = %e,
                                "failed to register repository binding"
                            );
                        }
                    }
                }
            }
            result
        }
        "delete_project" => {
            let result = tool_delete_project(&args);
            if !result.is_error {
                if let Some(project) = get_project(&args) {
                    if let Err(e) = admin.unregister_repository(&project) {
                        tracing::warn!(
                            project,
                            error = %e,
                            "failed to unregister repository binding"
                        );
                    }
                }
            }
            result
        }
        _ => dispatch_data_tool(name, &args),
    }
}

/// The original 15-way data-tool dispatch (minus the special-cased tools).
/// Dispatch a data tool **without** presenter/auth resolution (V1.4).
///
/// Used by the versioned REST surface (`/api/v1`) where the caller (a
/// registered app) has already been authenticated, scope-checked and
/// project-range-checked by the HTTP layer. Admin tools and index_repository
/// are refused here — `/api/v1` only exposes read/search/query data tools.
pub fn call_data_tool_unchecked(name: &str, args: &Value) -> ToolResult {
    if schema::is_admin_tool(name) || name == "index_repository" || name == "delete_project" {
        return ToolResult::err(format!("tool '{name}' is not exposed on /api/v1"));
    }
    dispatch_data_tool(name, args)
}

fn dispatch_data_tool(name: &str, args: &Value) -> ToolResult {
    match name {
        "search_graph" => tool_search_graph(args),
        "query_graph" => tool_query_graph(args),
        "trace_path" | "trace_call_path" => tool_trace_path(args),
        "get_code_snippet" => tool_get_code_snippet(args),
        "get_graph_schema" => tool_get_graph_schema(args),
        "get_architecture" => tool_get_architecture(args),
        "search_code" => tool_search_code(args),
        "index_status" => tool_index_status(args),
        "check_index_coverage" => tool_check_index_coverage(args),
        "detect_changes" => tool_detect_changes(args),
        "manage_adr" => tool_manage_adr(args),
        "ingest_traces" => tool_ingest_traces(args),
        _ => ToolResult::err(format!("unknown tool: {}", name)),
    }
}

// ── Admin tool implementations (department / key / project management) ─────

/// Dispatch an admin tool. Gated by `CBM_ADMIN_API_KEY` when configured.
fn dispatch_admin_tool(admin: &AdminDb, name: &str, args: &Value) -> ToolResult {
    if let Err(e) = auth::check_admin(admin, args) {
        return e;
    }
    match name {
        "admin_create_department" => tool_admin_create_department(admin, args),
        "admin_list_departments" => tool_admin_list_departments(admin),
        "admin_list_keys" => tool_admin_list_keys(admin, args),
        "admin_reset_key" => tool_admin_reset_key(admin, args),
        "admin_revoke_key" => tool_admin_revoke_key(admin, args),
        "admin_bind_project" => tool_admin_bind_project(admin, args),
        "admin_list_projects" => tool_admin_list_projects(admin),
        "admin_create_user" => tool_admin_create_user(admin, args),
        "admin_list_users" => tool_admin_list_users(admin),
        "admin_delete_user" => tool_admin_delete_user(admin, args),
        "admin_create_role" => tool_admin_create_role(admin, args),
        "admin_list_roles" => tool_admin_list_roles(admin),
        "admin_delete_role" => tool_admin_delete_role(admin, args),
        "admin_set_user_roles" => tool_admin_set_user_roles(admin, args),
        "admin_create_workspace" => tool_admin_create_workspace(admin, args),
        "admin_list_workspaces" => tool_admin_list_workspaces(admin, args),
        "admin_workspace_members_add" => tool_admin_workspace_members_add(admin, args),
        "admin_workspace_members_remove" => tool_admin_workspace_members_remove(admin, args),
        "admin_department_set_managers" => tool_admin_department_set_managers(admin, args),
        "admin_department_list_managers" => tool_admin_department_list_managers(admin, args),
        "admin_create_invitation" => tool_admin_create_invitation(admin, args),
        "admin_list_invitations" => tool_admin_list_invitations(admin),
        "admin_set_user_status" => tool_admin_set_user_status(admin, args),
        "admin_create_app" => tool_admin_create_app(admin, args),
        "admin_list_apps" => tool_admin_list_apps(admin),
        "admin_revoke_app" => tool_admin_revoke_app(admin, args),
        _ => ToolResult::err(format!("unknown admin tool: {}", name)),
    }
}

// ── user & role admin tools ─────────────────────────────────────────────────

fn tool_admin_create_user(admin: &AdminDb, args: &Value) -> ToolResult {
    let username = arg_str(args, "username").unwrap_or("");
    let password = arg_str(args, "password").unwrap_or("");
    let display_name = arg_str(args, "display_name").unwrap_or("");
    match admin.create_user(username, password, display_name) {
        Ok(user) => ToolResult::ok(
            json!({"status": "created", "user": user}).to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "create_user failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_users(admin: &AdminDb) -> ToolResult {
    match admin.list_users() {
        Ok(users) => ToolResult::ok(json!({"count": users.len(), "users": users}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_users failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_delete_user(admin: &AdminDb, args: &Value) -> ToolResult {
    let user_id = match args.get("user_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "user_id is required"}).to_string()),
    };
    match admin.delete_user(user_id) {
        Ok(true) => ToolResult::ok(json!({"status": "deleted", "id": user_id}).to_string()),
        Ok(false) => ToolResult::err(
            json!({"error": "user not found", "user_id": user_id}).to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "delete_user failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_create_role(admin: &AdminDb, args: &Value) -> ToolResult {
    let name = arg_str(args, "name").unwrap_or("");
    let description = arg_str(args, "description").unwrap_or("");
    match admin.create_role(name, description) {
        Ok(role) => ToolResult::ok(json!({"status": "created", "role": role}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "create_role failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_roles(admin: &AdminDb) -> ToolResult {
    match admin.list_roles() {
        Ok(roles) => ToolResult::ok(json!({"count": roles.len(), "roles": roles}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_roles failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_delete_role(admin: &AdminDb, args: &Value) -> ToolResult {
    let role_id = match args.get("role_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "role_id is required"}).to_string()),
    };
    match admin.delete_role(role_id) {
        Ok(true) => ToolResult::ok(json!({"status": "deleted", "id": role_id}).to_string()),
        Ok(false) => ToolResult::err(
            json!({"error": "role not found", "role_id": role_id}).to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "delete_role failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_set_user_roles(admin: &AdminDb, args: &Value) -> ToolResult {
    let user_id = match args.get("user_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "user_id is required"}).to_string()),
    };
    let role_ids: Vec<i64> = args
        .get("role_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    match admin.set_user_roles(user_id, &role_ids) {
        Ok(()) => ToolResult::ok(json!({"status": "updated", "user_id": user_id}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "set_user_roles failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

// ── organization admin tools (workspaces & department managers, V1.1) ──────

fn tool_admin_create_workspace(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "department_id is required"}).to_string()),
    };
    let name = match arg_str(args, "name") {
        Some(n) => n,
        None => return ToolResult::err(json!({"error": "name is required"}).to_string()),
    };
    let description = arg_str(args, "description").unwrap_or("");
    let created_by = match args.get("created_by").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "created_by is required"}).to_string()),
    };
    match admin.create_workspace(department_id, name, description, created_by) {
        Ok(ws) => ToolResult::ok(json!({"status": "created", "workspace": ws}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "create_workspace failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_workspaces(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = args.get("department_id").and_then(|v| v.as_i64());
    match admin.list_workspaces(department_id) {
        Ok(workspaces) => {
            ToolResult::ok(json!({"count": workspaces.len(), "workspaces": workspaces}).to_string())
        }
        Err(e) => ToolResult::err(
            json!({"error": "list_workspaces failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_workspace_members_add(admin: &AdminDb, args: &Value) -> ToolResult {
    let workspace_id = match args.get("workspace_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "workspace_id is required"}).to_string())
        }
    };
    let user_ids: Vec<i64> = args
        .get("user_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    if user_ids.is_empty() {
        return ToolResult::err(json!({"error": "user_ids is required"}).to_string());
    }
    match admin.add_workspace_members(workspace_id, &user_ids, 0) {
        Ok(added) => ToolResult::ok(json!({"status": "added", "added": added}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "add_workspace_members failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_workspace_members_remove(admin: &AdminDb, args: &Value) -> ToolResult {
    let workspace_id = match args.get("workspace_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "workspace_id is required"}).to_string())
        }
    };
    let user_id = match args.get("user_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "user_id is required"}).to_string()),
    };
    match admin.remove_workspace_member(workspace_id, user_id) {
        Ok(true) => ToolResult::ok(json!({"status": "removed", "user_id": user_id}).to_string()),
        Ok(false) => ToolResult::err(
            json!({"error": "membership not found", "workspace_id": workspace_id, "user_id": user_id}).to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "remove_workspace_member failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_department_set_managers(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    let user_ids: Vec<i64> = args
        .get("user_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    match admin.set_department_managers(department_id, &user_ids, 0) {
        Ok(()) => ToolResult::ok(json!({"status": "updated", "department_id": department_id}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "set_department_managers failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_department_list_managers(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    match admin.department_managers(department_id) {
        Ok(managers) => {
            ToolResult::ok(json!({"count": managers.len(), "managers": managers}).to_string())
        }
        Err(e) => ToolResult::err(
            json!({"error": "list_department_managers failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

// ── invitation & account-status admin tools (V1.2) ─────────────────────────

fn tool_admin_create_invitation(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = args.get("department_id").and_then(|v| v.as_i64());
    let expires_in_days = args.get("expires_in_days").and_then(|v| v.as_u64()).map(|d| d as u32);
    match admin.create_invitation(department_id, expires_in_days, 0) {
        Ok(inv) => ToolResult::ok(
            json!({
                "status": "created",
                "invitation": inv,
                "message": "Share this code with the invitee — it is single-use."
            })
            .to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "create_invitation failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_invitations(admin: &AdminDb) -> ToolResult {
    match admin.list_invitations() {
        Ok(invs) => ToolResult::ok(json!({"count": invs.len(), "invitations": invs}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_invitations failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_set_user_status(admin: &AdminDb, args: &Value) -> ToolResult {
    let user_id = match args.get("user_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "user_id is required"}).to_string()),
    };
    let status = match arg_str(args, "status") {
        Some(s) => s,
        None => return ToolResult::err(json!({"error": "status is required"}).to_string()),
    };
    match admin.set_user_status(user_id, status) {
        Ok(()) => ToolResult::ok(json!({"status": "updated", "user_id": user_id, "new_status": status}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "set_user_status failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

// ── app client admin tools (V1.4) ──────────────────────────────────────────

fn tool_admin_create_app(admin: &AdminDb, args: &Value) -> ToolResult {
    let name = match arg_str(args, "name") {
        Some(n) => n,
        None => return ToolResult::err(json!({"error": "name is required"}).to_string()),
    };
    let scopes: Vec<String> = args
        .get("scopes")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let owner_user_id = args.get("owner_user_id").and_then(|v| v.as_i64());
    let department_id = args.get("department_id").and_then(|v| v.as_i64());
    match admin.create_app(&name, &scopes, owner_user_id, department_id) {
        Ok((app, plain)) => ToolResult::ok(
            json!({
                "app": app,
                "api_key": plain,
                "warning": "Store this key now — it is shown only once (only its SHA-256 hash is persisted)."
            })
            .to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "create_app failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_apps(admin: &AdminDb) -> ToolResult {
    match admin.list_apps() {
        Ok(apps) => ToolResult::ok(json!({"count": apps.len(), "apps": apps}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_apps failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_revoke_app(admin: &AdminDb, args: &Value) -> ToolResult {
    let app_id = match args.get("app_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "app_id is required"}).to_string()),
    };
    match admin.revoke_app(app_id) {
        Ok(true) => ToolResult::ok(json!({"status": "revoked", "app_id": app_id}).to_string()),
        Ok(false) => ToolResult::err(json!({"error": "app not found", "app_id": app_id}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "revoke_app failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_create_department(admin: &AdminDb, args: &Value) -> ToolResult {
    let name = match arg_str(args, "name") {
        Some(n) => n,
        None => return ToolResult::err(json!({"error": "name is required"}).to_string()),
    };
    let description = arg_str(args, "description").unwrap_or("");
    match admin.create_department(name, description) {
        Ok((dept, plain)) => ToolResult::ok(
            json!({
                "department": dept,
                "access_key": plain,
                "warning": "Store this key now — it is shown only once (only its SHA-256 hash is persisted)."
            })
            .to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "create_department failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_departments(admin: &AdminDb) -> ToolResult {
    match admin.list_departments() {
        Ok(depts) => ToolResult::ok(json!({"count": depts.len(), "departments": depts}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_departments failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_keys(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    match admin.list_keys(department_id) {
        Ok(keys) => ToolResult::ok(json!({"count": keys.len(), "keys": keys}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_keys failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_reset_key(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    let key_id = match args.get("key_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "key_id is required"}).to_string()),
    };
    match admin.reset_key(department_id, key_id) {
        Ok(plain) => ToolResult::ok(
            json!({
                "access_key": plain,
                "warning": "Store this key now — it is shown only once; the old key is revoked immediately."
            })
            .to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "reset_key failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_revoke_key(admin: &AdminDb, args: &Value) -> ToolResult {
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    let key_id = match args.get("key_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => return ToolResult::err(json!({"error": "key_id is required"}).to_string()),
    };
    match admin.revoke_key(department_id, key_id) {
        Ok(()) => ToolResult::ok(json!({"status": "revoked"}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "revoke_key failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_bind_project(admin: &AdminDb, args: &Value) -> ToolResult {
    let project = match arg_str(args, "project") {
        Some(p) => p,
        None => return ToolResult::err(json!({"error": "project is required"}).to_string()),
    };
    let department_id = match args.get("department_id").and_then(|v| v.as_i64()) {
        Some(id) => id,
        None => {
            return ToolResult::err(json!({"error": "department_id is required"}).to_string())
        }
    };
    match admin.register_repository(department_id, project, "") {
        Ok(()) => ToolResult::ok(
            json!({"status": "bound", "project": project, "department_id": department_id})
                .to_string(),
        ),
        Err(e) => ToolResult::err(
            json!({"error": "bind_project failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

fn tool_admin_list_projects(admin: &AdminDb) -> ToolResult {
    match admin.list_repositories() {
        Ok(repos) => ToolResult::ok(json!({"count": repos.len(), "projects": repos}).to_string()),
        Err(e) => ToolResult::err(
            json!({"error": "list_projects failed", "detail": e.to_string()}).to_string(),
        ),
    }
}

// ── Tool implementations ────────────────────────────────────────

/// Helper: get string argument.
fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

/// Helper: project name from args. Returns None if missing.
fn get_project(args: &Value) -> Option<String> {
    arg_str(args, "project").map(|s| s.to_string())
}

/// Helper: open a project store, returning an error tool result on failure.
fn open_store(project: &str) -> Result<Store, ToolResult> {
    match Store::open(project) {
        Ok(s) => {
            // Verify the project exists in the DB.
            if s.get_project(project).map(|p| p.is_none()).unwrap_or(true) {
                let available = Store::list_project_names_in_cache().unwrap_or_default();
                let err_text = result::project_not_found_error(&available);
                return Err(ToolResult::err(err_text));
            }
            Ok(s)
        }
        Err(e) => {
            let err_text = json!({
                "error": "cannot open project store",
                "detail": e.to_string()
            })
            .to_string();
            Err(ToolResult::err(err_text))
        }
    }
}

fn tool_list_projects(admin: &AdminDb, _args: &Value, presenter: &cbm_admin::Presenter) -> ToolResult {
    let all_names = match Store::list_project_names_in_cache() {
        Ok(n) => n,
        Err(_) => {
            return ToolResult::err(
                json!({
                    "error": "cannot read cache directory",
                    "hint": "Check directory permissions or run index_repository first."
                })
                .to_string(),
            )
        }
    };
    // Personal key → only the key's bound projects; department key → the
    // department's projects; open mode → everything.
    let names: Vec<String> = if presenter.open_mode {
        all_names
    } else if presenter.key.as_ref().map(|k| k.owner_user_id.is_some()).unwrap_or(false) {
        let bound: std::collections::HashSet<String> = presenter
            .key
            .as_ref()
            .map(|k| k.projects.iter().cloned().collect())
            .unwrap_or_default();
        all_names.into_iter().filter(|n| bound.contains(n)).collect()
    } else if let Some(dept) = &presenter.department {
        match admin.list_projects_for(dept.department_id) {
            Ok(bound) => {
                let bound: std::collections::HashSet<String> =
                    bound.into_iter().map(|r| r.project).collect();
                all_names.into_iter().filter(|n| bound.contains(n)).collect()
            }
            Err(e) => {
                return ToolResult::err(
                    json!({"error": "cannot list department projects", "detail": e.to_string()})
                        .to_string(),
                )
            }
        }
    } else {
        Vec::new()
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
            "edges": edge_count
        }));
    }
    let mut m = serde_json::Map::new();
    m.insert("projects".into(), Value::Array(projects));
    if names.is_empty() {
        m.insert(
            "hint".into(),
            Value::String(
                "No projects indexed (or none bound to your department). Call index_repository(repo_path=...) first or ask an admin to bind projects."
                    .into(),
            ),
        );
    }
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_index_repository(args: &Value) -> ToolResult {
    let repo_path = match arg_str(args, "repo_path") {
        Some(p) => p,
        None => {
            return ToolResult::err(json!({"error":"repo_path is required"}).to_string())
        }
    };
    let mode_str = arg_str(args, "mode").unwrap_or("full");
    let mode = IndexMode::from_str(mode_str).unwrap_or(IndexMode::Full);
    let name_override = arg_str(args, "name").map(|s| s.to_string());

    let opts = PipelineOptions {
        mode,
        name: name_override,
        ..Default::default()
    };
    let result = pipeline::run(Path::new(repo_path), &opts);
    let mut m = serde_json::Map::new();
    m.insert("project".into(), Value::String(result.project.clone()));
    m.insert("status".into(), Value::String(result.status.clone()));
    m.insert("nodes".into(), json!(result.nodes));
    m.insert("edges".into(), json!(result.edges));
    let is_error = result.status == "error";
    if is_error {
        m.insert(
            "hint".into(),
            Value::String(result.error.unwrap_or_else(|| "unknown error".to_string())),
        );
    }
    let text = serde_json::to_string(&Value::Object(m)).unwrap_or_default();
    let is_error = result.status == "error";
    // Compute structured_content: try to parse text as JSON object.
    let structured_content = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| {
            if is_error {
                serde_json::json!({"error": text})
            } else {
                serde_json::json!({"text": text})
            }
        });
    ToolResult {
        text,
        is_error,
        structured_content,
    }
}

fn tool_search_graph(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => {
            return ToolResult::err(result::missing_project_error())
        }
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };

    let query = arg_str(args, "query");
    let name_pattern = arg_str(args, "name_pattern");
    let label = arg_str(args, "label");
    let _file_pattern = arg_str(args, "file_pattern");
    let limit = args
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(50)
        .min(10000);
    let offset = args.get("offset").and_then(|v| v.as_i64()).unwrap_or(0);
    let fmt = arg_str(args, "format").unwrap_or("tree");

    // Check for semantic_query (not implemented, return empty).
    let semantic = args.get("semantic_query");
    let has_semantic = semantic.and_then(|v| v.as_array()).map_or(false, |a| !a.is_empty());

    if let Some(q) = query {
        // BM25 search.
        let matches = store.bm25_search(&project, q, limit + offset).unwrap_or_default();
        let total = matches.len() as i64;
        let page: Vec<_> = matches.into_iter().skip(offset as usize).take(limit as usize).collect();
        let has_more = total > offset + limit;
        if fmt == "json" {
            let mut rows: Vec<Value> = Vec::new();
            for (nid, rank) in &page {
                if let Ok(Some(node)) = store.find_node_by_id(*nid) {
                    rows.push(json!([
                        node.qualified_name,
                        node.label,
                        node.file_path,
                        format!("{}-{}", node.start_line, node.end_line),
                        rank,
                    ]));
                }
            }
            let mut m = serde_json::Map::new();
            m.insert("total".into(), json!(total));
            m.insert("search_mode".into(), json!("bm25"));
            m.insert("has_more".into(), json!(has_more));
            m.insert(
                "cols".into(),
                json!(["qn", "label", "file", "lines", "rank"]),
            );
            m.insert("rows".into(), Value::Array(rows));
            if has_semantic {
                m.insert(
                    "semantic_results".into(),
                    json!([]),
                );
            }
            ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
        } else {
            let mut t = crate::toon::Toon::new();
            t.scalar("total", &total.to_string());
            t.scalar("search_mode", "bm25");
            t.table("results", &["qn", "label", "file", "lines", "rank"], page.len());
            for (nid, rank) in &page {
                if let Ok(Some(node)) = store.find_node_by_id(*nid) {
                    t.row(&[
                        &node.qualified_name,
                        &node.label,
                        &node.file_path,
                        &format!("{}-{}", node.start_line, node.end_line),
                        &format!("{:.4}", rank),
                    ]);
                }
            }
            if has_more {
                t.scalar("has_more", "true");
            }
            ToolResult::ok(t.finish())
        }
    } else if let Some(pat) = name_pattern {
        // Regex search via the store.
        let re = match regex::Regex::new(pat) {
            Ok(r) => r,
            Err(e) => return ToolResult::err(format!("invalid regex: {}", e)),
        };
        // Iterate nodes (no dedicated regex search in store, so we do a linear
        // scan filtered by name_pattern).
        let mut results: Vec<Value> = Vec::new();
        let mut count = 0i64;
        // Use SQLite to find all nodes for the project, then filter by regex.
        // Fallback: the real filtering is done below via find_nodes_by_label.
        
        // Since we don't have a dedicated regex search, we approximate by reading
        // all Function/Method nodes. In production the store would provide this.
        let _label_filter = label.unwrap_or("");
        let all_nodes = {
            // Try to get all Function nodes
            let mut nodes = store.find_nodes_by_label(&project, "Function").unwrap_or_default();
            nodes.extend(store.find_nodes_by_label(&project, "Method").unwrap_or_default());
            nodes.extend(store.find_nodes_by_label(&project, "Class").unwrap_or_default());
            nodes
        };
        for n in &all_nodes {
            if !re.is_match(&n.name) {
                // Also check qualified_name
                if let Some(qp) = arg_str(args, "qn_pattern") {
                    if let Ok(qre) = regex::Regex::new(qp) {
                        if !qre.is_match(&n.qualified_name) {
                            continue;
                        }
                    }
                } else {
                    continue;
                }
            }
            count += 1;
            if count <= offset {
                continue;
            }
            if results.len() >= limit as usize {
                break;
            }
            let (in_deg, out_deg) = {
                let edges = store.find_edges_by_source(n.id).unwrap_or_default();
                (edges.len() as i64, store.find_edges_by_target(n.id).unwrap_or_default().len() as i64)
            };
            results.push(json!({
                "qn": n.qualified_name,
                "label": n.label,
                "file": n.file_path,
                "lines": format!("{}-{}", n.start_line, n.end_line),
                "in": in_deg,
                "out": out_deg,
            }));
        }
        let total = count;
        let has_more = total > offset + results.len() as i64;

        if fmt == "json" {
            let mut m = serde_json::Map::new();
            m.insert("total".into(), json!(total));
            m.insert("has_more".into(), json!(has_more));
            m.insert(
                "cols".into(),
                json!(["name", "label", "lines", "in", "out"]),
            );
            let groups = group_by_prefix(&results);
            m.insert("groups".into(), groups);
            if has_semantic {
                m.insert("semantic_results".into(), json!([]));
            }
            ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
        } else {
            let mut t = crate::toon::Toon::new();
            t.scalar("total", &total.to_string());
            // Group by prefix
            let groups = group_results_tabular(&results);
            let total_shown = results.len();
            t.table("results", &["name", "label", "lines", "in", "out"], total_shown);
            for (prefix, file, rows) in groups {
                t.group_header(&prefix, &file);
                for r in rows {
                    let name_short = r["qn"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("");
                    t.row(&[
                        name_short,
                        r["label"].as_str().unwrap_or(""),
                        r["lines"].as_str().unwrap_or(""),
                        &r["in"].as_i64().unwrap_or(0).to_string(),
                        &r["out"].as_i64().unwrap_or(0).to_string(),
                    ]);
                }
            }
            if has_more {
                t.scalar("has_more", "true");
            }
            ToolResult::ok(t.finish())
        }
    } else {
        // No query, no name_pattern — return total count or hint.
        let total = store.count_nodes(&project).unwrap_or(0);
        ToolResult::ok(
            json!({"total": total, "results": [], "has_more": false}).to_string(),
        )
    }
}

fn group_by_prefix(results: &[Value]) -> Value {
    let mut groups: Vec<Value> = Vec::new();
    let mut i = 0;
    while i < results.len() {
        let qn = results[i]["qn"].as_str().unwrap_or("");
        let file = results[i]["file"].as_str().unwrap_or("");
        let mut prefix = String::new();
        if let Some(dot) = qn.rfind('.') {
            prefix = qn[..dot].to_string();
        }
        let mut rows: Vec<Value> = Vec::new();
        while i < results.len() {
            let qn = results[i]["qn"].as_str().unwrap_or("");
            let this_prefix = qn.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
            if this_prefix != prefix {
                break;
            }
            let name = qn.rsplit('.').next().unwrap_or(qn);
            rows.push(json!([
                name,
                results[i]["label"],
                results[i]["lines"],
                results[i]["in"],
                results[i]["out"],
            ]));
            i += 1;
        }
        groups.push(json!({
            "qn_prefix": prefix,
            "file": file,
            "rows": rows,
        }));
    }
    Value::Array(groups)
}

/// Simplified: the TOON output grouping. Returns (prefix, file, [{qn_name, label, lines, in_str, out_str}]).
fn group_results_tabular(results: &[Value]) -> Vec<(String, String, Vec<Value>)> {
    let mut groups: Vec<(String, String, Vec<Value>)> = Vec::new();
    let mut i = 0;
    while i < results.len() {
        let qn = results[i]["qn"].as_str().unwrap_or("");
        let file = results[i]["file"].as_str().unwrap_or("");
        let prefix = qn.rsplit_once('.').map(|(p, _)| p.to_string()).unwrap_or_default();
        let mut rows: Vec<Value> = Vec::new();
        while i < results.len() {
            let qn = results[i]["qn"].as_str().unwrap_or("");
            let this_prefix = qn.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
            if this_prefix != prefix {
                break;
            }
            rows.push(results[i].clone());
            i += 1;
        }
        groups.push((prefix, file.to_string(), rows));
    }
    groups
}

fn tool_query_graph(_args: &Value) -> ToolResult {
    ToolResult::err(
        "query_graph is not yet implemented in the Rust build. Use search_graph for structural queries instead."
            .to_string(),
    )
}

fn tool_trace_path(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let func_name = match arg_str(args, "function_name") {
        Some(n) => n,
        None => {
            return ToolResult::err(
                json!({"error": "function_name is required"}).to_string(),
            )
        }
    };
    let direction = arg_str(args, "direction").unwrap_or("both");
    let depth = args.get("depth").and_then(|v| v.as_i64()).unwrap_or(3);
    let limit = args
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(100)
        .min(5000);
    let fmt = arg_str(args, "format").unwrap_or("tree");

    // Find the function by QN exact match, then suffix.
    let node = store
        .find_node_by_qn(&project, func_name)
        .ok()
        .flatten()
        .or_else(|| {
            store
                .find_nodes_by_qn_suffix(&project, func_name)
                .ok()
                .and_then(|v| v.into_iter().next())
        });

    let node = match node {
        Some(n) => n,
        None => {
            return ToolResult::err(
                json!({
                    "error": "function not found",
                    "function_name": func_name,
                    "hint": "Use search_graph(name_pattern=\".*X.*\") to find the exact name, then pass it to trace_path."
                })
                .to_string(),
            )
        }
    };

    // Perform BFS inbound/outbound.
    let inbound = direction == "inbound" || direction == "both";
    let outbound = direction == "outbound" || direction == "both";

    let mut callers: Vec<(String, String, i64)> = Vec::new();
    let mut callees: Vec<(String, String, i64)> = Vec::new();

    if inbound {
        // Walk edges where node is the target (inbound = callers).
        bfs_collect(&store, node.id, "inbound", depth, limit, &mut callers);
    }
    if outbound {
        bfs_collect(&store, node.id, "outbound", depth, limit, &mut callees);
    }

    if fmt == "json" {
        // Build JSON output
        let mut m = serde_json::Map::new();
        m.insert("function".into(), json!(func_name));
        m.insert("direction".into(), json!(direction));
        if !callees.is_empty() {
            m.insert("callees_total".into(), json!(callees.len()));
            let callee_groups = bfs_to_groups(&callees);
            m.insert("callees".into(), callee_groups);
        }
        if !callers.is_empty() {
            m.insert("callers_total".into(), json!(callers.len()));
            let caller_groups = bfs_to_groups(&callers);
            m.insert("callers".into(), caller_groups);
        }
        ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
    } else {
        let mut t = crate::toon::Toon::new();
        t.scalar("function", func_name);
        t.scalar("direction", direction);
        if !callees.is_empty() {
            t.scalar("callees_total", &callees.len().to_string());
            bfs_to_toon(&mut t, "callees", &callees);
        }
        if !callers.is_empty() {
            t.scalar("callers_total", &callers.len().to_string());
            bfs_to_toon(&mut t, "callers", &callers);
        }
        ToolResult::ok(t.finish())
    }
}

fn bfs_collect(
    store: &Store,
    start_id: i64,
    direction: &str,
    max_depth: i64,
    max_results: i64,
    out: &mut Vec<(String, String, i64)>,
) {
    let mut visited = std::collections::HashSet::new();
    let mut queue: Vec<(i64, i64)> = vec![(start_id, 0)]; // (node_id, depth)
    visited.insert(start_id);

    while !queue.is_empty() {
        let (cur, depth) = queue.remove(0);
        if depth > 0 && out.len() >= max_results as usize {
            break;
        }
        let edges = if direction == "inbound" {
            store.find_edges_by_target(cur).unwrap_or_default()
        } else {
            store.find_edges_by_source(cur).unwrap_or_default()
        };
        for edge in &edges {
            if edge.edge_type != "CALLS" {
                continue;
            }
            let neighbor_id = if direction == "inbound" {
                edge.source_id
            } else {
                edge.target_id
            };
            if visited.contains(&neighbor_id) {
                continue;
            }
            visited.insert(neighbor_id);
            if let Ok(Some(node)) = store.find_node_by_id(neighbor_id) {
                out.push((node.name, node.qualified_name.clone(), depth + 1));
                if depth + 1 < max_depth {
                    queue.push((neighbor_id, depth + 1));
                }
            }
        }
    }
}

fn bfs_to_groups(items: &[(String, String, i64)]) -> Value {
    let mut groups: Vec<Value> = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let qn = &items[i].1;
        let prefix = qn.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
        let mut rows: Vec<Value> = Vec::new();
        while i < items.len() {
            let p = items[i].1.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
            if p != prefix {
                break;
            }
            let name = items[i].1.rsplit('.').next().unwrap_or(&items[i].0);
            rows.push(json!([name, items[i].2]));
            i += 1;
        }
        groups.push(json!({
            "qn_prefix": prefix,
            "rows": rows,
        }));
    }
    json!({
        "cols": ["name", "hop"],
        "groups": groups,
    })
}

fn bfs_to_toon(t: &mut crate::toon::Toon, key: &str, items: &[(String, String, i64)]) {
    if items.is_empty() {
        return;
    }
    t.table(key, &["name", "hop"], items.len());
    let mut i = 0;
    while i < items.len() {
        let qn = &items[i].1;
        let prefix = qn.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
        let file = String::new();
        t.group_header(prefix, &file);
        while i < items.len() {
            let p = items[i].1.rsplit_once('.').map(|(p, _)| p).unwrap_or("");
            if p != prefix {
                break;
            }
            let name = items[i].1.rsplit('.').next().unwrap_or(&items[i].0);
            t.row(&[&name, &items[i].2.to_string()]);
            i += 1;
        }
    }
}

fn tool_get_code_snippet(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let qn = match arg_str(args, "qualified_name") {
        Some(n) => n,
        None => {
            return ToolResult::err(
                json!({"error": "qualified_name is required"}).to_string(),
            )
        }
    };

    // Find by exact QN, then suffix.
    let node = store
        .find_node_by_qn(&project, qn)
        .ok()
        .flatten()
        .or_else(|| {
            store
                .find_nodes_by_qn_suffix(&project, qn)
                .ok()
                .and_then(|v| v.into_iter().next())
        });

    let node = match node {
        Some(n) => n,
        None => {
            // Suggest alternatives.
            let suggestions = store
                .find_nodes_by_name(&project, qn)
                .unwrap_or_default();
            if suggestions.is_empty() {
                return ToolResult::err(
                    json!({
                        "error": "symbol not found",
                        "hint": "Use search_graph(name_pattern=\".*X.*\") to find the symbol first."
                    })
                    .to_string(),
                );
            }
            // Return suggestions.
            let sugs: Vec<Value> = suggestions
                .iter()
                .map(|n| {
                    json!({
                        "qualified_name": n.qualified_name,
                        "name": n.name,
                        "label": n.label,
                        "file_path": n.file_path,
                    })
                })
                .collect();
            return ToolResult::ok(
                json!({
                    "status": "ambiguous",
                    "message": format!("{} matches for \"{}\"", suggestions.len(), qn),
                    "suggestions": sugs,
                })
                .to_string(),
            );
        }
    };

    // Read the source from the file (the node stores the RELATIVE file path
    // within the project; the root_path is in the project record).
    let root_path = store
        .get_project(&project)
        .ok()
        .flatten()
        .map(|p| p.root_path)
        .unwrap_or_default();

    let source = if !node.file_path.is_empty() && !root_path.is_empty() {
        let abs = Path::new(&root_path).join(&node.file_path);
        std::fs::read_to_string(&abs).ok()
    } else {
        None
    };

    let mut m = serde_json::Map::new();
    m.insert("name".into(), json!(node.name));
    m.insert("qualified_name".into(), json!(node.qualified_name));
    m.insert("label".into(), json!(node.label));
    m.insert("file_path".into(), json!(node.file_path));
    m.insert("start_line".into(), json!(node.start_line));
    m.insert("end_line".into(), json!(node.end_line));
    if let Some(src) = source {
        let clipped = src.lines().count() as i64 > (node.end_line - node.start_line + 1) * 2;
        let snippet: String = src
            .lines()
            .skip((node.start_line - 1).max(0) as usize)
            .take((node.end_line - node.start_line + 1).max(1) as usize)
            .collect::<Vec<_>>()
            .join("\n");
        if !snippet.is_empty() {
            m.insert("source".into(), json!(snippet));
        }
        if clipped {
            m.insert("source_clipped".into(), json!(true));
        }
    }
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_get_graph_schema(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let node_label_counts = [
        ("Project", store.count_nodes(&project).unwrap_or(0)),
        ("Function", store.find_nodes_by_label(&project, "Function").map(|v| v.len() as i64).unwrap_or(0)),
        ("Method", store.find_nodes_by_label(&project, "Method").map(|v| v.len() as i64).unwrap_or(0)),
        ("Class", store.find_nodes_by_label(&project, "Class").map(|v| v.len() as i64).unwrap_or(0)),
        ("File", store.find_nodes_by_label(&project, "File").map(|v| v.len() as i64).unwrap_or(0)),
        ("Folder", store.find_nodes_by_label(&project, "Folder").map(|v| v.len() as i64).unwrap_or(0)),
    ];
    // adr hint
    let mut m = serde_json::Map::new();
    m.insert(
        "node_labels".into(),
        Value::Array(
            node_label_counts
                .iter()
                .filter(|(_, c)| *c > 0)
                .map(|(l, c)| json!({"label": l, "count": c, "properties": []}))
                .collect(),
        ),
    );
    let edge_type_counts = [
        ("CALLS", store.count_edges_by_type(&project, "CALLS").unwrap_or(0)),
        ("IMPORTS", store.count_edges_by_type(&project, "IMPORTS").unwrap_or(0)),
        ("DEFINES", store.count_edges_by_type(&project, "DEFINES").unwrap_or(0)),
        ("DEFINES_METHOD", store.count_edges_by_type(&project, "DEFINES_METHOD").unwrap_or(0)),
        ("CONTAINS_FILE", store.count_edges_by_type(&project, "CONTAINS_FILE").unwrap_or(0)),
    ];
    m.insert(
        "edge_types".into(),
        Value::Array(
            edge_type_counts
                .iter()
                .filter(|(_, c)| *c > 0)
                .map(|(t, c)| json!({"type": t, "count": c, "properties": []}))
                .collect(),
        ),
    );
    m.insert("adr_present".into(), json!(false));
    m.insert(
        "adr_hint".into(),
        json!("No ADR found. Use manage_adr(mode='update') ..."),
    );
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_get_architecture(args: &Value) -> ToolResult {
    // Simplified: return overview counts + languages + entry_points.
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let total_nodes = store.count_nodes(&project).unwrap_or(0);
    let total_edges = store.count_edges(&project).unwrap_or(0);

    let mut m = serde_json::Map::new();
    m.insert("total_nodes".into(), json!(total_nodes));
    m.insert("total_edges".into(), json!(total_edges));
    m.insert(
        "languages".into(),
        json!({
            "cols": ["language", "files"],
            "rows": [["? (detected)", 0]]
        }),
    );
    m.insert(
        "entry_points".into(),
        json!({
            "cols": ["qn", "kind"],
            "rows": []
        }),
    );
    m.insert(
        "packages".into(),
        json!({
            "cols": ["name", "nodes", "fan_in", "fan_out"],
            "rows": []
        }),
    );
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_search_code(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let pattern = match arg_str(args, "pattern") {
        Some(p) => p,
        None => return ToolResult::err("pattern is required".to_string()),
    };
    let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10).min(100);
    let fmt = arg_str(args, "format").unwrap_or("tree");
    let file_filter = arg_str(args, "file_pattern");
    let is_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);

    // Get all Function/Method nodes whose file_path matches (if filter is given).
    let root_path = store
        .get_project(&project)
        .ok()
        .flatten()
        .map(|p| p.root_path)
        .unwrap_or_default();

    let mut nodes = store.find_nodes_by_label(&project, "Function").unwrap_or_default();
    nodes.extend(store.find_nodes_by_label(&project, "Method").unwrap_or_default());

    let mut results: Vec<Value> = Vec::new();
    for n in &nodes {
        if let Some(fp) = file_filter {
            if !n.file_path.contains(fp) {
                continue;
            }
        }
        if let Ok(src) = std::fs::read_to_string(Path::new(&root_path).join(&n.file_path)) {
            let search_text = if is_regex {
                if let Ok(re) = regex::Regex::new(pattern) {
                    re.is_match(&src)
                } else {
                    false
                }
            } else {
                src.contains(pattern)
            };
            if search_text {
                let in_deg = store.find_edges_by_target(n.id).map(|v| v.len() as i64).unwrap_or(0);
                let out_deg = store.find_edges_by_source(n.id).map(|v| v.len() as i64).unwrap_or(0);
                // Find match line
                let match_line = src.lines().position(|l| l.contains(pattern)).unwrap_or(0) + 1;
                results.push(json!({
                    "qn": n.qualified_name,
                    "label": n.label,
                    "file": n.file_path,
                    "lines": format!("{}-{}", n.start_line, n.end_line),
                    "matches": [match_line as i64],
                    "in": in_deg,
                    "out": out_deg,
                }));
                if results.len() >= limit as usize {
                    break;
                }
            }
        }
    }

    if fmt == "json" {
        let mut m = serde_json::Map::new();
        m.insert(
            "cols".into(),
            json!(["qn", "label", "file", "lines", "matches", "in", "out"]),
        );
        m.insert("rows".into(), Value::Array(results.clone()));
        m.insert("total_grep_matches".into(), json!(0));
        m.insert("total_results".into(), json!(results.len()));
        ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
    } else {
        let mut t = crate::toon::Toon::new();
        t.table("results", &["qn", "label", "file", "lines", "matches", "in", "out"], results.len());
        for r in &results {
            let m_str = r["matches"].as_array().and_then(|a| a.first()).map(|v| v.to_string()).unwrap_or_default();
            t.row(&[
                r["qn"].as_str().unwrap_or(""),
                r["label"].as_str().unwrap_or(""),
                r["file"].as_str().unwrap_or(""),
                r["lines"].as_str().unwrap_or(""),
                &m_str,
                &r["in"].as_i64().unwrap_or(0).to_string(),
                &r["out"].as_i64().unwrap_or(0).to_string(),
            ]);
        }
        t.scalar("total_grep_matches", "0");
        t.scalar("total_results", &results.len().to_string());
        ToolResult::ok(t.finish())
    }
}

fn tool_delete_project(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err("project is required".to_string()),
    };
    match Store::open(&project) {
        Ok(mut store) => {
            store.delete_nodes_by_project(&project).ok();
            store.delete_edges_by_project(&project).ok();
            store.delete_project(&project).ok();
            ToolResult::ok(json!({"project": project, "status": "deleted"}).to_string())
        }
        Err(e) => ToolResult::err(
            json!({"project": project, "status": "delete_failed", "error": e.to_string()})
                .to_string(),
        ),
    }
}

fn tool_index_status(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => {
            // No specific project — return status for all.
            let names = Store::list_project_names_in_cache().unwrap_or_default();
            return ToolResult::ok(json!({"status": "no_project", "available": names}).to_string());
        }
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let nodes = store.count_nodes(&project).unwrap_or(0);
    let edges = store.count_edges(&project).unwrap_or(0);
    let root_path = store
        .get_project(&project)
        .ok()
        .flatten()
        .map(|p| p.root_path)
        .unwrap_or_default();
    let coverage = store.coverage_get(&project).unwrap_or_default();
    let mut m = serde_json::Map::new();
    m.insert("project".into(), json!(project));
    m.insert("nodes".into(), json!(nodes));
    m.insert("edges".into(), json!(edges));
    m.insert("root_path".into(), json!(root_path));
    m.insert(
        "status".into(),
        if nodes > 0 {
            json!("ready")
        } else {
            json!("empty")
        },
    );
    // Coverage rows
    let parse_partial: Vec<Value> = coverage
        .iter()
        .filter(|c| c.kind == "parse_partial")
        .map(|c| json!({"path": c.rel_path, "error_ranges": c.detail}))
        .collect();
    let skipped: Vec<Value> = coverage
        .iter()
        .filter(|c| c.kind != "parse_partial")
        .map(|c| json!({"path": c.rel_path, "reason": c.detail, "phase": c.kind}))
        .collect();
    if !parse_partial.is_empty() {
        m.insert(
            "parse_partial".into(),
            json!({"files": parse_partial, "count": parse_partial.len(), "truncated": false}),
        );
    }
    if !skipped.is_empty() {
        m.insert(
            "skipped".into(),
            json!({"files": skipped, "count": skipped.len(), "truncated": false}),
        );
    }
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_check_index_coverage(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let store = match open_store(&project) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let coverage = store.coverage_get(&project).unwrap_or_default();
    let mut m = serde_json::Map::new();
    m.insert("project".into(), json!(project));
    m.insert("signal".into(), json!("best_effort"));
    m.insert("indexed_at".into(), json!(""));
    let path_entries: Vec<Value> = coverage
        .iter()
        .map(|c| {
            json!({
                "path": c.rel_path,
                "kind": c.kind,
                "detail": c.detail,
            })
        })
        .collect();
    m.insert("paths".into(), Value::Array(path_entries));
    m.insert(
        "caveat".into(),
        json!("Best-effort signal only. ..."),
    );
    ToolResult::ok(serde_json::to_string(&Value::Object(m)).unwrap_or_default())
}

fn tool_detect_changes(_args: &Value) -> ToolResult {
    ToolResult::err(
        json!({
            "error": "git diff failed",
            "hint": "detect_changes requires git on the indexed path with an active diff. Not yet implemented in Rust build."
        })
        .to_string(),
    )
}

fn tool_manage_adr(args: &Value) -> ToolResult {
    let project = match get_project(args) {
        Some(p) => p,
        None => return ToolResult::err(result::missing_project_error()),
    };
    let mode = arg_str(args, "mode").unwrap_or("get");
    match mode {
        "get" => {
            match Store::open(&project).and_then(|s| s.get_adr(&project)) {
                Ok(Some((content, updated_at))) => ToolResult::ok(
                    json!({"content": content, "updated_at": updated_at, "status": "ok"})
                        .to_string(),
                ),
                Ok(None) => ToolResult::ok(
                    json!({"content": "", "status": "no_adr", "adr_hint": "No ADR found. Use manage_adr(mode='update', content=...) to create one."})
                        .to_string(),
                ),
                Err(e) => ToolResult::err(
                    json!({"error": "cannot read ADR", "detail": e.to_string()}).to_string(),
                ),
            }
        }
        "update" | "store" => {
            let content = arg_str(args, "content").unwrap_or("");
            match Store::open(&project).and_then(|mut s| s.set_adr(&project, content)) {
                Ok(()) => ToolResult::ok(
                    json!({"status": "updated", "project": project}).to_string(),
                ),
                Err(e) => ToolResult::err(
                    json!({"error": "cannot write ADR", "detail": e.to_string()}).to_string(),
                ),
            }
        }
        "sections" => {
            // Best-effort: split the stored markdown on `## ` headings.
            match Store::open(&project).and_then(|s| s.get_adr(&project)) {
                Ok(Some((content, _))) => {
                    let sections: Vec<&str> = content
                        .lines()
                        .filter(|l| l.starts_with("## "))
                        .collect();
                    ToolResult::ok(json!({"sections": sections}).to_string())
                }
                _ => ToolResult::ok(json!({"sections": []}).to_string()),
            }
        }
        _ => ToolResult::err(json!({"error": "invalid mode"}).to_string()),
    }
}

fn tool_ingest_traces(args: &Value) -> ToolResult {
    let traces = args.get("traces").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    ToolResult::ok(
        json!({
            "status": "accepted",
            "traces_received": traces,
            "note": "Runtime edge creation from traces not yet implemented"
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbm_admin::Config;

    /// Fresh AdminDb on a temp sqlite file.
    fn test_admin(auth_required: bool, admin_api_key: Option<&str>) -> AdminDb {
        let dir = tempfile::tempdir().expect("tempdir");
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("t.db").to_string_lossy().replace('\\', "/")
        );
        AdminDb::connect(&Config {
            db_url: url,
            auth_required,
            admin_api_key: admin_api_key.map(str::to_string),
            self_register: true,
        })
        .expect("connect admin db")
    }

    #[test]
    fn tools_list_advertises_access_key_and_admin_tools() {
        let v = tools_list_result();
        let tools = v["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 15 + 26, "15 data + 26 admin tools");
        let search = tools
            .iter()
            .find(|t| t["name"] == "search_graph")
            .expect("search_graph present");
        assert_eq!(search["inputSchema"]["properties"]["access_key"]["type"], "string");
        assert!(tools.iter().any(|t| t["name"] == "admin_create_department"));
    }

    #[test]
    fn workspace_admin_tools_flow() {
        let admin = test_admin(true, None);
        let mgr = admin.create_user("mgr", "password123", "Mgr").unwrap();
        let member = admin.create_user("member", "password123", "Member").unwrap();
        let outsider = admin.create_user("outsider", "password123", "Out").unwrap();
        let (dept, _dept_key) = admin.create_department("研发部", "").unwrap();
        let (other_dept, _) = admin.create_department("测试部", "").unwrap();
        admin.set_user_department(mgr.id, Some(dept.id)).unwrap();
        admin.set_user_department(member.id, Some(dept.id)).unwrap();
        admin.set_user_department(outsider.id, Some(other_dept.id)).unwrap();

        // Managers: replace set + list.
        let r = dispatch_with_admin(
            &admin,
            "admin_department_set_managers",
            &json!({"department_id": dept.id, "user_ids": [mgr.id]}),
        );
        assert!(!r.is_error, "{}", r.text);
        let r = dispatch_with_admin(
            &admin,
            "admin_department_list_managers",
            &json!({"department_id": dept.id}),
        );
        assert!(r.text.contains("mgr"), "{}", r.text);

        // Create a workspace under the department.
        let r = dispatch_with_admin(
            &admin,
            "admin_create_workspace",
            &json!({"department_id": dept.id, "name": "平台组", "created_by": mgr.id}),
        );
        assert!(!r.is_error, "{}", r.text);
        let ws_id = r.structured_content["workspace"]["id"].as_i64().unwrap();

        // Members: same-department ok; cross-department rejected server-side.
        let r = dispatch_with_admin(
            &admin,
            "admin_workspace_members_add",
            &json!({"workspace_id": ws_id, "user_ids": [member.id]}),
        );
        assert!(!r.is_error, "{}", r.text);
        let r = dispatch_with_admin(
            &admin,
            "admin_workspace_members_add",
            &json!({"workspace_id": ws_id, "user_ids": [outsider.id]}),
        );
        assert!(r.is_error, "cross-department invite must be rejected");

        // List + remove.
        let r = dispatch_with_admin(&admin, "admin_list_workspaces", &json!({}));
        assert!(r.text.contains("平台组"), "{}", r.text);
        let r = dispatch_with_admin(
            &admin,
            "admin_workspace_members_remove",
            &json!({"workspace_id": ws_id, "user_id": member.id}),
        );
        assert!(!r.is_error, "{}", r.text);
    }

    #[test]
    fn missing_key_is_rejected_when_auth_required() {
        let admin = test_admin(true, None);
        let r = dispatch_with_admin(
            &admin,
            "search_graph",
            &json!({"project": "proj-x", "query": "login"}),
        );
        assert!(r.is_error);
        assert!(r.text.contains("unauthorized"), "{}", r.text);
    }

    #[test]
    fn valid_key_passes_auth_then_fails_on_unindexed_project() {
        let admin = test_admin(true, None);
        let (dept, key) = admin.create_department("A", "").unwrap();
        admin.register_repository(dept.id, "proj-x", "/repo/x").unwrap();

        let r = dispatch_with_admin(
            &admin,
            "search_graph",
            &json!({"project": "proj-x", "query": "login", "access_key": key}),
        );
        // Auth passes; the project is simply not indexed in the cache dir.
        assert!(!r.text.contains("unauthorized"), "{}", r.text);
        assert!(r.text.contains("project not found"), "{}", r.text);
    }

    #[test]
    fn cross_department_project_is_denied() {
        let admin = test_admin(true, None);
        let (dept_a, _key_a) = admin.create_department("A", "").unwrap();
        let (_dept_b, key_b) = admin.create_department("B", "").unwrap();
        admin.register_repository(dept_a.id, "proj-x", "/repo/x").unwrap();

        let r = dispatch_with_admin(
            &admin,
            "search_graph",
            &json!({"project": "proj-x", "query": "login", "access_key": key_b}),
        );
        assert!(r.is_error);
        assert!(r.text.contains("not accessible with the presented access_key"), "{}", r.text);
    }

    #[test]
    fn index_repository_is_open_without_credentials() {
        // access_key gates READING a graph, not creating one: under enforced
        // auth, index_repository without any credentials runs (and fails on
        // the bad path — but NOT with an auth error).
        let admin = test_admin(true, None);
        let r = dispatch_with_admin(
            &admin,
            "index_repository",
            &json!({"repo_path": "C:/nonexistent/repo"}),
        );
        assert!(!r.text.contains("unauthorized"), "{}", r.text);
        // A read tool without credentials is still rejected.
        let read = dispatch_with_admin(
            &admin,
            "search_graph",
            &json!({"project": "p", "query": "x"}),
        );
        assert!(read.is_error && read.text.contains("unauthorized"), "{}", read.text);
    }

    #[test]
    fn open_mode_allows_calls_without_key() {
        let admin = test_admin(false, None);
        let r = dispatch_with_admin(
            &admin,
            "search_graph",
            &json!({"project": "proj-x", "query": "login"}),
        );
        // Open mode: no auth error; fails later on the unindexed project.
        assert!(!r.text.contains("unauthorized"), "{}", r.text);
    }

    #[test]
    fn admin_tools_require_key_when_configured() {
        let admin = test_admin(true, Some("adm1n"));
        let denied = dispatch_with_admin(
            &admin,
            "admin_create_department",
            &json!({"name": "X"}),
        );
        assert!(denied.is_error && denied.text.contains("admin key required"), "{}", denied.text);

        let ok = dispatch_with_admin(
            &admin,
            "admin_create_department",
            &json!({"name": "X", "admin_key": "adm1n"}),
        );
        assert!(!ok.is_error, "{}", ok.text);
        assert!(ok.structured_content.get("access_key").is_some());
        // The returned plaintext key authenticates as a tenant.
        let key = ok.structured_content["access_key"].as_str().unwrap();
        assert!(admin.authenticate(key).is_ok());
    }

    #[test]
    fn admin_bind_project_then_tenant_sees_it() {
        let admin = test_admin(true, None);
        let (dept, key) = admin.create_department("A", "").unwrap();
        let r = dispatch_with_admin(
            &admin,
            "admin_bind_project",
            &json!({"project": "proj-y", "department_id": dept.id}),
        );
        assert!(!r.is_error, "{}", r.text);
        let tenant = admin.authenticate(&key).unwrap();
        assert!(admin.can_access_project("proj-y", &tenant).unwrap());
    }
}
