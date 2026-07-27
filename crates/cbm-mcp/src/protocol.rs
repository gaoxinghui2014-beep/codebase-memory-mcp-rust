//! JSON-RPC 2.0 over stdio.
//!
//! 写出（write_response）：使用**换行分隔 JSON（NDJSON）**——每条消息是一个
//! JSON 对象后跟 `\n`。这是 mcp SDK（Python / TypeScript）、Claude Code、Codex
//! 等主流 MCP 客户端实际采用的 stdio 帧格式。
//!
//! 读入（read_message）：兼容两种帧——若首行以 `Content-Length:` 开头则按
//! LSP 风格帧解析，否则按 NDJSON（整行为 body）。这样既能对接发 NDJSON 的
//! 现代客户端，也能兼容仍发 Content-Length 帧的旧客户端。

use serde_json::{json, Value};
use std::io::Read;

pub const PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

pub const SERVER_INSTRUCTIONS: &str =
    "Use graph tools first for structural code discovery: search_graph to find symbols, \
     trace_path for callers and callees, get_code_snippet for exact source, query_graph for \
     complex multi-hop patterns, and get_architecture for orientation. Use search_code or \
     filesystem grep for literal or non-code text, or when graph coverage is insufficient. \
     Call list_projects before initial use and index_repository only when a repository is not \
     indexed or to force immediate freshness after a large external update. Once indexed, \
     watched projects auto-refresh in the background; use index_status for project health and \
     check_index_coverage for every cited path and for scopes behind negative or exhaustive \
     claims. Coverage is best-effort, never proof of completeness. Check has_more or nextCursor \
     and paginate when present.";

pub const SERVER_NAME: &str = "codebase-memory-mcp";
pub const SERVER_VERSION: &str = "0.8.1";

/// Build the `initialize` response. Mirrors `cbm_mcp_initialize_response`.
pub fn initialize_response(params: &str) -> Value {
    // Pick the protocol version that both sides support. The version must be
    // `'static` so json!() doesn't reference a dropped Value.
    let version: &'static str = if let Ok(parsed) = serde_json::from_str::<Value>(params) {
        let requested = parsed.get("protocolVersion").and_then(|v| v.as_str());
        match requested {
            Some(r) if PROTOCOL_VERSIONS.contains(&r) => {
                // Return the static entry, not the parsed one.
                PROTOCOL_VERSIONS.iter().find(|&&v| v == r).unwrap()
            }
            _ => PROTOCOL_VERSIONS[0],
        }
    } else {
        PROTOCOL_VERSIONS[0]
    };

    json!({
        "protocolVersion": version,
        "serverInfo": {
            "name": SERVER_NAME,
            "version": SERVER_VERSION
        },
        "capabilities": {
            "tools": { "listChanged": false },
            "prompts": { "listChanged": false }
        },
        "instructions": SERVER_INSTRUCTIONS,
    })
}

/// Read a JSON-RPC message from stdin. Returns the raw JSON body.
/// Supports both Content-Length framing (standard MCP) and
/// raw newline-delimited JSON (fallback).
fn read_message() -> Option<String> {
    use std::io::BufRead;

    let stdin = std::io::stdin();
    let mut locked = stdin.lock();

    // Peek at the first byte to detect framing.
    // Try reading a header line first (Content-Length: N).
    let mut first_line = String::new();
    locked.read_line(&mut first_line).ok()?;
    if first_line.is_empty() {
        return None; // EOF
    }

    if first_line
        .to_ascii_lowercase()
        .starts_with("content-length:")
    {
        // Content-Length framed protocol.
        let mut content_len: usize = 0;
        let trimmed = first_line.trim();
        if let Some(num) = trimmed
            .strip_prefix("content-length:")
            .or_else(|| trimmed.strip_prefix("Content-Length:"))
        {
            content_len = num.trim().parse().unwrap_or(0);
        }
        // Read remaining headers until blank line.
        loop {
            let mut header = String::new();
            if locked.read_line(&mut header).ok()? == 0 {
                return None;
            }
            if header.trim().is_empty() {
                break;
            }
            // Check for other Content-Length variants.
            if header.to_ascii_lowercase().starts_with("content-length:") {
                // Override with last content-length
                let s = header.trim().to_ascii_lowercase();
                if let Some(num) = s.strip_prefix("content-length:") {
                    content_len = num.trim().parse().unwrap_or(content_len);
                }
            }
        }
        if content_len == 0 {
            return None;
        }
        // Read exactly content_len bytes.
        let mut body = vec![0u8; content_len];
        let mut read = 0;
        while read < content_len {
            match locked.read(&mut body[read..]) {
                Ok(0) => return None,
                Ok(n) => read += n,
                Err(_) => return None,
            }
        }
        String::from_utf8(body).ok()
    } else {
        // Raw line-based fallback: first line is the body.
        Some(first_line.trim_end().to_string())
    }
}

/// Write a JSON-RPC response as newline-delimited JSON (NDJSON).
///
/// 输出格式：`<json>\n`。与 mcp SDK（Python 的 `mcp.client.stdio`、TypeScript 的
/// `@modelcontextprotocol/sdk`）以及 Claude Code / Codex 等客户端的 stdio 读取逻辑对齐
/// （它们均按 `\n` 切分后逐行 `json.loads`，不解析 Content-Length 头）。
///
/// 注意：MCP stdio 协议通道必须保持纯净，不得往 stdout 写日志/调试信息——
/// 那会破坏 NDJSON 帧边界，导致客户端解析失败。日志一律走 stderr 或文件。
pub fn write_response(json: &str) {
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    use std::io::Write;
    let _ = writeln!(handle, "{}", json);
    let _ = handle.flush();
}

/// Read a request and return (method, params_json, id, id_is_string).
pub fn read_request() -> Option<(String, Option<String>, Option<i64>, Option<String>)> {
    let body = read_message()?;
    let v: Value = serde_json::from_str(&body).ok()?;
    let method = v.get("method")?.as_str()?.to_string();
    let params = v
        .get("params")
        .map(|p| serde_json::to_string(p).unwrap_or_else(|_| "null".to_string()));
    let id = v.get("id").and_then(|i| i.as_i64());
    let id_str = v.get("id").and_then(|i| i.as_str()).map(String::from);
    Some((method, params, id, id_str))
}

/// Format a JSON-RPC response with the given `id` and `result`.
pub fn format_response(id: Option<i64>, id_str: Option<String>, result: &Value) -> String {
    let mut m = serde_json::Map::new();
    m.insert("jsonrpc".into(), Value::String("2.0".into()));
    if let Some(s) = id_str {
        m.insert("id".into(), Value::String(s));
    } else if let Some(i) = id {
        m.insert("id".into(), json!(i));
    } else {
        m.insert("id".into(), Value::Null);
    }
    m.insert("result".into(), result.clone());
    serde_json::to_string(&Value::Object(m)).unwrap_or_default()
}

/// Format a JSON-RPC error response.
pub fn format_error(
    id: Option<i64>,
    id_str: Option<String>,
    code: i64,
    message: &str,
) -> String {
    let mut m = serde_json::Map::new();
    m.insert("jsonrpc".into(), Value::String("2.0".into()));
    if let Some(s) = id_str {
        m.insert("id".into(), Value::String(s));
    } else if let Some(i) = id {
        m.insert("id".into(), json!(i));
    } else {
        m.insert("id".into(), Value::Null);
    }
    m.insert(
        "error".into(),
        json!({ "code": code, "message": message }),
    );
    serde_json::to_string(&Value::Object(m)).unwrap_or_default()
}

/// MCP error codes.
pub const JSONRPC_PARSE_ERROR: i64 = -32700;
pub const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
pub const JSONRPC_INVALID_PARAMS: i64 = -32602;
pub const JSONRPC_INTERNAL_ERROR: i64 = -32603;
