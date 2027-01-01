use gpui::{App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, px};
use gpui_component::h_flex;

use super::super::highlight::{
    highlighted_code, normalize_code_language, render_highlighted_code_list,
};
use super::ArtifactFile;

pub(super) struct CodeViewer(pub ArtifactFile);

impl RenderOnce for CodeViewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let file = self.0;
        let language = normalize_code_language(&file.language);
        let badge = match file.language.trim() {
            "" => "text".to_owned(),
            shown => shown.to_ascii_lowercase(),
        };
        let code = highlighted_code(&file.id, &file.text, language, window, cx);
        let facts = match code.lines.len() {
            count if code.truncated => format!("{count}+ lines"),
            1 => "1 line".to_owned(),
            count => format!("{count} lines"),
        };
        let exported = file.text.clone();
        let export = file.export_button("code", file_ext_for_lang(language), "code", move || {
            exported.as_bytes().to_vec()
        });
        let tools = h_flex()
            .gap(px(4.0))
            .child(file.copy_button("code", "Copy code", file.text.clone(), "Copied code"))
            .child(export.tooltip("Export source file"));
        let header = file.header(badge, facts, tools).bg(file.palette.subcard);
        let lines = render_highlighted_code_list(file.id.clone(), &code, Some(480.0), file.palette);
        file.card().overflow_hidden().child(header).child(lines)
    }
}

fn file_ext_for_lang(lang: &str) -> &'static str {
    match lang {
        "rust" => "rs",
        "typescript" => "ts",
        "tsx" => "tsx",
        "javascript" => "js",
        "jsx" => "jsx",
        "python" => "py",
        "json" => "json",
        "html" => "html",
        "css" => "css",
        "markdown" => "md",
        "bash" => "sh",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" => "yaml",
        "go" => "go",
        "c" => "c",
        "cpp" => "cpp",
        "java" => "java",
        "diff" => "diff",
        _ => "txt",
    }
}
