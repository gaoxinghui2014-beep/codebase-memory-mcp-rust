//! Call extraction. For each call expression in a file, record the callee
//! text and the enclosing function — the resolver (`registry`) later maps the
//! callee text to a target def node via suffix match.

use crate::extract::{child_by_field, kind_of, node_text, parse_source, walk_preorder};
use crate::language::Language;
use crate::lang_specs::spec_for;
use anyhow::Result;
use tree_sitter::Node;

/// One unresolved call site.
#[derive(Debug, Clone, Default)]
pub struct CallSite {
    /// The callee text as written (e.g. `foo`, `obj.method`, `Foo::bar`).
    pub callee: String,
    /// The qualified name of the enclosing function, or empty for the
    /// module/top level.
    pub caller_qn: String,
    pub file_path: String,
    pub line: i64,
}

/// Extract call sites from a file. `def_ranges` is the set of definitions in
/// this file (used to find the enclosing caller via byte-range containment):
/// `(qualified_name, start_byte, end_byte)`.
pub fn extract(
    _project: &str,
    rel_path: &str,
    language: Language,
    source: &[u8],
    def_ranges: &[(String, usize, usize)], // (qn, start_byte, end_byte)
) -> Result<Vec<CallSite>> {
    let kind = kind_of(language);
    let spec = spec_for(kind);
    let tree = match parse_source(kind, source)? {
        Some(t) => t,
        None => return Ok(Vec::new()),
    };
    let root = tree.root_node();

    let mut out = Vec::new();
    // Track the current enclosing function as (end_byte, qn) so we can find
    // the caller of each call site.
    let mut fn_stack: Vec<(usize, String)> = Vec::new();

    walk_preorder(root, |n| {
        let start = n.start_byte();
        while let Some((end, _)) = fn_stack.last() {
            if start >= *end {
                fn_stack.pop();
            } else {
                break;
            }
        }
        let k = n.kind();
        // Entering a function — find its QN by byte-range match on start_byte.
        if spec.function_types.contains(&k) {
            if let Some((qn, _, _)) = def_ranges.iter().find(|(_, sb, _)| *sb == start) {
                fn_stack.push((n.end_byte(), qn.clone()));
            }
            return true;
        }
        if spec.call_types.contains(&k) {
            if let Some(callee) = callee_text(n, source, language) {
                if !callee.is_empty() {
                    let caller_qn = fn_stack
                        .last()
                        .map(|(_, qn)| qn.clone())
                        .unwrap_or_default();
                    out.push(CallSite {
                        callee,
                        caller_qn,
                        file_path: rel_path.to_string(),
                        line: (n.start_position().row + 1) as i64,
                    });
                }
            }
            return true;
        }
        true
    });

    Ok(out)
}

/// Extract the callee identifier text from a call node.
fn callee_text(node: Node, source: &[u8], _language: Language) -> Option<String> {
    // Most grammars expose the called expression under `function` (JS/TS) or
    // `callee`. C/C++ uses `function` too. Fall back to the first named child.
    for field in &["function", "callee"] {
        if let Some(f) = child_by_field(node, field) {
            let t = normalize_callee(node_text(f, source));
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    if let Some(first) = node.named_child(0) {
        let t = normalize_callee(node_text(first, source));
        if !t.is_empty() {
            return Some(t);
        }
    }
    None
}

/// Reduce a callee expression to a reference string. For `obj.method(...)` we
/// keep `obj.method`; for `Foo::bar` we keep `Foo::bar`. We strip whitespace
/// and any call-paren tail.
fn normalize_callee(s: &str) -> String {
    let t = s.trim();
    // Keep only the leading identifier-or-dot/::/-> chain.
    let mut out = String::new();
    let bytes = t.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' {
            out.push(b as char);
            i += 1;
        } else if b == b'.' && i + 1 < bytes.len() && (bytes[i + 1] as char).is_ascii_alphabetic()
        {
            out.push('.');
            i += 1;
        } else if (b == b':') && i + 2 < bytes.len() && bytes[i + 1] == b':' {
            out.push_str("::");
            i += 2;
        } else if b == b'-'
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'>'
            && (i + 2 >= bytes.len() || (bytes[i + 2] as char).is_ascii_alphabetic())
        {
            out.push_str("::");
            i += 2;
        } else {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_python_calls() {
        let src = b"def helper():\n    pass\ndef main():\n    helper()\n    print(\"x\")\n";
        // helper occupies bytes [0 .. "def helper():\n    pass\n".len()).
        let helper_end = b"def helper():\n    pass\n".len();
        let main_start = helper_end;
        let defs = vec![
            ("p.main".to_string(), main_start, src.len()),
            ("p.helper".to_string(), 0, helper_end),
        ];
        let calls = extract("p", "m.py", Language::Python, src, &defs).unwrap();
        let in_main: Vec<_> = calls.iter().filter(|c| c.caller_qn == "p.main").collect();
        assert!(in_main.iter().any(|c| c.callee == "helper"), "expected helper call in main");
        assert!(in_main.iter().any(|c| c.callee == "print"), "expected print call in main");
    }

    #[test]
    fn normalizes_member_calls() {
        assert_eq!(normalize_callee("obj.method"), "obj.method");
        assert_eq!(normalize_callee("Foo::bar"), "Foo::bar");
        assert_eq!(normalize_callee("obj->method"), "obj::method");
        assert_eq!(normalize_callee("foo"), "foo");
    }
}
