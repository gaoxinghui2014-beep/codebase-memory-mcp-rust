//! MCP result envelope. Mirrors `cbm_mcp_text_result`:
//!   { content: [{type:"text", text}], structuredContent, isError }
//!
//! The structuredContent is the parsed `text` if it's a JSON object, otherwise
//! `{"text": "<text>"}` (success) or `{"error": "<text>"}` (error).

use serde_json::{json, Map, Value};

/// A tool result: the inner text, structured content, and the is_error flag.
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
    /// The parsed JSON if text is a JSON object, else {"text": "..."} or {"error": "..."}.
    pub structured_content: Value,
}

impl ToolResult {
    pub fn ok(text: impl Into<String>) -> Self {
        let text = text.into();
        let sc = structured_content(&text, false);
        ToolResult { text, is_error: false, structured_content: sc }
    }
    pub fn err(text: impl Into<String>) -> Self {
        let text = text.into();
        let sc = structured_content(&text, true);
        ToolResult { text, is_error: true, structured_content: sc }
    }

    /// Build the MCP result envelope JSON: { content, structuredContent, isError }.
    pub fn envelope(&self) -> Value {
        json!({
            "content": [ { "type": "text", "text": self.text } ],
            "structuredContent": self.structured_content,
            "isError": self.is_error,
        })
    }
}

/// Decide the structuredContent value for the given text.
fn structured_content(text: &str, is_error: bool) -> Value {
    // Try to parse the text as a JSON object — if so, use it verbatim.
    if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) {
        return Value::Object(obj);
    }
    // Otherwise wrap.
    let mut m = Map::new();
    if is_error {
        m.insert("error".into(), Value::String(text.to_string()));
    } else {
        m.insert("text".into(), Value::String(text.to_string()));
    }
    Value::Object(m)
}

/// Standard "missing required argument: project" error JSON.
pub fn missing_project_error() -> String {
    json!({
        "error": "missing required argument: project",
        "hint": "Pass the project as the \"project\" argument, e.g. {\"project\":\"<name from list_projects>\"}. Run list_projects to see indexed projects."
    })
    .to_string()
}

/// Standard "project not found or not indexed" error JSON. When the cache is
/// empty the available_projects/count keys are omitted and the hint changes.
pub fn project_not_found_error(available: &[String]) -> String {
    let mut m = Map::new();
    m.insert(
        "error".into(),
        Value::String("project not found or not indexed".into()),
    );
    if available.is_empty() {
        m.insert(
            "hint".into(),
            Value::String(
                "No projects indexed yet. Call index_repository first.".into(),
            ),
        );
    } else {
        m.insert(
            "hint".into(),
            Value::String(
                "Use list_projects to see all indexed projects, then pass it as the \"project\" argument.".into(),
            ),
        );
        m.insert(
            "available_projects".into(),
            Value::Array(available.iter().cloned().map(Value::String).collect()),
        );
        m.insert("count".into(), Value::Number(available.len().into()));
    }
    Value::Object(m).to_string()
}

/// Standard "project not indexed — run index_repository first" error.
pub fn project_not_indexed_error(available: &[String]) -> String {
    let mut m = Map::new();
    m.insert(
        "error".into(),
        Value::String("project not indexed — run index_repository first".into()),
    );
    if !available.is_empty() {
        m.insert(
            "available_projects".into(),
            Value::Array(available.iter().cloned().map(Value::String).collect()),
        );
        m.insert("count".into(), Value::Number(available.len().into()));
    }
    Value::Object(m).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_envelope_with_json_object_text() {
        let r = ToolResult::ok(r#"{"foo": 1}"#);
        let env = r.envelope();
        assert_eq!(env["isError"], false);
        assert_eq!(env["content"][0]["type"], "text");
        assert_eq!(env["structuredContent"]["foo"], 1);
    }

    #[test]
    fn ok_envelope_with_plain_text() {
        let r = ToolResult::ok("hello");
        let env = r.envelope();
        assert_eq!(env["structuredContent"]["text"], "hello");
    }

    #[test]
    fn err_envelope_wraps_as_error() {
        let r = ToolResult::err("boom");
        let env = r.envelope();
        assert_eq!(env["isError"], true);
        assert_eq!(env["structuredContent"]["error"], "boom");
    }

    #[test]
    fn missing_project_error_shape() {
        let s = missing_project_error();
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["error"], "missing required argument: project");
        assert!(v["hint"].as_str().unwrap().contains("list_projects"));
    }
}
