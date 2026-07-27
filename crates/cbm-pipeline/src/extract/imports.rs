//! Import extraction. Records one import per file with the imported module
//! path and any locally-bound names. Used to build the IMPORTS edge target
//! candidate set for cross-file call resolution.

use crate::extract::{kind_of, node_text, parse_source, walk_preorder};
use crate::language::Language;
use crate::lang_specs::spec_for;
use anyhow::Result;
use tree_sitter::Node;

#[derive(Debug, Clone, Default)]
pub struct Import {
    /// The module specifier text (e.g. `os`, `./util`, `java.util.List`).
    pub module: String,
    /// Local names brought into scope (e.g. `foo`, `List`).
    pub names: Vec<String>,
    pub file_path: String,
    pub line: i64,
}

pub fn extract(
    _project: &str,
    rel_path: &str,
    language: Language,
    source: &[u8],
) -> Result<Vec<Import>> {
    let kind = kind_of(language);
    let spec = spec_for(kind);
    let tree = match parse_source(kind, source)? {
        Some(t) => t,
        None => return Ok(Vec::new()),
    };
    let root = tree.root_node();

    let mut out = Vec::new();
    walk_preorder(root, |n| {
        if spec.import_types.contains(&n.kind()) {
            if let Some((module, names)) = parse_import_node(n, source, language) {
                out.push(Import {
                    module,
                    names,
                    file_path: rel_path.to_string(),
                    line: (n.start_position().row + 1) as i64,
                });
            }
            // Don't descend into the import node (its children are details).
            return false;
        }
        true
    });

    Ok(out)
}

/// Parse one import node into (module, names). Language-specific.
fn parse_import_node(node: Node, source: &[u8], language: Language) -> Option<(String, Vec<String>)> {
    let text = node_text(node, source);
    match language {
        Language::Python => parse_python_import(node, source, &text),
        Language::JavaScript | Language::Jsx | Language::TypeScript | Language::Tsx => {
            parse_js_import(node, source)
        }
        Language::Go => Some((text.trim().to_string(), Vec::new())),
        Language::Rust => Some((text.trim().to_string(), Vec::new())),
        Language::Java | Language::CSharp => Some((text.trim().to_string(), Vec::new())),
        Language::C | Language::Cpp => Some((text.trim().to_string(), Vec::new())),
    }
}

fn parse_python_import(node: Node, source: &[u8], text: &str) -> Option<(String, Vec<String>)> {
    // `import a.b.c`           → module "a.b.c", names []
    // `from a.b import c, d`   → module "a.b", names ["c","d"]
    // `from . import x`        → module ".", names ["x"]
    if node.kind() == "import_from_statement" {
        let module = node
            .child_by_field_name("module_name")
            .map(|n| node_text(n, source).trim().to_string())
            .unwrap_or_default();
        let names: Vec<String> = node
            .children_by_field_name("name", &mut node.walk())
            .map(|n| node_text(n, source).trim().to_string())
            .collect::<Vec<_>>()
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        Some((module, names))
    } else {
        // `import a.b.c [as x]` — module is the dotted path; names are the
        // bound identifiers (the leaf, or the alias).
        let module = text
            .trim_start_matches("import")
            .trim()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        Some((module, Vec::new()))
    }
}

fn parse_js_import(node: Node, source: &[u8]) -> Option<(String, Vec<String>)> {
    // import_statement: `import {a, b} from "mod"`, `import x from "mod"`,
    // `import "mod"`, `const x = require("mod")`.
    let text = node_text(node, source);
    // Find a string literal — that's the module specifier.
    let module = extract_string_literal(&text).unwrap_or_default();
    // Collect imported identifiers: names inside {...} or a default binding.
    let names = extract_import_names(&text);
    Some((module, names))
}

fn extract_string_literal(s: &str) -> Option<String> {
    // Find the first `"..."` or `'...'`.
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let q = bytes[i];
        if q == b'"' || q == b'\'' || q == b'`' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != q {
                j += 1;
            }
            if j <= bytes.len() {
                return Some(s[start..j].to_string());
            }
        }
        i += 1;
    }
    None
}

fn extract_import_names(s: &str) -> Vec<String> {
    // Grab identifiers inside braces, plus any `import X` default binding.
    let mut out = Vec::new();
    if let Some(lbrace) = s.find('{') {
        if let Some(rbrace) = s[lbrace..].find('}') {
            let inner = &s[lbrace + 1..lbrace + rbrace];
            for part in inner.split(',') {
                let t = part.trim();
                // `a as b` → take the local name `b`.
                let name = t.split_whitespace().last().unwrap_or("");
                if !name.is_empty() && name.chars().next().map_or(false, |c| c.is_alphabetic() || c == '_') {
                    out.push(name.to_string());
                }
            }
        }
    }
    // Default binding: `import X from` or `import * as X from`.
    let trimmed = s.trim_start_matches("import").trim();
    if let Some(end) = trimmed.find(|c: char| c.is_whitespace()) {
        let first = &trimmed[..end];
        if !first.is_empty()
            && first != "from"
            && first.chars().next().map_or(false, |c| c.is_alphabetic() || c == '_')
        {
            out.push(first.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_import_from() {
        let src = b"from os.path import join, dirname\n";
        let imps = extract("p", "m.py", Language::Python, src).unwrap();
        assert_eq!(imps.len(), 1);
        assert_eq!(imps[0].module, "os.path");
        assert!(imps[0].names.contains(&"join".to_string()));
        assert!(imps[0].names.contains(&"dirname".to_string()));
    }

    #[test]
    fn js_import_named() {
        let src = b"import { foo, bar as baz } from './util';\n";
        let imps = extract("p", "m.js", Language::JavaScript, src).unwrap();
        assert_eq!(imps.len(), 1);
        assert_eq!(imps[0].module, "./util");
        assert!(imps[0].names.contains(&"foo".to_string()));
        assert!(imps[0].names.contains(&"baz".to_string()));
    }
}
