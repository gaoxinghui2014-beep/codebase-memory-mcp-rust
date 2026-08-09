//! MCP tool definitions: name, title, description, inputSchema, and
//! annotations. The 15 data tools are copied VERBATIM from `src/mcp/mcp.c`'s
//! `TOOLS[]` array so `tools/list` stays byte-identical to the C build (modulo
//! the injected `access_key` property — see [`inject_access_key`]).
//!
//! Department enforcement adds:
//!   - an `access_key` property injected into every data tool's inputSchema at
//!     `tools/list` time (the static schemas stay untouched);
//!   - 6 admin tools ([`ADMIN_TOOLS`]) for department/key/project management.

/// One tool definition.
pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub input_schema: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub idempotent: bool,
    pub open_world: bool,
}

/// The standard output schema advertised for every tool (object, additional
/// properties true). Mirrors MCP_TOOL_OUTPUT_SCHEMA in mcp.c.
pub const OUTPUT_SCHEMA: &str = r#"{"type":"object","additionalProperties":true}"#;

/// The `access_key` property injected into every data tool's inputSchema.
/// Present so schema-driven clients (agents) know to pass the department key.
pub const ACCESS_KEY_PROP: &str = r#"{"type":"string","description":"Department access key (cbm_...). Required when CBM_AUTH_REQUIRED=true. Issued via admin_create_department / the graph-ui Access tab."}"#;

/// The `user_token` property injected into every data tool's inputSchema —
/// an optional login session (Bearer token) that personal-key holders present
/// so their identity can be resolved for grants.
pub const USER_TOKEN_PROP: &str = r#"{"type":"string","description":"Optional login session token (Bearer). Present when using a personal access_key shared with you — lets the server resolve your identity/roles for grant checks."}"#;

/// Inject the `access_key` + `user_token` properties into a tool's inputSchema
/// JSON (if not already present). Deterministic output; used by `tools/list`.
pub fn inject_access_key(input_schema: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(input_schema) {
        Ok(mut v) => {
            if let Some(obj) = v.as_object_mut() {
                let props = obj
                    .entry("properties")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(p) = props.as_object_mut() {
                    p.entry("access_key")
                        .or_insert_with(|| serde_json::from_str(ACCESS_KEY_PROP).unwrap());
                    p.entry("user_token")
                        .or_insert_with(|| serde_json::from_str(USER_TOKEN_PROP).unwrap());
                }
            }
            v.to_string()
        }
        Err(_) => input_schema.to_string(),
    }
}

/// Admin tools: department / access-key / project-binding management.
///
/// These are **not** tenant-scoped — they manage tenants. The `admin_key`
/// argument is checked against `CBM_ADMIN_API_KEY` when that env var is set
/// (stdio/CLI callers are trusted when it is unset; the HTTP layer refuses
/// admin operations without `x-admin-key` regardless).
pub const ADMIN_TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "admin_create_department",
        title: "Create department",
        description: "Create a department and issue its first access key. The plaintext key is returned exactly once — store it now (only its SHA-256 hash is persisted).",
        input_schema: r#"{"type":"object","properties":{"name":{"type":"string","description":"Department name (unique)"},"description":{"type":"string","default":""},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["name"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_departments",
        title: "List departments",
        description: "List all departments with access-key counts.",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_keys",
        title: "List department keys",
        description: "List access keys of a department (prefixes only, never the hash).",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id"]}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_reset_key",
        title: "Reset department key",
        description: "Revoke an access key and issue a new one for the same department. The new plaintext key is returned exactly once.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"key_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id","key_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_revoke_key",
        title: "Revoke department key",
        description: "Revoke an access key immediately (no replacement).",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"key_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id","key_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_bind_project",
        title: "Bind project to department",
        description: "Bind a knowledge-graph project to a department. Bound projects are only visible to that department's access keys.",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string","description":"Project name (from list_projects)"},"department_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["project","department_id"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_projects",
        title: "List project bindings",
        description: "List all project→department bindings (admin view).",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_create_user",
        title: "Create user",
        description: "Create a login account (username unique, password ≥ 8 chars).",
        input_schema: r#"{"type":"object","properties":{"username":{"type":"string"},"password":{"type":"string"},"display_name":{"type":"string","default":""},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["username","password"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_users",
        title: "List users",
        description: "List all login accounts (admin view).",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_delete_user",
        title: "Delete user",
        description: "Delete a login account (and its sessions).",
        input_schema: r#"{"type":"object","properties":{"user_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["user_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_create_role",
        title: "Create role",
        description: "Create a named role (authorization target for key grants).",
        input_schema: r#"{"type":"object","properties":{"name":{"type":"string"},"description":{"type":"string","default":""},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["name"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_roles",
        title: "List roles",
        description: "List all roles (admin view).",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_delete_role",
        title: "Delete role",
        description: "Delete a role (removes its user assignments).",
        input_schema: r#"{"type":"object","properties":{"role_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["role_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_set_user_roles",
        title: "Set user roles",
        description: "Replace a user's role assignments.",
        input_schema: r#"{"type":"object","properties":{"user_id":{"type":"integer"},"role_ids":{"type":"array","items":{"type":"integer"}},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["user_id","role_ids"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_create_workspace",
        title: "Create workspace",
        description: "Create a department-scoped workspace (members must belong to the same department). The creator should be a department manager.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"name":{"type":"string"},"description":{"type":"string","default":""},"created_by":{"type":"integer","description":"User id of the creating manager"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id","name","created_by"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_workspaces",
        title: "List workspaces",
        description: "List workspaces — all (default) or one department's.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer","description":"Optional — restrict to one department"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_workspace_members_add",
        title: "Add workspace members",
        description: "Invite users into a workspace. Every user must belong to the workspace's department (enforced server-side).",
        input_schema: r#"{"type":"object","properties":{"workspace_id":{"type":"integer"},"user_ids":{"type":"array","items":{"type":"integer"}},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["workspace_id","user_ids"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_workspace_members_remove",
        title: "Remove workspace member",
        description: "Remove a user from a workspace.",
        input_schema: r#"{"type":"object","properties":{"workspace_id":{"type":"integer"},"user_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["workspace_id","user_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_department_set_managers",
        title: "Set department managers",
        description: "Replace a department's manager set (部门主管). All user ids must exist.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"user_ids":{"type":"array","items":{"type":"integer"}},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id","user_ids"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_department_list_managers",
        title: "List department managers",
        description: "List the managers (部门主管) of a department.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["department_id"]}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_create_invitation",
        title: "Create invitation code",
        description: "Create a single-use registration code (V1.2). Invitees register as active immediately (optionally into the given department); without a code they land as pending until approved. The code is returned as plaintext — share it with the invitee.",
        input_schema: r#"{"type":"object","properties":{"department_id":{"type":"integer","description":"Optional department the invited user joins"},"expires_in_days":{"type":"integer","description":"Optional code lifetime in days"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_invitations",
        title: "List invitation codes",
        description: "List all registration codes with their state (unused/used/expired).",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_set_user_status",
        title: "Set user status",
        description: "Set an account's status: active | pending | disabled | rejected. Disabling/rejecting revokes all of the user's sessions immediately.",
        input_schema: r#"{"type":"object","properties":{"user_id":{"type":"integer"},"status":{"type":"string","enum":["active","pending","disabled","rejected"]},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["user_id","status"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_create_app",
        title: "Register app client",
        description: "Register an external application and issue its `cbm_app_` API key (V1.4). The plaintext key is returned exactly once. Scopes: graph:read | graph:search | graph:query. owner_user_id scopes the app to that user's personal graphs; department_id scopes it to that department's graphs.",
        input_schema: r#"{"type":"object","properties":{"name":{"type":"string"},"scopes":{"type":"array","items":{"type":"string","enum":["graph:read","graph:search","graph:query"]}},"owner_user_id":{"type":"integer"},"department_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["name","scopes"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "admin_list_apps",
        title: "List app clients",
        description: "List registered applications (key hashes omitted).",
        input_schema: r#"{"type":"object","properties":{"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "admin_revoke_app",
        title: "Revoke app client",
        description: "Revoke an application's API key immediately (no replacement).",
        input_schema: r#"{"type":"object","properties":{"app_id":{"type":"integer"},"admin_key":{"type":"string","description":"Admin key (CBM_ADMIN_API_KEY) when configured"}},"required":["app_id"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
];

pub const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "index_repository",
        title: "Index repository",
        description: "Index a repository into the knowledge graph. Special mode 'cross-repo-intelligence': skip extraction, only match Routes/Channels across projects to create CROSS_HTTP_CALLS/CROSS_ASYNC_CALLS/CROSS_CHANNEL edges. Requires target_projects param. Ensure target projects have fresh indexes first. COVERAGE: the response reports files that were NOT fully indexed — 'skipped' (not indexed at all: oversized/read/parse failures) and 'parse_partial' (indexed, but constructs inside the listed line ranges could not be parsed and MAY be missing from the graph). The embedded lists carry counts plus a FEW EXAMPLES only; the complete lists are in the per-run 'logfile' (path in the response) and queryable any time via index_status or structurally via query_graph(graph=\"missed\"). Both signals are best-effort: absence of a flag is NOT a completeness guarantee; prefer grep inside flagged ranges. Separately, 'excluded' + 'not_indexed_files' list what was deliberately NOT indexed (gitignore/.cbmignore/skip-lists) — by design, not failures.",
        input_schema: r#"{"type":"object","properties":{"repo_path":{"type":"string","description":"Path to the repository"},"mode":{"type":"string","enum":["full","moderate","fast","cross-repo-intelligence"],"default":"full","description":"All modes run type-aware LSP call/usage resolution (per-file + cross-file). full: all files + similarity/semantic edges. moderate: filtered files + similarity/semantic. fast: filtered files, no similarity/semantic. cross-repo-intelligence: match Routes/Channels across projects."},"target_projects":{"type":"array","items":{"type":"string"},"description":"Projects to search for cross-repo links (cross-repo-intelligence mode). Use [\"*\"] for all indexed projects. Run list_projects to see available projects."},"name":{"type":"string","description":"Override the derived project name. Non-ASCII bytes are encoded and unsafe path characters are normalized."},"persistence":{"type":"boolean","default":false,"description":"Write compressed artifact to .codebase-memory/graph.db.zst for team sharing. Teammates can bootstrap from the artifact instead of full re-indexing."}},"required":["repo_path"]}"#,
        read_only: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "search_graph",
        title: "Search graph",
        description: "Search the code knowledge graph for functions, classes, routes, and variables. Use INSTEAD OF grep/glob when finding code definitions, implementations, or relationships. Three search modes: (1) query='update settings' for BM25 ranked full-text search with camelCase splitting and structural label boosting — recommended for natural-language discovery; (2) name_pattern='.*regex.*' for exact pattern matching; (3) semantic_query=[...] for vector cosine search that bridges vocabulary (finds 'publish' when you search 'send'). The three modes are independent and can be combined in a single call. RESPONSE: prefix-grouped tree rows by default — a shared (qn-prefix, file) group header printed once, then `name label lines in out` per row (full qn = group prefix + dot + name). in/out = TOTAL degree across ALL edge types (DEFINES, USAGE, CALLS, ...), NOT caller/callee counts — use trace_path for callers. Add per-node property columns via fields (e.g. [\"complexity\",\"signature\",\"docstring\"]); format=\"json\" returns the SAME tree model as structured JSON. PAGINATION: results are capped at limit (default 50). The response always includes 'total' (full match count before limit) and 'has_more' (true when total > offset+returned). Detect truncation with has_more, then page by re-calling with offset=offset+limit until has_more is false. Narrow first via label/file_pattern/min_degree before paginating large result sets.",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"query":{"type":"string","description":"Natural-language or keyword full-text search using BM25 ranking. Tokens are split on whitespace; camelCase identifiers are indexed as individual words (updateCloudClient → update, cloud, client). Results are ranked with structural boosting: Functions/Methods +10, Routes +8, Classes/Interfaces +5. Noise labels (File/Folder/Module/Variable) are filtered out. When provided, name_pattern is ignored."},"label":{"type":"string"},"name_pattern":{"type":"string"},"qn_pattern":{"type":"string"},"file_pattern":{"type":"string"},"relationship":{"type":"string"},"min_degree":{"type":"integer"},"max_degree":{"type":"integer"},"exclude_entry_points":{"type":"boolean"},"include_connected":{"type":"boolean"},"semantic_query":{"type":"array","items":{"type":"string"},"description":"MUST be an ARRAY of keyword strings (e.g. [\"send\",\"pubsub\",\"publish\"]) — NOT a single string. Each keyword is scored independently via per-keyword min-cosine; results reflect functions that score well on ALL keywords. Requires moderate/full index mode. Results appear in the 'semantic_results' field (separate from 'results')."},"limit":{"type":"integer","description":"Max results per call. Default 50. Response carries 'total' (full match count) and 'has_more' (true if truncated) so callers can detect the limit and paginate."},"offset":{"type":"integer","default":0,"description":"Skip the first N matching nodes. Combine with 'limit' to page: increment offset by limit and re-call while has_more is true."},"format":{"type":"string","enum":["tree","json"],"default":"tree","description":"Response encoding. tree (default): prefix-grouped text rows. json: the SAME tree model as structured JSON (groups + column-ordered row arrays)."},"fields":{"type":"array","items":{"type":"string"},"description":"Extra per-node property columns, e.g. complexity, cognitive, signature, docstring, return_type, is_test, lines(int). Core row columns (qn/label/file/lines/in/out) are always present — do not request them here. Missing values emit as empty cells."},"detail":{"type":"string","enum":["ids","default"],"default":"default","description":"ids: bare qualified-name enumeration (one column) — cheapest form for wide sweeps where per-row metadata is noise. default: full rows."}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "query_graph",
        title: "Query graph",
        description: "Execute a Cypher query against the knowledge graph for complex multi-hop patterns, aggregations, and cross-service analysis. The response includes 'total' (returned row count). There is a hard 100k row ceiling — for broad queries add LIMIT in the Cypher itself or use search_graph + offset/limit pagination instead. COMPLEXITY / BOTTLENECKS: every Function and Method node carries queryable complexity properties — cyclomatic (complexity), cognitive, loop_count, loop_depth (max nested-loop depth, a polynomial-degree proxy), plus interprocedural transitive_loop_depth (worst-case nested-loop degree propagated along CALLS edges) and a recursive flag. Additional hot-path signals: linear_scan_in_loop (count of find/contains/indexOf-style scans inside a loop — the hidden O(n^2) that loop_depth misses), alloc_in_loop (allocations/appends inside a loop), recursion_in_loop (a self-call inside a loop), unguarded_recursion (recursion with no conditionally-guarded base case), param_count and max_access_depth (structure smells). Find all hot-path candidates in one query, e.g. MATCH (f:Function) WHERE f.transitive_loop_depth >= 3 OR f.linear_scan_in_loop >= 1 RETURN f.qualified_name, f.transitive_loop_depth, f.linear_scan_in_loop ORDER BY f.transitive_loop_depth DESC. MISSED GRAPH: pass graph=\"missed\" to query the best-effort miss graph instead — the file structure of ONLY the files the indexer could NOT fully index (Project → Folder → File nodes with CONTAINS_FOLDER/CONTAINS_FILE edges; each File carries kind (\"parse_partial\" = indexed but constructs in the flagged line ranges MAY be missing; or a skip phase) and detail (the line ranges / reason)). Example: MATCH (f:File) WHERE f.kind = \"parse_partial\" RETURN f.file_path, f.detail. Absence from this graph is NOT a completeness guarantee.",
        input_schema: r#"{"type":"object","properties":{"query":{"type":"string","description":"Cypher query"},"project":{"type":"string"},"graph":{"type":"string","enum":["code","missed"],"default":"code","description":"Which graph to query: the code knowledge graph (default) or the missed graph (only files not fully indexed, laid out as their file structure)."},"max_rows":{"type":"integer","description":"Optional row limit. Default: unlimited up to a 100k row ceiling. No offset support — use search_graph for paginated browsing."}},"required":["query","project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "trace_path",
        title: "Trace path",
        description: "Trace paths through the code graph. Modes: calls (callers/callees), data_flow (value propagation with args at each hop), cross_service (through HTTP/async Route nodes). Use INSTEAD OF grep for callers, dependencies, impact analysis, or data flow tracing. RESPONSE: prefix-grouped tree rows — callees/callers grouped under their shared qn-prefix, `name hop` per row (full qn = group prefix + dot + name); exact callees_total/callers_total on every page = ALL nodes reachable within depth (transitive, not just direct; test files excluded unless include_tests). risk/args flags use a flat table. `truncated: true` + `next` = more rows — pass next back as cursor. format=\"json\" returns the SAME tree model as structured JSON.",
        input_schema: r#"{"type":"object","properties":{"function_name":{"type":"string"},"project":{"type":"string"},"direction":{"type":"string","enum":["inbound","outbound","both"],"default":"both"},"depth":{"type":"integer","default":3},"limit":{"type":"integer","default":100,"minimum":1,"maximum":5000,"description":"Rows per page. callees_total/callers_total always carry the exact full counts; when a page is truncated the response carries next — see cursor."},"cursor":{"type":"string","description":"Resume token from a previous response's 'next' field. Pass it back with ALL other arguments identical to get the following page with no duplicates. Cursors outlive nothing: after a reindex you get a stale_cursor error — just re-run the original query."},"mode":{"type":"string","enum":["calls","data_flow","cross_service"],"default":"calls","description":"calls: follow CALLS edges. data_flow: follow CALLS+DATA_FLOWS with arg expressions. cross_service: follow HTTP_CALLS+ASYNC_CALLS+DATA_FLOWS through Routes, plus CROSS_* cross-repo edges (CROSS_HTTP_CALLS/ASYNC_CALLS/CHANNEL/GRPC_CALLS/GRAPHQL_CALLS/TRPC_CALLS) to hop into other services."},"parameter_name":{"type":"string","description":"For data_flow mode: scope trace to a specific parameter name"},"edge_types":{"type":"array","items":{"type":"string"}},"risk_labels":{"type":"boolean","default":false,"description":"Add risk classification (CRITICAL/HIGH/MEDIUM/LOW) based on hop distance"},"include_tests":{"type":"boolean","default":false,"description":"Include test files in results. When false (default), test files are filtered out. When true, test nodes are included with a test column/marker."},"format":{"type":"string","enum":["tree","json"],"default":"tree","description":"Response encoding. tree (default): prefix-grouped text rows. json: the SAME tree model as structured JSON (groups + column-ordered row arrays)."}},"required":["function_name","project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "get_code_snippet",
        title: "Get code snippet",
        description: "Read source code for a function/class/symbol. IMPORTANT: First call search_graph to find the exact qualified_name, then pass it here. This is a read tool, not a search tool. Accepts full qualified_name (exact match) or short function name (returns suggestions if ambiguous). If the response carries a 'coverage_note', the file was only partially indexed — constructs in the noted line ranges may be missing from the graph (best-effort signal); prefer grep there and treat the returned source as ground truth.",
        input_schema: r#"{"type":"object","properties":{"qualified_name":{"type":"string","description":"Full qualified_name from search_graph, or short function name"},"project":{"type":"string"},"include_neighbors":{"type":"boolean","default":false}},"required":["qualified_name","project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "get_graph_schema",
        title: "Get graph schema",
        description: "Get the schema of the knowledge graph (node labels, edge types)",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "get_architecture",
        title: "Get architecture",
        description: "Get high-level architecture overview. DEFAULT (no aspects) is a compact summary — overview counts, languages, packages, entry_points; request more via aspects:[...] (structure, dependencies, routes, hotspots, boundaries, layers, clusters, file_tree) or [\"all\"]. 'clusters' runs Leiden community detection over the call/import graph, surfacing the de-facto modules (label, member count, cohesion score, representative top_nodes, binding packages/edge_types) — the real architectural seams, which often cut across the folder layout. Optional path scopes analysis to nodes under that directory prefix (file_path).",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"path":{"type":"string","description":"Optional directory prefix to scope architecture (e.g. apps/hoa)"},"aspects":{"type":"array","items":{"type":"string","enum":["all","overview","structure","dependencies","routes","languages","packages","entry_points","hotspots","boundaries","layers","file_tree","clusters","cycles"]},"description":"Aspects to include. 'all' = everything; 'overview' = compact summary (all except file_tree); omit = all. 'cycles' is opt-in ONLY (never via all/overview): it scans the whole call graph for circular CALLS dependencies (SCCs of size > 1)."}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "search_code",
        title: "Search code",
        description: "Graph-augmented code search. Finds text patterns via grep, then enriches results with the knowledge graph: deduplicates matches into containing functions, ranks by structural importance (definitions first, popular functions next, tests last). Modes: compact (default, signatures only — token efficient), full (source capped at a 60-line window around the first match per hit; source_truncated marks the cut — use get_code_snippet for the complete symbol), files (just file paths). Use path_filter regex to scope results. TRUNCATION: enriched results are capped at limit (default 10). Response carries 'total_grep_matches' (raw grep hit count) and 'total_results' (deduplicated function count) — compare to limit to detect truncation. There is no offset parameter; to see more, raise limit or narrow the query with file_pattern / path_filter.",
        input_schema: r#"{"type":"object","properties":{"pattern":{"type":"string"},"project":{"type":"string"},"file_pattern":{"type":"string","description":"Glob for grep --include (e.g. *.go)"},"path_filter":{"type":"string","description":"Regex filter on result file paths (e.g. ^src/ or \\.(go|ts)$)"},"mode":{"type":"string","enum":["compact","full","files"],"default":"compact","description":"compact: signatures+metadata (default). full: with source. files: just file list."},"context":{"type":"integer","description":"Lines of context around each match (like grep -C). Only used in compact mode."},"regex":{"type":"boolean","default":false},"limit":{"type":"integer","description":"Max enriched results per call. Default 10. Response includes 'total_grep_matches' and 'total_results' so callers can detect truncation. No offset parameter — raise limit or narrow with file_pattern / path_filter to see more.","default":10}},"required":["pattern","project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "list_projects",
        title: "List projects",
        description: "List all indexed projects",
        input_schema: r#"{"type":"object","properties":{}}"#,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "delete_project",
        title: "Delete project",
        description: "Delete a project from the index",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "index_status",
        title: "Index status",
        description: "Get the indexing status of a project: node/edge counts, root path, git context, and the indexing-COVERAGE report — which files the indexer could NOT fully cover (best-effort signal): 'parse_partial' files WERE indexed but contain line ranges tree-sitter could not parse — constructs there MAY be missing from the graph (some are still recovered); 'skipped' files were not indexed at all (oversized/read/parse failure). Use this before trusting graph completeness on a file: if a file is listed, ALSO grep it (especially the flagged ranges). IMPORTANT: absence from these lists is NOT a completeness guarantee — the signal only marks what the indexer can detect. For structural queries over the misses use query_graph(graph=\"missed\"). The report also carries 'not_indexed' — files/dirs excluded BY DESIGN (gitignore/.cbmignore/skip-lists): deliberate and deterministic, not failures; change the ignore rules and re-index to include them.",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"verbose":{"type":"boolean","default":false,"description":"Include the git context block (worktree/shadow path variants). Only needed when debugging where an index lives — omitted by default to keep the status lean."}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "check_index_coverage",
        title: "Check index coverage",
        description: "Check authoritative indexing-coverage metadata for exact repository-relative paths and bounded path scopes. Use this after graph discovery for every cited or operated-on file; use scopes before negative/exhaustive claims because fully skipped files cannot appear in normal graph results. Returns coverage status separately from filesystem metadata freshness, plus structured parse-error ranges and direct-source fallback actions. The signal is best-effort: indexed_no_recorded_gap is not a completeness guarantee.",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"paths":{"type":"array","items":{"type":"string"},"maxItems":128,"description":"Repository-relative files to check exactly."},"scopes":{"type":"array","items":{"type":"string"},"maxItems":32,"description":"Repository-relative path prefixes; use . for the project root."},"scope_limit":{"type":"integer","default":200,"minimum":1,"maximum":1000},"scope_offset":{"type":"integer","default":0,"minimum":0}},"required":["project"],"anyOf":[{"required":["paths"]},{"required":["scopes"]}]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "detect_changes",
        title: "Detect changes",
        description: "Map a git diff to its BLAST RADIUS. Resolves changed files to the symbols they define, then runs ONE multi-source graph traversal to the transitive impact set. RESPONSE: base + merge_base SHA, changed_files list, then impacted = prefix-grouped tree rows (name label hop; full qn = group prefix + dot + name) + an impacted_modules rollup; impacted_total + truncated are exact. Seeds (the changed symbols) are excluded from impacted; a changed file reached from another changed file is not counted as extra impact. format=\"json\" returns the same model as structured JSON.",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"scope":{"type":"string","enum":["files","impact"],"description":"files: changed files only (no traversal). impact (default): files + the transitive impact set."},"direction":{"type":"string","enum":["inbound","outbound","both"],"default":"inbound","description":"inbound (default) = the blast radius: transitive CALLERS of the changed symbols. outbound = what the changed code depends on. both = union."},"depth":{"type":"integer","default":2,"description":"Max traversal hops from the changed symbols."},"limit":{"type":"integer","default":200,"maximum":5000,"description":"Per-symbol impacted rows shown (nearest hops first). impacted_total is always exact and the impacted_modules rollup always complete regardless."},"base_branch":{"type":"string","default":"main"},"since":{"type":"string","description":"Git ref or tag to compare from (e.g. HEAD~5, v0.5.0). Diffs <ref>...HEAD."},"format":{"type":"string","enum":["tree","json"],"default":"tree"}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: true,
        open_world: false,
    },
    ToolDef {
        name: "manage_adr",
        title: "Manage ADR",
        description: "Create or update Architecture Decision Records",
        input_schema: r#"{"type":"object","properties":{"project":{"type":"string"},"mode":{"type":"string","enum":["get","update","sections"]},"content":{"type":"string"},"sections":{"type":"array","items":{"type":"string"}}},"required":["project"]}"#,
        read_only: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    },
    ToolDef {
        name: "ingest_traces",
        title: "Ingest traces",
        description: "Ingest runtime traces to enhance the knowledge graph",
        input_schema: r#"{"type":"object","properties":{"traces":{"type":"array","items":{"type":"object","properties":{"caller":{"type":"string"},"callee":{"type":"string"},"count":{"type":"integer"}},"additionalProperties":false}},"project":{"type":"string"}},"required":["traces","project"]}"#,
        read_only: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    },
];

/// Number of data tools (must be 15 for the C build's tool_count).
pub const TOOL_COUNT: usize = TOOLS.len();

/// All advertised tools: data tools + admin tools.
pub fn all_tools() -> impl Iterator<Item = &'static ToolDef> {
    TOOLS.iter().chain(ADMIN_TOOLS.iter())
}

/// Look up a tool by name (data or admin).
pub fn find(name: &str) -> Option<&'static ToolDef> {
    all_tools().find(|t| t.name == name)
}

/// Whether the tool is an admin tool (tenant management, not tenant-scoped).
pub fn is_admin_tool(name: &str) -> bool {
    ADMIN_TOOLS.iter().any(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_fifteen_tools() {
        assert_eq!(TOOL_COUNT, 15, "MCP advertises exactly 15 data tools");
    }

    #[test]
    fn has_twenty_six_admin_tools() {
        assert_eq!(ADMIN_TOOLS.len(), 26);
        for expected in [
            "admin_create_department",
            "admin_list_departments",
            "admin_list_keys",
            "admin_reset_key",
            "admin_revoke_key",
            "admin_bind_project",
            "admin_list_projects",
            "admin_create_workspace",
            "admin_list_workspaces",
            "admin_workspace_members_add",
            "admin_workspace_members_remove",
            "admin_department_set_managers",
            "admin_department_list_managers",
            "admin_create_invitation",
            "admin_list_invitations",
            "admin_set_user_status",
            "admin_create_app",
            "admin_list_apps",
            "admin_revoke_app",
        ] {
            assert!(is_admin_tool(expected), "missing admin tool {}", expected);
        }
        assert!(!is_admin_tool("search_graph"));
    }

    #[test]
    fn all_schemas_parse_as_json() {
        for t in all_tools() {
            let parsed: serde_json::Value = serde_json::from_str(t.input_schema).unwrap_or_else(
                |e| panic!("tool {} inputSchema is not valid JSON: {}", t.name, e),
            );
            assert_eq!(parsed["type"], "object", "tool {} schema type", t.name);
        }
    }

    #[test]
    fn access_key_is_injected_into_schemas() {
        let with_key = inject_access_key(TOOLS[1].input_schema); // search_graph
        let v: serde_json::Value = serde_json::from_str(&with_key).unwrap();
        assert_eq!(v["properties"]["access_key"]["type"], "string");
        // Idempotent.
        assert_eq!(inject_access_key(&with_key), with_key);
    }

    #[test]
    fn expected_tool_names() {
        let names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        for expected in [
            "index_repository",
            "search_graph",
            "query_graph",
            "trace_path",
            "get_code_snippet",
            "get_graph_schema",
            "get_architecture",
            "search_code",
            "list_projects",
            "delete_project",
            "index_status",
            "check_index_coverage",
            "detect_changes",
            "manage_adr",
            "ingest_traces",
        ] {
            assert!(names.contains(&expected), "missing tool {}", expected);
        }
    }
}
