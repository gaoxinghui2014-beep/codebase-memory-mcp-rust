//! Prompts (`prompts/list`, `prompts/get`). Mirrors `cbm_mcp_prompts_list` /
//! `cbm_mcp_prompt_get`. Two prompts: `explore_codebase` and
//! `review_change_impact`.

use serde_json::{json, Value};

/// `prompts/list` result.
pub fn list() -> Value {
    json!({
        "prompts": [
            {
                "name": "explore_codebase",
                "title": "Explore codebase",
                "description": "Explore a codebase with graph-first structural discovery.",
                "arguments": [
                    { "name": "project", "title": "Project", "description": "Indexed project name from list_projects.", "required": true },
                    { "name": "question", "title": "Question", "description": "Architecture or implementation question to investigate.", "required": true }
                ]
            },
            {
                "name": "review_change_impact",
                "title": "Review change impact",
                "description": "Review affected callers, tests, boundaries, and risks.",
                "arguments": [
                    { "name": "project", "title": "Project", "description": "Indexed project name from list_projects.", "required": true },
                    { "name": "change", "title": "Change", "description": "Change, symbol, or area whose impact should be reviewed.", "required": true },
                    { "name": "base_branch", "title": "Base branch", "description": "Git branch or ref for detect_changes; defaults to main.", "required": false }
                ]
            }
        ]
    })
}

/// `prompts/get` result. Returns (result_json, error_json). On success
/// error_json is None and result_json is the prompt GetResult; on error
/// result_json is None and error_json is the error object (code+message).
pub fn get(params: &Value) -> (Option<Value>, Option<Value>) {
    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let is_explore = name == "explore_codebase";
    let is_review = name == "review_change_impact";
    if !is_explore && !is_review {
        return (
            None,
            Some(json!({ "code": -32602, "message": "Invalid prompt name" })),
        );
    }
    let args = params.get("arguments");
    let project = args
        .and_then(|a| a.get("project"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let request = args
        .and_then(|a| a.get(if is_explore { "question" } else { "change" }))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let (project, request) = match (project, request) {
        (Some(p), Some(r)) => (p.to_string(), r.to_string()),
        _ => {
            return (
                None,
                Some(json!({ "code": -32602, "message": "Missing required prompt arguments" })),
            );
        }
    };
    let base_branch = if is_review {
        args.and_then(|a| a.get("base_branch"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_string()
    } else {
        "main".to_string()
    };

    let text = if is_explore {
        format!(
            "Explore project \"{}\" to answer: {}\n\nUse graph tools first: search_graph to find relevant symbols, get_code_snippet for exact source, and trace_path(direction=\"both\") for callers and callees. Use get_architecture for broad orientation and query_graph only for multi-hop patterns. Check has_more and paginate. Fall back to search_code or grep only for literal or non-code text, or where graph coverage is incomplete.",
            project, request
        )
    } else {
        format!(
            "Review change impact in project \"{}\" for: {}\n\nUse detect_changes with base_branch \"{}\", then trace_path(direction=\"both\", include_tests=true) for affected callers, callees, and tests. Read exact definitions with get_code_snippet and use query_graph for cross-boundary patterns. Report affected callers, tests, boundaries, and risks; do not modify files.",
            project, request, base_branch
        )
    };

    let description = if is_explore {
        "Graph-first codebase exploration"
    } else {
        "Graph-first change-impact review"
    };
    let result = json!({
        "description": description,
        "messages": [
            {
                "role": "user",
                "content": { "type": "text", "text": text }
            }
        ]
    });
    (Some(result), None)
}
