//! Conflict recovery & revert banners, O(N) Git gutter computation,
//! and file-language helpers for `CodeTabView`.

use std::path::Path;

use gpui::{AnyElement, Context, Window, div, prelude::*, px, relative};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Editor;
use gpui_component::{Disableable as _, Sizable as _, h_flex};

use crate::agent::{render_calm_banner_strip, render_calm_error_card};
use crate::theme::SagePalette;

use super::code_document::SaveReason;
use super::code_options::CodeOptions;
use super::code_tab::CodeTabView;
use super::marks_lane::{LANE_WIDTH_PX, marks_lane};
use super::relative_numbers::{hidden_numbers, relative_numbers};

pub(super) fn render_code_body(
    view: &CodeTabView,
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> AnyElement {
    let document = view.document.read(cx);
    if let Some(err) = &document.load_error {
        div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .w_full()
                    .max_w(px(460.0))
                    .child(render_calm_error_card(
                        "Unable to open file",
                        Some(err.as_str()),
                        &palette,
                    )),
            )
            .into_any_element()
    } else if document.loading {
        div()
            .flex_1()
            .size_full()
            .bg(palette.card)
            .into_any_element()
    } else {
        let options = &view.options;
        let path = &document.resource.relative_path;
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        div()
            .debug_selector(|| "code-tab-editor-body".into())
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(palette.card)
            .pr(px(LANE_WIDTH_PX))
            .font_family(options.font_family.clone())
            .text_size(px(options.font_size))
            .line_height(options.line_height)
            .child(
                Editor::new(&view.editor)
                    .bordered(false)
                    .aria_label(name)
                    .font_family(options.font_family.clone())
                    .text_size(px(options.font_size))
                    .line_height(options.line_height)
                    .when(options.relative_numbers, |editor| {
                        editor.gutter_style(hidden_numbers())
                    })
                    .h(relative(1.0))
                    .w_full(),
            )
            .when(options.relative_numbers, |body| {
                body.child(relative_numbers(&view.editor, options.folding))
            })
            .child(marks_lane(palette, cx))
            .into_any_element()
    }
}

pub(super) fn render_conflict_banner(
    msg: String,
    can_overwrite: bool,
    saving: bool,
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    let actions = h_flex()
        .gap_1()
        .flex_shrink_0()
        .when(can_overwrite, |r| {
            r.child(
                Button::new(("code-overwrite-disk", eid))
                    .debug_selector(|| "code-overwrite-disk".into())
                    .xsmall()
                    .primary()
                    .disabled(saving)
                    .label(if saving {
                        "Overwriting…"
                    } else {
                        "Keep mine (Overwrite)"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.document
                            .update(cx, |document, cx| document.overwrite_on_conflict(cx));
                    })),
            )
        })
        .child(
            Button::new(("code-reload-disk", eid))
                .debug_selector(|| "code-reload-disk".into())
                .xsmall()
                .ghost()
                .disabled(saving)
                .label("Reload from disk")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.document
                        .update(cx, |document, cx| document.reload_from_disk(cx));
                })),
        )
        .into_any_element();
    render_calm_banner_strip(
        msg,
        palette.warning.opacity(0.30),
        palette.warning.opacity(0.90),
        actions,
        &palette,
    )
}

pub(super) fn render_deleted_banner(
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let write = Button::new(("code-write-again", cx.entity_id()))
        .debug_selector(|| "code-write-again".into())
        .xsmall()
        .ghost()
        .label("Write File Again")
        .on_click(cx.listener(|this, _, _, cx| {
            this.document
                .update(cx, |document, cx| document.save(SaveReason::Asked, cx));
        }));
    render_calm_banner_strip(
        "This file was deleted outside Sage. Its text is still here.".to_owned(),
        palette.warning.opacity(0.30),
        palette.warning.opacity(0.90),
        write.into_any_element(),
        &palette,
    )
}

pub(super) fn render_revert_confirm_banner(
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    let actions = h_flex()
        .gap_1()
        .flex_shrink_0()
        .child(
            Button::new(("code-revert-confirm", eid))
                .xsmall()
                .danger()
                .label("Discard & Revert")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.document
                        .update(cx, |document, cx| document.reload_from_disk(cx));
                })),
        )
        .child(
            Button::new(("code-revert-cancel", eid))
                .xsmall()
                .ghost()
                .label("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.document
                        .update(cx, |document, cx| document.ask_to_revert(false, cx));
                })),
        )
        .into_any_element();
    render_calm_banner_strip(
        "Discard unsaved edits and revert to disk?".to_owned(),
        palette.danger.opacity(0.28),
        palette.danger.opacity(0.85),
        actions,
        &palette,
    )
}

pub(super) fn infer_language(relative_path: &str) -> &'static str {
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

pub(super) const LANGUAGES: [(&str, &str); 15] = [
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

pub(super) fn language_name(language: &str) -> &'static str {
    let known = LANGUAGES.iter().find(|(known, _)| *known == language);
    known.map_or("Plain Text", |(_, name)| name)
}

pub(super) fn file_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn sync_editor_settings_and_line(
    view: &mut CodeTabView,
    window: &mut Window,
    cx: &mut Context<CodeTabView>,
) {
    let (loading, resource) = {
        let document = view.document.read(cx);
        (document.loading, document.resource.clone())
    };
    if !loading
        && let Some(line) = view.state.update(cx, |s, _| {
            let is_active = s.active_editor_side() == view.side;
            s.editor_pending_line
                .take_if(|(r, _)| is_active && *r == resource)
                .map(|(_, l)| l)
        })
    {
        match line {
            Some(line) => view.go_to_line(line, window, cx),
            None => view
                .editor
                .update(cx, |editor, cx| editor.focus(window, cx)),
        }
    }
    let document = view.document.read(cx);
    let revisions = (
        view.state.read(cx).editor_settings_revision,
        document.chosen.revision,
    );
    if view.applied_revisions == revisions {
        return;
    }
    view.applied_revisions = revisions;
    let language = document.language();
    let indent = document.chosen.indent;
    view.language = language;
    view.options = CodeOptions::read(&view.state.read(cx).editor_settings, cx);
    if let Some((size, spaces)) = indent {
        (view.options.tab_size, view.options.insert_spaces) = (size, spaces);
    }
    let options = view.options.clone();
    view.editor.update(cx, |editor, cx| {
        options.apply(editor, window, cx);
        editor.set_highlighter(language, cx);
    });
    view.apply_gutter_decorations(cx);
    view.mark_around_cursor_soon(cx);
}
