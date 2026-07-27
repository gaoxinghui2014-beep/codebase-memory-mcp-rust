//! Per-language tree-sitter node-type tables. Mirrors the relevant rows of
//! `lang_specs.c` for the 11 supported languages. The extractor consults these
//! arrays to decide which AST nodes are functions, classes, calls, imports.

use crate::language::GrammarKind;

/// The set of node-type strings the extractor cares about for one language.
#[derive(Debug, Clone, Copy)]
pub struct LangSpec {
    pub kind: GrammarKind,
    /// Node types that define a function/method.
    pub function_types: &'static [&'static str],
    /// Node types that define a class/struct/enum/interface/trait.
    pub class_types: &'static [&'static str],
    /// The single module/root node type.
    pub module_types: &'static [&'static str],
    /// Node types that represent a call expression.
    pub call_types: &'static [&'static str],
    /// Node types that represent an import / use declaration.
    pub import_types: &'static [&'static str],
}

// ==================== PYTHON ====================
static PY_FUNC: &[&str] = &["function_definition"];
static PY_CLASS: &[&str] = &["class_definition"];
static PY_MODULE: &[&str] = &["module"];
static PY_CALL: &[&str] = &["call", "with_statement"];
static PY_IMPORT: &[&str] = &["import_statement", "import", "import_from_statement"];

// ==================== JAVASCRIPT ====================
static JS_FUNC: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
];
static JS_CLASS: &[&str] = &["class_declaration", "class"];
static JS_MODULE: &[&str] = &["program"];
static JS_CALL: &[&str] = &["call_expression", "new_expression"];
static JS_IMPORT: &[&str] = &[
    "import_statement",
    "lexical_declaration",
    "export_statement",
    "import",
    "extends",
    "require",
];

// ==================== TYPESCRIPT ====================
static TS_FUNC: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
    "function_signature",
];
static TS_CLASS: &[&str] = &[
    "class_declaration",
    "class",
    "abstract_class_declaration",
    "enum_declaration",
    "interface_declaration",
    "type_alias_declaration",
    "internal_module",
];
// TSX/TS share module/call/import with JS.
static TS_MODULE: &[&str] = &["program"];
static TS_CALL: &[&str] = &["call_expression", "new_expression"];
static TS_IMPORT: &[&str] = &[
    "import_statement",
    "lexical_declaration",
    "export_statement",
    "import",
    "extends",
    "require",
];

// ==================== GO ====================
static GO_FUNC: &[&str] = &[
    "function_declaration",
    "method_declaration",
    "method_elem",
    "func_literal",
];
static GO_CLASS: &[&str] = &["type_spec", "type_alias", "type_declaration"];
static GO_MODULE: &[&str] = &["source_file"];
static GO_CALL: &[&str] = &["call_expression"];
static GO_IMPORT: &[&str] = &["import_declaration", "import"];

// ==================== RUST ====================
static RS_FUNC: &[&str] = &["function_item", "function_signature_item", "closure_expression"];
static RS_CLASS: &[&str] = &[
    "struct_item",
    "enum_item",
    "union_item",
    "trait_item",
    "type_item",
    "impl_item",
];
static RS_MODULE: &[&str] = &["source_file", "mod_item"];
static RS_CALL: &[&str] = &["call_expression", "macro_invocation"];
static RS_IMPORT: &[&str] = &["use_declaration", "extern_crate_declaration"];

// ==================== JAVA ====================
static JV_FUNC: &[&str] = &[
    "method_declaration",
    "constructor_declaration",
    "lambda_expression",
];
static JV_CLASS: &[&str] = &[
    "class_declaration",
    "interface_declaration",
    "enum_declaration",
    "annotation_type_declaration",
    "record_declaration",
    "module_declaration",
    "package_declaration",
];
static JV_MODULE: &[&str] = &["program"];
static JV_CALL: &[&str] = &["method_invocation", "object_creation_expression"];
static JV_IMPORT: &[&str] = &["import_declaration", "extends", "import"];

// ==================== C ====================
// The C grammar uses the cpp grammar's node-type names for declarations.
static C_FUNC: &[&str] = &["function_definition", "declaration"];
static C_CLASS: &[&str] = &[
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
    "type_definition",
];
static C_MODULE: &[&str] = &["translation_unit"];
static C_CALL: &[&str] = &["call_expression"];
static C_IMPORT: &[&str] = &["preproc_include"];

// ==================== C++ ====================
static CPP_FUNC: &[&str] = &[
    "function_definition",
    "declaration",
    "field_declaration",
    "template_declaration",
    "lambda_expression",
];
static CPP_CLASS: &[&str] = &[
    "class_specifier",
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
    "type_definition",
];
static CPP_MODULE: &[&str] = &[
    "translation_unit",
    "namespace_definition",
    "linkage_specification",
    "declaration",
];
static CPP_CALL: &[&str] = &[
    "call_expression",
    "field_expression",
    "subscript_expression",
    "new_expression",
    "delete_expression",
    "binary_expression",
    "unary_expression",
    "update_expression",
];
static CPP_IMPORT: &[&str] = &["preproc_include", "template_function", "declaration"];

// ==================== C# ====================
static CS_FUNC: &[&str] = &[
    "destructor_declaration",
    "local_function_statement",
    "function_pointer_type",
    "constructor_declaration",
    "anonymous_method_expression",
    "lambda_expression",
    "method_declaration",
];
static CS_CLASS: &[&str] = &[
    "class_declaration",
    "struct_declaration",
    "enum_declaration",
    "interface_declaration",
    "record_declaration",
    "type_declaration",
];
static CS_MODULE: &[&str] = &["compilation_unit"];
static CS_CALL: &[&str] = &["invocation_expression", "object_creation_expression"];
static CS_IMPORT: &[&str] = &[
    "using_directive",
    "namespace_use_declaration",
    "using_statement",
    "namespace_declaration",
];

/// Look up the spec for a grammar kind.
pub fn spec_for(kind: GrammarKind) -> LangSpec {
    match kind {
        GrammarKind::Python => LangSpec {
            kind,
            function_types: PY_FUNC,
            class_types: PY_CLASS,
            module_types: PY_MODULE,
            call_types: PY_CALL,
            import_types: PY_IMPORT,
        },
        GrammarKind::JavaScript => LangSpec {
            kind,
            function_types: JS_FUNC,
            class_types: JS_CLASS,
            module_types: JS_MODULE,
            call_types: JS_CALL,
            import_types: JS_IMPORT,
        },
        GrammarKind::TypeScript => LangSpec {
            kind,
            function_types: TS_FUNC,
            class_types: TS_CLASS,
            module_types: TS_MODULE,
            call_types: TS_CALL,
            import_types: TS_IMPORT,
        },
        GrammarKind::Tsx => LangSpec {
            kind,
            function_types: TS_FUNC,
            class_types: TS_CLASS,
            module_types: TS_MODULE,
            call_types: TS_CALL,
            import_types: TS_IMPORT,
        },
        GrammarKind::Go => LangSpec {
            kind,
            function_types: GO_FUNC,
            class_types: GO_CLASS,
            module_types: GO_MODULE,
            call_types: GO_CALL,
            import_types: GO_IMPORT,
        },
        GrammarKind::Rust => LangSpec {
            kind,
            function_types: RS_FUNC,
            class_types: RS_CLASS,
            module_types: RS_MODULE,
            call_types: RS_CALL,
            import_types: RS_IMPORT,
        },
        GrammarKind::Java => LangSpec {
            kind,
            function_types: JV_FUNC,
            class_types: JV_CLASS,
            module_types: JV_MODULE,
            call_types: JV_CALL,
            import_types: JV_IMPORT,
        },
        GrammarKind::C => LangSpec {
            kind,
            function_types: C_FUNC,
            class_types: C_CLASS,
            module_types: C_MODULE,
            call_types: C_CALL,
            import_types: C_IMPORT,
        },
        GrammarKind::Cpp => LangSpec {
            kind,
            function_types: CPP_FUNC,
            class_types: CPP_CLASS,
            module_types: CPP_MODULE,
            call_types: CPP_CALL,
            import_types: CPP_IMPORT,
        },
        GrammarKind::CSharp => LangSpec {
            kind,
            function_types: CS_FUNC,
            class_types: CS_CLASS,
            module_types: CS_MODULE,
            call_types: CS_CALL,
            import_types: CS_IMPORT,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kinds_have_specs() {
        for k in [
            GrammarKind::Python,
            GrammarKind::JavaScript,
            GrammarKind::TypeScript,
            GrammarKind::Tsx,
            GrammarKind::Go,
            GrammarKind::Rust,
            GrammarKind::Java,
            GrammarKind::C,
            GrammarKind::Cpp,
            GrammarKind::CSharp,
        ] {
            let s = spec_for(k);
            assert!(!s.function_types.is_empty());
            assert!(!s.class_types.is_empty());
            assert!(!s.module_types.is_empty());
            assert!(!s.call_types.is_empty());
        }
    }

    #[test]
    fn python_func_type_present() {
        let s = spec_for(GrammarKind::Python);
        assert!(s.function_types.contains(&"function_definition"));
        assert!(s.class_types.contains(&"class_definition"));
    }
}
