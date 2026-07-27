//! TOON (Tree-Object-Oriented Notation) — the compact text format the C build
//! uses for `search_graph`, `trace_path`, `get_architecture`, etc. default
//! output. Mirrors `src/mcp/compact_out.c`.
//!
//! Format:
//!   scalar line:   `key: value\n`  (value quoted per rules below)
//!   table header:  `key: N  (cols: a b c)\n`
//!   table rows:    2-space indent, space-separated cells, empty = `-`
//!
//! Quoting rule: a value is quoted iff it is empty/whitespace, equals one of
//! `true`/`false`/`null`/`-`, is numeric, or contains `"`, `\`, `\r`, or `\n`.

use serde_json::Value;

/// Build a TOON document incrementally.
#[derive(Default)]
pub struct Toon {
    buf: String,
}

impl Toon {
    pub fn new() -> Self {
        Toon {
            buf: String::new(),
        }
    }

    /// Append a scalar line `key: value\n`.
    pub fn scalar(&mut self, key: &str, value: &str) -> &mut Self {
        self.buf.push_str(key);
        self.buf.push_str(": ");
        self.buf.push_str(&quote(value));
        self.buf.push('\n');
        self
    }

    /// Append a table header `key: N  (cols: a b c)\n`. Returns a handle for
    /// adding rows.
    pub fn table(&mut self, key: &str, cols: &[&str], row_count: usize) -> &mut Self {
        self.buf.push_str(key);
        self.buf.push_str(": ");
        self.buf.push_str(&row_count.to_string());
        self.buf.push_str("  (cols: ");
        for (i, c) in cols.iter().enumerate() {
            if i > 0 {
                self.buf.push(' ');
            }
            self.buf.push_str(c);
        }
        self.buf.push_str(")\n");
        self
    }

    /// Append one table row: 2-space indent + space-separated cells.
    pub fn row(&mut self, cells: &[&str]) -> &mut Self {
        self.buf.push_str("  ");
        for (i, c) in cells.iter().enumerate() {
            if i > 0 {
                self.buf.push(' ');
            }
            if c.is_empty() {
                self.buf.push('-');
            } else {
                self.buf.push_str(c);
            }
        }
        self.buf.push('\n');
        self
    }

    /// Append a blank section header line `key (file):\n` — used by the
    /// grouped tree output for search_graph/trace_path.
    pub fn group_header(&mut self, prefix: &str, file: &str) -> &mut Self {
        if file.is_empty() {
            self.buf.push_str(prefix);
            self.buf.push(':');
        } else {
            self.buf.push_str(prefix);
            self.buf.push_str(" (");
            self.buf.push_str(file);
            self.buf.push_str("):");
        }
        self.buf.push('\n');
        self
    }

    /// Append raw text (already formatted).
    pub fn raw(&mut self, text: &str) -> &mut Self {
        self.buf.push_str(text);
        self
    }

    pub fn finish(self) -> String {
        self.buf
    }
}

/// Quote a scalar value per the TOON rules.
fn quote(s: &str) -> String {
    let trimmed = s.trim();
    let needs_quote = trimmed.is_empty()
        || matches!(trimmed, "true" | "false" | "null" | "-")
        || is_numeric(trimmed)
        || trimmed.contains('"')
        || trimmed.contains('\\')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains(' ');
    if !needs_quote {
        return s.to_string();
    }
    // JSON-escape inside double quotes.
    let mut escaped = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(c),
        }
    }
    format!("\"{}\"", escaped)
}

fn is_numeric(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    // Integer or float (with optional leading -).
    s.parse::<i64>().is_ok() || s.parse::<f64>().is_ok()
}

/// Format a JSON value as a TOON cell string. Numbers → plain, bools →
/// true/false, strings → as-is (caller quotes), null → `-`.
pub fn cell(v: &Value) -> String {
    match v {
        Value::Null => "-".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                format!("{:.4}", f)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        // Arrays/objects rendered as their JSON (compact) for cells.
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_quoting() {
        let mut t = Toon::new();
        t.scalar("name", "foo");
        t.scalar("empty", "");
        t.scalar("num", "42");
        t.scalar("bool", "true");
        t.scalar("phrase", "hello world");
        let s = t.finish();
        assert!(s.contains("name: foo\n"));
        assert!(s.contains("empty: \"\"\n"));
        assert!(s.contains("num: \"42\"\n"));
        assert!(s.contains("bool: \"true\"\n"));
        assert!(s.contains("phrase: \"hello world\"\n"));
    }

    #[test]
    fn table_format() {
        let mut t = Toon::new();
        t.table("results", &["name", "label", "lines"], 2);
        t.row(&["foo", "Function", "10-20"]);
        t.row(&["bar", "Method", "5-8"]);
        let s = t.finish();
        assert!(s.contains("results: 2  (cols: name label lines)\n"));
        assert!(s.contains("  foo Function 10-20\n"));
        assert!(s.contains("  bar Method 5-8\n"));
    }

    #[test]
    fn empty_cell_is_dash() {
        let mut t = Toon::new();
        t.row(&["foo", "", "10"]);
        let s = t.finish();
        assert!(s.contains("  foo - 10\n"));
    }
}
