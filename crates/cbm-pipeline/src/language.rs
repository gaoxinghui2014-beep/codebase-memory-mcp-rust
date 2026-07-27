//! Language detection from filename/extension. Mirrors the relevant subset
//! of `src/discover/language.c`. Only the 11 languages this build supports
//! (Python, JavaScript, TypeScript, TSX, Java, Go, C, C++, C#, Rust) produce
//! a `Some`; other extensions map to `None` so the file is skipped (matching
//! the C build's "unknown language dropped" behavior).

/// Identifier for a supported source language. String value matches the
/// `language` column CBM stores in node properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Python,
    JavaScript,
    Jsx, // JSX is JS with embedded JSX; parsed with the JS grammar
    TypeScript,
    Tsx,
    Java,
    Go,
    C,
    Cpp,
    CSharp,
    Rust,
}

impl Language {
    /// Lowercase display name, matching the C build's per-language string.
    pub fn name(&self) -> &'static str {
        match self {
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::Jsx => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Tsx => "TypeScript",
            Language::Java => "Java",
            Language::Go => "Go",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::CSharp => "C#",
            Language::Rust => "Rust",
        }
    }

    /// The grammar kind used by the extractor to pick node-type tables.
    pub fn grammar_kind(&self) -> GrammarKind {
        match self {
            Language::Python => GrammarKind::Python,
            Language::JavaScript | Language::Jsx => GrammarKind::JavaScript,
            Language::TypeScript => GrammarKind::TypeScript,
            Language::Tsx => GrammarKind::Tsx,
            Language::Java => GrammarKind::Java,
            Language::Go => GrammarKind::Go,
            Language::C => GrammarKind::C,
            Language::Cpp => GrammarKind::Cpp,
            Language::CSharp => GrammarKind::CSharp,
            Language::Rust => GrammarKind::Rust,
        }
    }
}

/// Coarse grammar family — extractor node-type tables are keyed by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrammarKind {
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Java,
    Go,
    C,
    Cpp,
    CSharp,
    Rust,
}

/// Detect a language from a filename. Returns None for unsupported files.
///
/// Special filenames (no extension or a non-language extension) are handled
/// first (Dockerfile, Makefile), then extension lookup.
pub fn language_for_filename(filename: &str) -> Option<Language> {
    // Special filenames (case-sensitive base name match, like the C build).
    match filename {
        "Dockerfile" | "Containerfile" => return None, // not supported here
        _ => {}
    }

    // TSX must be checked before TS, JSX before JS — extension lookup.
    let ext = filename.rfind('.').map(|i| &filename[i..])?;
    // Lowercase the extension for ASCII-case-insensitive match (the C build
    // uses a case-insensitive comparison for extensions).
    let ext_lower = ext.to_ascii_lowercase();
    let ext_lower = ext_lower.as_str();
    match ext_lower {
        ".py" | ".pyi" | ".pyw" => Some(Language::Python),
        ".js" | ".mjs" | ".cjs" => Some(Language::JavaScript),
        ".jsx" => Some(Language::Jsx),
        ".ts" => Some(Language::TypeScript),
        ".tsx" => Some(Language::Tsx),
        ".mts" | ".cts" => Some(Language::TypeScript),
        ".java" => Some(Language::Java),
        ".go" => Some(Language::Go),
        ".c" | ".h" => Some(Language::C),
        ".cc" | ".cpp" | ".cxx" | ".hh" | ".hpp" | ".hxx" | ".ixx" | ".ccm"
        | ".cppm" => Some(Language::Cpp),
        ".cs" => Some(Language::CSharp),
        ".rs" => Some(Language::Rust),
        _ => None,
    }
}

/// True if the filename's extension is one we parse. Convenience wrapper.
pub fn is_supported(filename: &str) -> bool {
    language_for_filename(filename).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_extensions() {
        assert_eq!(
            language_for_filename("app.py"),
            Some(Language::Python)
        );
        assert_eq!(
            language_for_filename("index.tsx"),
            Some(Language::Tsx)
        );
        assert_eq!(
            language_for_filename("Main.java"),
            Some(Language::Java)
        );
        assert_eq!(
            language_for_filename("main.go"),
            Some(Language::Go)
        );
        assert_eq!(
            language_for_filename("util.c"),
            Some(Language::C)
        );
        assert_eq!(
            language_for_filename("util.h"),
            Some(Language::C)
        );
        assert_eq!(
            language_for_filename("widget.cpp"),
            Some(Language::Cpp)
        );
        assert_eq!(
            language_for_filename("Service.cs"),
            Some(Language::CSharp)
        );
        assert_eq!(
            language_for_filename("lib.rs"),
            Some(Language::Rust)
        );
    }

    #[test]
    fn tsx_before_ts() {
        // .tsx must not be misread as TypeScript
        assert_eq!(
            language_for_filename("Comp.tsx").unwrap(),
            Language::Tsx
        );
        assert_ne!(
            language_for_filename("Comp.tsx").unwrap(),
            Language::TypeScript
        );
    }

    #[test]
    fn unsupported_returns_none() {
        assert_eq!(language_for_filename("readme.md"), None);
        assert_eq!(language_for_filename("data.json"), None);
        assert_eq!(language_for_filename("image.png"), None);
    }
}
