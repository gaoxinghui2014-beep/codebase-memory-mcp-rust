//! Definition extraction: functions, classes, methods, module-level variables.
//!
//! Walks the AST, matches node types against the per-language spec, reads the
//! `name` field, and emits a `Def`. The qualified name is built with
//! `cbm_core::fqn_compute` so it matches the C build's QN scheme
//! (`<project>.<path-parts>.<name>`).

use crate::extract::{
    child_by_field, kind_of, name_text, node_text, parse_source, walk_preorder,
};
use crate::language::Language;
use crate::lang_specs::spec_for;
use anyhow::Result;
use cbm_core::fqn::fqn_compute;
use tree_sitter::Node;

/// One extracted definition.
#[derive(Debug, Clone, Default)]
pub struct Def {
    pub label: String, // Function, Method, Class, Struct, Variable, Enum, Interface, Trait
    pub name: String,
    pub qualified_name: String,
    pub file_path: String,
    pub start_line: i64,
    pub end_line: i64,
    pub signature: String,
    pub is_entry_point: bool,
    /// Properties JSON object (signature, complexity placeholders, etc.).
    pub properties: String,
}

impl Def {
    fn lines(&self) -> i64 {
        if self.end_line >= self.start_line {
            self.end_line - self.start_line + 1
        } else {
            0
        }
    }
}

/// Extract all definitions from a single file.
///
/// - `project`: project name (QN prefix).
/// - `rel_path`: repo-relative path with forward slashes.
/// - `language`: source language.
/// - `source`: raw file bytes.
pub fn extract(
    project: &str,
    rel_path: &str,
    language: Language,
    source: &[u8],
) -> Result<Vec<Def>> {
    let kind = kind_of(language);
    let spec = spec_for(kind);
    let tree = match parse_source(kind, source)? {
        Some(t) => t,
        None => return Ok(Vec::new()),
    };
    let root = tree.root_node();

    let mut defs = Vec::new();
    // Track enclosing class scopes as (end_byte, qn) so we can pop when we
    // leave a class body. walk_preorder visits in source order, so a node is
    // inside a class iff its start_byte < the class's end_byte and the class
    // is on the stack.
    let mut class_stack: Vec<(usize, String)> = Vec::new();

    walk_preorder(root, |n| {
        // Pop classes whose body we have definitively left.
        let start = n.start_byte();
        while let Some((end, _)) = class_stack.last() {
            if start >= *end {
                class_stack.pop();
            } else {
                break;
            }
        }

        let k = n.kind();
        // Enter a class: push its QN.
        if spec.class_types.contains(&k) {
            if let Some(name) = name_text(n, source) {
                let parent_qn = class_stack.last().map(|(_, qn)| qn.clone());
                let qn = match &parent_qn {
                    Some(p) => format!("{}.{}", p, name),
                    None => fqn_compute(project, rel_path, Some(&name)),
                };
                let label = class_label(language, k);
                defs.push(Def {
                    label,
                    name: name.clone(),
                    qualified_name: qn.clone(),
                    file_path: rel_path.to_string(),
                    start_line: (n.start_position().row + 1) as i64,
                    end_line: (n.end_position().row + 1) as i64,
                    signature: String::new(),
                    is_entry_point: false,
                    properties: default_props(),
                });
                class_stack.push((n.end_byte(), qn));
                return true;
            }
        }

        // Functions / methods.
        if spec.function_types.contains(&k) {
            let (name, parent_qn) = resolve_func_name(n, source, language);
            if let Some(name) = name {
                let enclosing = class_stack.last().map(|(_, qn)| qn.clone());
                // Go receiver method: detected via the `receiver` field rather
                // than lexical nesting (Go methods are top-level decls).
                let go_receiver = language == Language::Go
                    && child_by_field(n, "receiver").is_some();
                let is_method = enclosing.is_some() || parent_qn.is_some() || go_receiver;
                let qn = if is_method {
                    match (enclosing.as_ref(), parent_qn.as_ref(), go_receiver) {
                        (_, Some(p), _) => format!("{}.{}", p, name),
                        (Some(c), _, _) => format!("{}.{}", c, name),
                        // Go method with no lexical class: derive the parent
                        // from the receiver type name (a top-level type node).
                        _ => {
                            // The receiver type's QN matches a top-level type
                            // node (directory-based module QN). We approximate
                            // by using the file-module QN + the receiver type
                            // name when we cannot resolve the precise type node.
                            let recv_type = go_receiver_type(n, source);
                            match recv_type {
                                Some(rt) => format!(
                                    "{}.{}",
                                    fqn_compute(project, rel_path, Some(&rt)),
                                    name
                                ),
                                None => fqn_compute(project, rel_path, Some(&name)),
                            }
                        }
                    }
                } else {
                    fqn_compute(project, rel_path, Some(&name))
                };
                let label = if is_method {
                    "Method".to_string()
                } else {
                    "Function".to_string()
                };
                let signature = func_signature(n, source);
                let is_entry = is_entry_point(&name, language);
                defs.push(Def {
                    label,
                    name: name.clone(),
                    qualified_name: qn,
                    file_path: rel_path.to_string(),
                    start_line: (n.start_position().row + 1) as i64,
                    end_line: (n.end_position().row + 1) as i64,
                    signature,
                    is_entry_point: is_entry,
                    properties: default_props(),
                });
            }
            return true;
        }

        // Module node — nothing to record (structure pass synthesizes File/Folder
        // nodes). Just descend.
        if spec.module_types.contains(&k) {
            return true;
        }

        true
    });

    // Patch properties: set complexity = 1 (placeholder) and lines.
    for d in defs.iter_mut() {
        let lines = d.lines();
        let mut props = serde_json::Map::new();
        props.insert("lines".into(), lines.into());
        props.insert("complexity".into(), 1.into());
        if d.is_entry_point {
            props.insert("is_entry_point".into(), true.into());
        }
        if !d.signature.is_empty() {
            props.insert("signature".into(), d.signature.clone().into());
        }
        d.properties = serde_json::to_string(&props).unwrap_or_else(|_| "{}".into());
    }

    Ok(defs)
}

/// Resolve a function/method name. For most languages the `name` field holds
/// it directly; for some (arrow functions assigned to variables, C++
/// declarations) we fall back to the parent's left-hand side.
fn resolve_func_name(
    node: Node,
    source: &[u8],
    language: Language,
) -> (Option<String>, Option<String>) {
    // Direct `name` field.
    if let Some(name) = name_text(node, source) {
        return (Some(name), None);
    }
    // Go receiver method: the `name` lives under `name` field of the method
    // node itself (already covered). C/C++: `declarator` → `declarator` … →
    // `identifier`. Walk the declarator chain.
    if matches!(language, Language::C | Language::Cpp) {
        if let Some(decl) = child_by_field(node, "declarator") {
            if let Some(name) = dig_c_declarator(decl, source) {
                return (Some(name), None);
            }
        }
    }
    // JS/TS arrow / function expression assigned to a variable: the name lives
    // on the enclosing variable_declarator's `name` field. The parent may be the
    // declarator directly (arrow_function is the `value`) or the
    // lexical_declaration (rare); walk up to find the declarator first.
    let mut ancestor = node.parent();
    while let Some(a) = ancestor {
        if matches!(
            a.kind(),
            "lexical_declaration" | "variable_declaration"
        ) {
            if let Some(name) = name_from_var_declaration(a, source) {
                return (Some(name), None);
            }
            break;
        }
        if a.kind() == "variable_declarator" {
            if let Some(name_node) = child_by_field(a, "name") {
                let t = node_text(name_node, source).trim();
                if !t.is_empty() {
                    return (Some(t.to_string()), None);
                }
            }
        }
        if a.kind() == "export_statement" {
            if let Some(decl) = a.named_child(0) {
                if matches!(decl.kind(), "lexical_declaration" | "variable_declaration") {
                    if let Some(name) = name_from_var_declaration(decl, source) {
                        return (Some(name), None);
                    }
                }
                if let Some(name) = name_text(decl, source) {
                    return (Some(name), None);
                }
            }
            break;
        }
        ancestor = a.parent();
    }
    (None, None)
}

/// For a JS/TS `lexical_declaration` / `variable_declaration`, find the first
/// `variable_declarator` and return its `name` field text.
fn name_from_var_declaration(decl: Node, source: &[u8]) -> Option<String> {
    let mut cursor = decl.walk();
    for child in decl.named_children(&mut cursor) {
        if child.kind() == "variable_declarator" {
            if let Some(name_node) = child_by_field(child, "name") {
                let t = node_text(name_node, source).trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

/// Dig through C/C++ declarator nesting (pointer_declarator, function_declarator,
/// qualified_identifier) to find the leaf identifier name.
fn dig_c_declarator(node: Node, source: &[u8]) -> Option<String> {
    let mut cur = node;
    for _ in 0..16 {
        match cur.kind() {
            "identifier" | "type_identifier" => {
                let t = node_text(cur, source).trim();
                return if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                };
            }
            "qualified_identifier" => {
                // Foo::bar — take the rightmost name.
                let name_field = child_by_field(cur, "name");
                if let Some(nf) = name_field {
                    cur = nf;
                    continue;
                }
                return None;
            }
            "function_declarator"
            | "pointer_declarator"
            | "reference_declarator"
            | "array_declarator"
            | "parenthesized_declarator"
            | "scoped_identifier" => {
                if let Some(d) = child_by_field(cur, "declarator") {
                    cur = d;
                    continue;
                }
                // function_declarator stores the name under "declarator".
                return None;
            }
            _ => break,
        }
    }
    None
}

/// The label for a class-like node, per language idiom.
fn class_label(language: Language, kind: &str) -> String {
    match kind {
        // C-family structs/unions/enums get distinct labels for clarity.
        "struct_specifier" | "struct_declaration" | "struct_item" => "Struct".into(),
        "enum_specifier" | "enum_declaration" | "enum_item" => "Enum".into(),
        "union_specifier" | "union_declaration" | "union_item" => "Struct".into(),
        "interface_declaration" => "Interface".into(),
        "trait_item" => "Trait".into(),
        // Java/C# enum/annotation.
        _ if matches!(language, Language::Java | Language::CSharp)
            && kind.contains("enum") =>
        {
            "Enum".into()
        }
        _ => "Class".into(),
    }
}

/// Function signature text: parameters (and return type where available).
fn func_signature(node: Node, source: &[u8]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    // Return type / result / type — common field names across grammars.
    for field in &["result", "return_type", "type"] {
        if let Some(rt) = child_by_field(node, field) {
            let t = node_text(rt, source).trim();
            if !t.is_empty() {
                parts.push(t);
                break;
            }
        }
    }
    let mut sig = if parts.is_empty() {
        String::new()
    } else {
        format!("{} ", parts[0])
    };
    if let Some(params) = child_by_field(node, "parameters") {
        let p = node_text(params, source).trim();
        sig.push_str(p);
    }
    sig.trim().to_string()
}

/// Entry-point heuristic per language (used for dead-code / architecture tools).
fn is_entry_point(name: &str, language: Language) -> bool {
    match language {
        Language::Python | Language::JavaScript | Language::Jsx | Language::TypeScript
        | Language::Tsx => name == "main",
        Language::C | Language::Cpp | Language::Rust | Language::Java | Language::Go => {
            name == "main"
        }
        Language::CSharp => name == "Main",
    }
}

fn default_props() -> String {
    "{}".to_string()
}

/// Extract the Go receiver type name from a `method_declaration`'s receiver.
/// `func (s Server) Start()` → "Server"; `func (s *Server) Start()` → "Server".
fn go_receiver_type(node: Node, source: &[u8]) -> Option<String> {
    let recv = child_by_field(node, "receiver")?;
    // parameter: (s Server) / (s *Server). The parameter has `name` and `type`
    // fields; take the type.
    let param = child_by_field(recv, "parameter")?;
    let ty = child_by_field(param, "type")?;
    let raw = node_text(ty, source).trim();
    // Strip leading `*` (pointer receiver).
    let stripped = raw.trim_start_matches('*').trim();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_python_defs() {
        let src = br#"
def free_func(x):
    return x + 1

class Greeter:
    def hello(self):
        print("hi")
    def bye(self):
        return self.hello()
"#;
        let defs = extract("p", "app.py", Language::Python, src).unwrap();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"free_func"));
        assert!(names.contains(&"Greeter"));
        assert!(names.contains(&"hello"));
        assert!(names.contains(&"bye"));

        let greeter = defs.iter().find(|d| d.name == "Greeter").unwrap();
        assert_eq!(greeter.label, "Class");
        let hello = defs.iter().find(|d| d.name == "hello").unwrap();
        assert_eq!(hello.label, "Method");
        assert_eq!(hello.qualified_name, "p.app.Greeter.hello");
        assert!(hello.signature.contains("(self)"));
    }

    #[test]
    fn extracts_javascript_defs() {
        let src = br#"
function foo() { return 1; }
const bar = () => 2;
class Widget {
  render() { return null; }
}
"#;
        let defs = extract("p", "lib.js", Language::JavaScript, src).unwrap();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"foo"));
        assert!(names.contains(&"bar"));
        assert!(names.contains(&"Widget"));
        assert!(names.contains(&"render"));
        let render = defs.iter().find(|d| d.name == "render").unwrap();
        assert_eq!(render.label, "Method");
        assert_eq!(render.qualified_name, "p.lib.Widget.render");
    }

    #[test]
    fn extracts_go_defs() {
        let src = br#"
package main

func handler() int { return 0 }

type Server struct { port int }

func (s Server) Start() {}
"#;
        let defs = extract("p", "main.go", Language::Go, src).unwrap();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"handler"));
        assert!(names.contains(&"Server"));
        assert!(names.contains(&"Start"));
        let start = defs.iter().find(|d| d.name == "Start").unwrap();
        assert_eq!(start.label, "Method");
    }

    #[test]
    fn extracts_rust_defs() {
        let src = br#"
fn add(a: i32, b: i32) -> i32 { a + b }
struct Point { x: i32 }
impl Point {
    pub fn new(x: i32) -> Self { Point { x } }
}
"#;
        let defs = extract("p", "lib.rs", Language::Rust, src).unwrap();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert!(names.contains(&"add"));
        assert!(names.contains(&"Point"));
        assert!(names.contains(&"new"));
    }
}
