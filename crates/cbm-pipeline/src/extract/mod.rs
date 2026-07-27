//! Extraction: walk a tree-sitter AST and produce graph nodes + edges.
//!
//! Three concerns live here:
//!   - `defs`: function/class/method/variable definitions (DEFINES edges)
//!   - `calls`: call expressions resolved to callees (CALLS edges)
//!   - `imports`: import/use declarations (IMPORTS edges)
//!
//! Resolution is intentionally simpler than the C build's LSP-aware resolver:
//! same-file suffix match + import-reachable suffix match. This recovers the
//! vast majority of intra-module call edges (the case that matters for testhub
//! use-case generation) without the cross-file type-resolution machinery.

pub mod calls;
pub mod defs;
pub mod imports;

use crate::language::{GrammarKind, Language};
use anyhow::Result;
use tree_sitter::{Language as TsLanguage, Node, Parser, Tree};

/// Load the tree-sitter language for a grammar kind. The 0.23+ grammar
/// crates expose a `LANGUAGE` constant of type `tree_sitter_language::LanguageFn`,
/// which converts into `tree_sitter::Language` via `.into()`.
pub fn ts_language_for(kind: GrammarKind) -> TsLanguage {
    let lfn: tree_sitter_language::LanguageFn = match kind {
        GrammarKind::Python => tree_sitter_python::LANGUAGE,
        GrammarKind::JavaScript => tree_sitter_javascript::LANGUAGE,
        GrammarKind::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        GrammarKind::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
        GrammarKind::Go => tree_sitter_go::LANGUAGE,
        GrammarKind::Rust => tree_sitter_rust::LANGUAGE,
        GrammarKind::Java => tree_sitter_java::LANGUAGE,
        GrammarKind::C => tree_sitter_c::LANGUAGE,
        GrammarKind::Cpp => tree_sitter_cpp::LANGUAGE,
        GrammarKind::CSharp => tree_sitter_c_sharp::LANGUAGE,
    };
    lfn.into()
}

/// Parse source text. Returns None on parse failure.
pub fn parse_source(kind: GrammarKind, source: &[u8]) -> Result<Option<Tree>> {
    let mut parser = Parser::new();
    parser.set_language(&ts_language_for(kind))?;
    Ok(parser.parse(source, None))
}

/// Get the UTF-8 text covered by a node.
pub fn node_text<'a>(node: Node, source: &'a [u8]) -> &'a str {
    let start = node.start_byte();
    let end = node.end_byte();
    if start <= end && end <= source.len() {
        std::str::from_utf8(&source[start..end]).unwrap_or("")
    } else {
        ""
    }
}

/// Find a child node by its tree-sitter field name (e.g. "name", "parameters").
pub fn child_by_field<'a>(node: Node<'a>, field: &str) -> Option<Node<'a>> {
    node.child_by_field_name(field)
}

/// The `name` field's text, trimmed of whitespace. None if the node has no
/// `name` field or it is empty.
pub fn name_text(node: Node, source: &[u8]) -> Option<String> {
    let n = child_by_field(node, "name")?;
    let t = node_text(n, source).trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// Walk every node in pre-order, calling `f` on each. `f` may return false to
/// stop the walk.
pub fn walk_preorder<F: FnMut(Node) -> bool>(root: Node, mut f: F) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if !f(n) {
            continue;
        }
        // Push children in reverse so they're visited in source order.
        let mut c = n.child_count();
        while c > 0 {
            c -= 1;
            if let Some(child) = n.child(c) {
                stack.push(child);
            }
        }
    }
}

/// True if `node`'s type is in the slice.
pub fn type_in(node: Node, types: &[&str]) -> bool {
    types.contains(&node.kind())
}

/// Language → grammar kind shortcut.
pub fn kind_of(lang: Language) -> GrammarKind {
    lang.grammar_kind()
}
