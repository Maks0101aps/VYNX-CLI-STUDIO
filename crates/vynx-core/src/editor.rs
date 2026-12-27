//! Lightweight multi-language code editor engine for VYNX Studio.
//!
//! Zero external crates: provides safe project file browsing, language
//! detection across 23 languages, external LSP server mapping, and instant
//! offline completions combining document symbols + language keywords/snippets.
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::VynxError;

const MAX_EDITOR_FILE_BYTES: u64 = 2 * 1024 * 1024;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".cache",
    ".idea",
];

/// Languages supported natively by VYNX's lightweight completion & LSP engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LanguageId {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    C,
    Cpp,
    CSharp,
    Java,
    Kotlin,
    Swift,
    Php,
    Ruby,
    Html,
    Css,
    Json,
    Toml,
    Yaml,
    Markdown,
    Sql,
    Shell,
    Slint,
    PlainText,
}

impl LanguageId {
    pub fn from_path(path: &Path) -> Self {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("rs") => Self::Rust,
            Some("ts" | "tsx" | "mts" | "cts") => Self::TypeScript,
            Some("js" | "jsx" | "mjs" | "cjs") => Self::JavaScript,
            Some("py" | "pyi") => Self::Python,
            Some("go") => Self::Go,
            Some("c" | "h") => Self::C,
            Some("cpp" | "cc" | "cxx" | "hpp" | "hh") => Self::Cpp,
            Some("cs") => Self::CSharp,
            Some("java") => Self::Java,
            Some("kt" | "kts") => Self::Kotlin,
            Some("swift") => Self::Swift,
            Some("php") => Self::Php,
            Some("rb") => Self::Ruby,
            Some("html" | "htm" | "xml" | "svg") => Self::Html,
            Some("css" | "scss" | "sass" | "less") => Self::Css,
            Some("json" | "jsonc") => Self::Json,
            Some("toml") => Self::Toml,
            Some("yml" | "yaml") => Self::Yaml,
            Some("md" | "mdx") => Self::Markdown,
            Some("sql") => Self::Sql,
            Some("sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd") => Self::Shell,
            Some("slint") => Self::Slint,
            _ => Self::PlainText,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript",
            Self::JavaScript => "JavaScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::CSharp => "C#",
            Self::Java => "Java",
            Self::Kotlin => "Kotlin",
            Self::Swift => "Swift",
            Self::Php => "PHP",
            Self::Ruby => "Ruby",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
            Self::Markdown => "Markdown",
            Self::Sql => "SQL",
            Self::Shell => "Shell",
            Self::Slint => "Slint",
            Self::PlainText => "Text",
        }
    }

    /// Standard external Language Server (LSP) executable and args, if applicable.
    pub const fn lsp_server(self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Self::Rust => Some(("rust-analyzer", &[])),
            Self::TypeScript | Self::JavaScript => {
                Some(("typescript-language-server", &["--stdio"]))
            }
            Self::Python => Some(("pyright-langserver", &["--stdio"])),
            Self::Go => Some(("gopls", &[])),
            Self::C | Self::Cpp => Some(("clangd", &[])),
            Self::CSharp => Some(("omnisharp", &["-lsp"])),
            Self::Java => Some(("jdtls", &[])),
            Self::Kotlin => Some(("kotlin-language-server", &[])),
            Self::Swift => Some(("sourcekit-lsp", &[])),
            Self::Php => Some(("intelephense", &["--stdio"])),
            Self::Ruby => Some(("solargraph", &["stdio"])),
            Self::Html => Some(("vscode-html-language-server", &["--stdio"])),
            Self::Css => Some(("vscode-css-language-server", &["--stdio"])),
            Self::Json => Some(("vscode-json-language-server", &["--stdio"])),
            Self::Toml => Some(("taplo", &["lsp", "stdio"])),
            Self::Yaml => Some(("yaml-language-server", &["--stdio"])),
            Self::Shell => Some(("bash-language-server", &["start"])),
            Self::Slint => Some(("slint-lsp", &[])),
            Self::Markdown | Self::Sql | Self::PlainText => None,
        }
    }

    pub const fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &[
                "pub", "fn", "async", "await", "let", "mut", "const", "struct", "enum", "impl",
                "trait", "match", "if", "else", "for", "while", "loop", "return", "use", "mod",
                "where", "Result", "Option", "Some", "None", "Ok", "Err", "String", "Vec", "Self",
                "self", "derive", "cfg", "test", "println!", "format!",
            ],
            Self::TypeScript | Self::JavaScript => &[
                "export",
                "import",
                "from",
                "const",
                "let",
                "function",
                "async",
                "await",
                "return",
                "interface",
                "type",
                "class",
                "extends",
                "implements",
                "new",
                "if",
                "else",
                "for",
                "while",
                "switch",
                "case",
                "try",
                "catch",
                "finally",
                "throw",
                "Promise",
                "Record",
                "Array",
                "console.log",
                "undefined",
                "null",
                "true",
                "false",
            ],
            Self::Python => &[
                "def",
                "async",
                "await",
                "class",
                "return",
                "import",
                "from",
                "as",
                "if",
                "elif",
                "else",
                "for",
                "in",
                "while",
                "with",
                "try",
                "except",
                "finally",
                "raise",
                "yield",
                "lambda",
                "pass",
                "None",
                "True",
                "False",
                "self",
                "print",
                "dataclass",
                "dict",
                "list",
                "Optional",
            ],
            Self::Go => &[
                "package",
                "import",
                "func",
                "type",
                "struct",
                "interface",
                "return",
                "if",
                "else",
                "for",
                "range",
                "switch",
                "case",
                "go",
                "defer",
                "chan",
                "select",
                "map",
                "make",
                "error",
                "nil",
                "string",
                "int",
                "bool",
                "fmt.Println",
                "context.Context",
            ],
            Self::C | Self::Cpp => &[
                "#include",
                "int",
                "void",
                "char",
                "bool",
                "double",
                "float",
                "const",
                "static",
                "struct",
                "class",
                "enum",
                "namespace",
                "template",
                "typename",
                "auto",
                "return",
                "if",
                "else",
                "for",
                "while",
                "switch",
                "case",
                "nullptr",
                "std::string",
                "std::vector",
                "std::unique_ptr",
            ],
            Self::CSharp => &[
                "using",
                "namespace",
                "public",
                "private",
                "internal",
                "class",
                "record",
                "struct",
                "interface",
                "async",
                "await",
                "Task",
                "void",
                "string",
                "var",
                "return",
                "if",
                "else",
                "foreach",
                "var",
                "null",
                "true",
                "false",
            ],
            Self::Java | Self::Kotlin => &[
                "package",
                "import",
                "public",
                "private",
                "class",
                "interface",
                "data",
                "fun",
                "val",
                "var",
                "void",
                "return",
                "if",
                "else",
                "for",
                "while",
                "when",
                "try",
                "catch",
                "null",
                "true",
                "false",
                "String",
                "List",
                "Map",
            ],
            Self::Swift => &[
                "import",
                "struct",
                "class",
                "enum",
                "protocol",
                "extension",
                "func",
                "async",
                "await",
                "let",
                "var",
                "guard",
                "if",
                "else",
                "switch",
                "case",
                "return",
                "nil",
            ],
            Self::Php => &[
                "<?php",
                "namespace",
                "use",
                "class",
                "function",
                "public",
                "private",
                "protected",
                "return",
                "if",
                "else",
                "foreach",
                "array",
                "null",
                "true",
                "false",
            ],
            Self::Ruby => &[
                "def", "end", "class", "module", "require", "if", "elsif", "else", "unless", "do",
                "return", "nil", "true", "false", "puts",
            ],
            Self::Html => &[
                "<!DOCTYPE html>",
                "<html>",
                "<head>",
                "<body>",
                "<div>",
                "<span>",
                "<section>",
                "<button>",
                "<input>",
                "<script>",
                "<style>",
                "<link>",
                "class=",
                "id=",
            ],
            Self::Css => &[
                "display:",
                "flex",
                "grid",
                "position:",
                "color:",
                "background:",
                "padding:",
                "margin:",
                "border-radius:",
                "font-size:",
                "gap:",
                "align-items:",
                "justify-content:",
                "@media",
            ],
            Self::Json => &["true", "false", "null"],
            Self::Toml => &[
                "[package]",
                "[dependencies]",
                "[workspace]",
                "version",
                "features",
            ],
            Self::Yaml => &[
                "name:", "on:", "jobs:", "steps:", "runs-on:", "uses:", "with:", "run:",
            ],
            Self::Sql => &[
                "SELECT",
                "FROM",
                "WHERE",
                "JOIN",
                "LEFT JOIN",
                "GROUP BY",
                "ORDER BY",
                "INSERT",
                "INTO",
                "VALUES",
                "UPDATE",
                "SET",
                "DELETE",
                "CREATE TABLE",
                "INDEX",
                "LIMIT",
            ],
            Self::Shell => &[
                "#!/usr/bin/env bash",
                "set -euo pipefail",
                "if",
                "then",
                "fi",
                "for",
                "do",
                "done",
                "echo",
                "export",
                "function",
                "local",
                "return",
            ],
            Self::Slint => &[
                "import",
                "export",
                "component",
                "inherits",
                "struct",
                "global",
                "in",
                "out",
                "in-out",
                "property",
                "callback",
                "VerticalLayout",
                "HorizontalLayout",
                "Rectangle",
                "Text",
                "TextInput",
                "ScrollView",
                "TouchArea",
                "animate",
                "for",
            ],
            Self::Markdown | Self::PlainText => &[],
        }
    }
}

/// Entry in the project file explorer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub relative_path: String,
    pub language: LanguageId,
    pub size_bytes: u64,
}

/// A single code completion suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub kind: &'static str,
}

fn collect_files(root: &Path, dir: &Path, limit: usize, out: &mut Vec<ProjectFile>) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        if out.len() >= limit {
            break;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if SKIP_DIRS.contains(&name) {
                continue;
            }
            collect_files(root, &path, limit, out);
        } else if path.is_file() {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > MAX_EDITOR_FILE_BYTES {
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let relative_path = rel.to_string_lossy().replace('\\', "/");
            out.push(ProjectFile {
                language: LanguageId::from_path(&path),
                relative_path,
                size_bytes: meta.len(),
            });
        }
    }
}

/// List editable text/code files under `root` (skipping build/vendor directories).
pub fn list_project_files(root: &Path, limit: usize) -> Vec<ProjectFile> {
    let mut out = Vec::new();
    collect_files(root, root, limit, &mut out);
    out
}

fn resolve_safe_path(root: &Path, relative: &str) -> Result<PathBuf, VynxError> {
    let trimmed = relative.trim();
    if trimmed.is_empty() {
        return Err(VynxError::message("file path cannot be empty"));
    }
    let rel = Path::new(trimmed);
    if rel.is_absolute()
        || !rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(VynxError::message(format!(
            "invalid relative file path '{relative}'"
        )));
    }
    Ok(root.join(rel))
}

/// Safely read a UTF-8 file inside `root`.
pub fn read_editor_file(root: &Path, relative: &str) -> Result<String, VynxError> {
    let path = resolve_safe_path(root, relative)?;
    let meta = fs::metadata(&path)
        .map_err(|e| VynxError::message(format!("cannot open {relative}: {e}")))?;
    if meta.len() > MAX_EDITOR_FILE_BYTES {
        return Err(VynxError::message(format!(
            "{relative} is too large to open in the built-in editor (> 2 MiB)"
        )));
    }
    let bytes = fs::read(&path)
        .map_err(|e| VynxError::message(format!("failed to read {relative}: {e}")))?;
    if bytes.iter().take(4096).any(|&b| b == 0) {
        return Err(VynxError::message(format!(
            "{relative} appears to be a binary file"
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| VynxError::message(format!("{relative} is not valid UTF-8 text")))
}

/// Safely write a UTF-8 file inside `root`.
pub fn write_editor_file(root: &Path, relative: &str, content: &str) -> Result<(), VynxError> {
    let path = resolve_safe_path(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, content)?;
    Ok(())
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | '!' | '#')
}

/// Trailing token prefix at the end of the editor text.
pub fn trailing_prefix(text: &str) -> &str {
    let start = text
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_ident_char(c))
        .last()
        .map(|(idx, _)| idx)
        .unwrap_or(text.len());
    &text[start..]
}

/// Produce instant smart completions combining document symbols + language keywords.
pub fn suggest_completions(language: LanguageId, text: &str, limit: usize) -> Vec<CompletionItem> {
    let prefix = trailing_prefix(text);
    let needle = prefix.to_ascii_lowercase();
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();

    // 1. Document symbols (identifiers already used in this file).
    if !needle.is_empty() {
        let mut doc_idents = BTreeSet::new();
        for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if token.len() >= 3
                && token != prefix
                && token.to_ascii_lowercase().starts_with(&needle)
            {
                doc_idents.insert(token);
            }
        }
        for ident in doc_idents {
            if items.len() >= limit {
                break;
            }
            if seen.insert(ident.to_string()) {
                items.push(CompletionItem {
                    label: ident.to_string(),
                    insert_text: ident.to_string(),
                    kind: "sym",
                });
            }
        }
    }

    // 2. Language keywords.
    for &kw in language.keywords() {
        if items.len() >= limit {
            break;
        }
        if (needle.is_empty() || kw.to_ascii_lowercase().starts_with(&needle))
            && kw != prefix
            && seen.insert(kw.to_string())
        {
            items.push(CompletionItem {
                label: kw.to_string(),
                insert_text: kw.to_string(),
                kind: "kw",
            });
        }
    }

    items
}

/// Apply a chosen completion to the end of `text` by replacing its trailing prefix.
pub fn apply_completion(text: &str, insert_text: &str) -> String {
    let prefix = trailing_prefix(text);
    let keep = text.len().saturating_sub(prefix.len());
    let mut out = String::with_capacity(keep + insert_text.len() + 1);
    out.push_str(&text[..keep]);
    out.push_str(insert_text);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_languages_and_suggests_symbols_and_keywords() {
        assert_eq!(
            LanguageId::from_path(Path::new("src/main.rs")),
            LanguageId::Rust
        );
        assert_eq!(
            LanguageId::from_path(Path::new("app.tsx")),
            LanguageId::TypeScript
        );
        assert_eq!(
            LanguageId::from_path(Path::new("main.py")),
            LanguageId::Python
        );
        assert_eq!(
            LanguageId::from_path(Path::new("ui.slint")),
            LanguageId::Slint
        );

        let src = "fn calculate_total() {}\nfn main() {\n    calc";
        let suggestions = suggest_completions(LanguageId::Rust, src, 8);
        assert_eq!(suggestions[0].label, "calculate_total");
        assert_eq!(suggestions[0].kind, "sym");
        let applied = apply_completion(src, &suggestions[0].insert_text);
        assert!(applied.ends_with("calculate_total"));
    }

    #[test]
    fn lists_reads_and_writes_project_files_safely() {
        let root = std::env::temp_dir().join(format!("vynx-editor-test-{}", crate::new_run_id()));
        write_editor_file(&root, "src/lib.rs", "pub fn hi() {}\n").unwrap();
        let files = list_project_files(&root, 100);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_path, "src/lib.rs");
        assert_eq!(files[0].language, LanguageId::Rust);
        assert_eq!(
            read_editor_file(&root, "src/lib.rs").unwrap(),
            "pub fn hi() {}\n"
        );
        assert!(read_editor_file(&root, "../outside.txt").is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
