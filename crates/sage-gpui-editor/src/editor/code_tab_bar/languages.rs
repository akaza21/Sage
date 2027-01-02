//! File-extension language inference and display names for `CodeTabView`.

use std::path::Path;

pub(in crate::editor) fn infer_language(relative_path: &str) -> &'static str {
    let ext = Path::new(relative_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => "rust",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("json" | "jsonc") => "json",
        Some("toml") => "toml",
        Some("md" | "mdx" | "markdown") => "markdown",
        Some("css" | "scss") => "css",
        Some("html" | "htm" | "xml" | "svg") => "html",
        Some("py" | "pyi") => "python",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("yml" | "yaml") => "yaml",
        Some("go") => "go",
        Some("sql") => "sql",
        _ => "text",
    }
}

pub(in crate::editor) const LANGUAGES: [(&str, &str); 15] = [
    ("css", "CSS"),
    ("go", "Go"),
    ("html", "HTML"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("markdown", "Markdown"),
    ("text", "Plain Text"),
    ("python", "Python"),
    ("rust", "Rust"),
    ("bash", "Shell Script"),
    ("sql", "SQL"),
    ("toml", "TOML"),
    ("tsx", "TypeScript JSX"),
    ("typescript", "TypeScript"),
    ("yaml", "YAML"),
];

pub(in crate::editor) fn language_name(language: &str) -> &'static str {
    let known = LANGUAGES.iter().find(|(known, _)| *known == language);
    known.map_or("Plain Text", |(_, name)| name)
}

pub(in crate::editor) fn file_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
