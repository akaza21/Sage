//! Conflict recovery & revert banners, O(N) Git gutter computation,
//! and file-language helpers for `CodeTabView`.

use std::path::Path;

use gpui::{AnyElement, App, Context, MouseMoveEvent, Window, div, prelude::*, px, relative};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Editor;
use gpui_component::{Disableable as _, Sizable as _, h_flex};

use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::NoticeTone;
use sage_gpui_core::ui::{render_calm_banner_strip, render_calm_error_card};

use super::code_document::{CodeDocument, SaveReason};
use super::code_options::{CodeOptions, MAX_SAFE_SINGLE_LINE_BYTES};
use super::code_tab::CodeTabView;
use super::found_indent::FoundIndent;
use super::markdown_preview::render_markdown_if_active;
use super::marks_lane::{LANE_WIDTH_PX, marks_lane};
use super::own_numbers::{hidden_numbers, own_numbers};
use super::symbols::lsp_bridge::answer_without_code_actions;

pub(super) fn gutter_selector(view: &CodeTabView, cx: &App) -> &'static str {
    let dirty = view
        .document
        .read(cx)
        .last_diff
        .as_ref()
        .is_some_and(|d| !d.hunks.is_empty());
    if dirty {
        "code-tab-gutter-dirty"
    } else {
        "code-tab-gutter-clean"
    }
}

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
                        "Could not open file",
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
    } else if let Some(preview) = render_markdown_if_active(view, palette, cx) {
        preview
    } else {
        let options = &view.options;
        let name = file_basename(&document.resource.relative_path).to_owned();
        let locked = document.display_override.clone();
        let has_own_numbers =
            options.line_numbers && (options.relative_numbers || locked.is_some());
        let readonly = document.read_only || view.large_file.chunked_single_line;
        div()
            .debug_selector(|| "code-tab-editor-body".into())
            .capture_action(answer_without_code_actions(&view.editor, &view.state))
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
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if event.modifiers.secondary(cx) && view.editor.read(cx).hover_popover().is_some() {
                    view.editor
                        .update(cx, |editor, cx| editor.clear_hover_state(cx));
                }
            }))
            .child(
                Editor::new(&view.editor)
                    .bordered(false)
                    .readonly(readonly)
                    .aria_label(name)
                    .font_family(options.font_family.clone())
                    .text_size(px(options.font_size))
                    .line_height(options.line_height)
                    .when(has_own_numbers, |editor| {
                        editor.gutter_style(hidden_numbers())
                    })
                    .h(relative(1.0))
                    .w_full(),
            )
            .when(has_own_numbers, |body| {
                body.child(own_numbers(&view.editor, options.folding, locked))
            })
            .child(marks_lane(palette, cx))
            .into_any_element()
    }
}

fn document_button(
    name: &'static str,
    label: &'static str,
    run: fn(&mut CodeDocument, &mut Context<CodeDocument>),
    cx: &Context<CodeTabView>,
) -> Button {
    Button::new((name, cx.entity_id()))
        .debug_selector(move || name.into())
        .xsmall()
        .ghost()
        .label(label)
        .on_click(cx.listener(move |this, _, _, cx| this.in_document(cx, run)))
}

pub(super) fn banner(
    words: &str,
    tone: NoticeTone,
    buttons: impl IntoIterator<Item = Button>,
    palette: SagePalette,
) -> AnyElement {
    let buttons = h_flex().gap_1().flex_shrink_0().children(buttons);
    render_calm_banner_strip(words.to_owned(), tone, buttons.into_any_element(), &palette)
}

pub(super) fn render_conflict_banner(
    is_gone: bool,
    saving: bool,
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> AnyElement {
    let words = if is_gone {
        "This file was deleted outside Sage. Your text is still here. Choose Keep mine to write the file again."
    } else {
        "File changed on disk since opened. Overwrite disk with your edits or Reload."
    };
    let overwrite = if saving {
        "Overwriting…"
    } else {
        "Keep mine (Overwrite)"
    };
    let keep = CodeDocument::overwrite_on_conflict;
    let reload = CodeDocument::reload_from_disk;
    let buttons = [
        document_button("code-overwrite-disk", overwrite, keep, cx).primary(),
        document_button("code-reload-disk", "Reload from disk", reload, cx),
    ];
    let buttons = buttons.map(|button| button.disabled(saving));
    banner(words, NoticeTone::Warning, buttons, palette)
}

pub(super) fn render_deleted_banner(palette: SagePalette, cx: &Context<CodeTabView>) -> AnyElement {
    let words = "This file was deleted outside Sage. Its text is still here.";
    let write = |document: &mut CodeDocument, cx: &mut Context<CodeDocument>| {
        document.save(SaveReason::Asked, cx);
    };
    let button = document_button("code-write-again", "Write File Again", write, cx);
    banner(words, NoticeTone::Warning, [button], palette)
}

fn render_unreadable_banner(
    reason: &str,
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> AnyElement {
    let end = if reason.ends_with('.') { "" } else { "." };
    let words =
        format!("This file changed outside Sage. {reason}{end} The text you see is the old one.");
    let save_as = |document: &mut CodeDocument, cx: &mut Context<CodeDocument>| {
        document.save_as(SaveReason::Asked, cx);
    };
    let buttons = [
        document_button("code-read-again", "Try Again", CodeDocument::read_again, cx),
        document_button("code-save-as", "Save As…", save_as, cx),
    ];
    banner(&words, NoticeTone::Warning, buttons, palette)
}

fn render_not_read_banner(palette: SagePalette, cx: &Context<CodeTabView>) -> AnyElement {
    let words = "Sage could not read this file again. The text you see may be old.";
    let again = document_button("code-read-again", "Try Again", CodeDocument::read_again, cx);
    banner(words, NoticeTone::Warning, [again], palette)
}

pub(super) fn render_revert_confirm_banner(
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> AnyElement {
    let words = "Discard unsaved edits and revert to disk?";
    let revert = CodeDocument::reload_from_disk;
    let cancel = |document: &mut CodeDocument, cx: &mut Context<CodeDocument>| {
        document.ask_to_revert(false, cx);
    };
    let buttons = [
        document_button("code-revert-confirm", "Discard & Revert", revert, cx).danger(),
        document_button("code-revert-cancel", "Cancel", cancel, cx),
    ];
    banner(words, NoticeTone::Warning, buttons, palette)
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

pub(super) fn follow_moved_file_view(
    view: &mut CodeTabView,
    pid: &str,
    to: &sage_domain::resource::ResourceRef,
    cx: &mut Context<CodeTabView>,
) {
    view.language = if !view.large_file.plain_text {
        view.document.read(cx).language()
    } else {
        "text"
    };
    view.editor
        .update(cx, |ed, cx| ed.set_highlighter(view.language, cx));
    view.path_bar =
        cx.new(|_| super::path_bar::PathBar::new(view.state.clone(), pid.to_owned(), to.clone()));
    view.show_symbol(cx);
    cx.notify();
}

pub(super) fn render_banners(
    view: &CodeTabView,
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> Vec<AnyElement> {
    let doc = view.document.read(cx);
    [
        doc.conflict.as_ref().map(|d| {
            render_conflict_banner(
                d.fingerprint == sage_editor::ABSENT_FINGERPRINT,
                doc.saving,
                palette,
                cx,
            )
        }),
        (doc.is_deleted && doc.conflict.is_none()).then(|| render_deleted_banner(palette, cx)),
        doc.unreadable
            .as_deref()
            .map(|reason| render_unreadable_banner(reason, palette, cx)),
        (doc.was_not_read && doc.unreadable.is_none()).then(|| render_not_read_banner(palette, cx)),
        doc.confirm_revert
            .then(|| render_revert_confirm_banner(palette, cx)),
        render_large_file_banner(view, palette, cx),
        doc.read_only.then(|| render_read_only_banner(palette)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn render_large_file_banner(
    view: &CodeTabView,
    palette: SagePalette,
    cx: &Context<CodeTabView>,
) -> Option<AnyElement> {
    if !view.large_file.plain_text {
        return None;
    }
    if !view.large_file.chunked_single_line {
        let words = "Large file: plain text — syntax highlighting and folding are disabled for responsiveness.";
        return Some(banner(words, NoticeTone::Info, [], palette));
    }
    let words = format!(
        "This file has lines over {} KiB. They are shown in pieces, and the file can only be read. Editing it may be slow.",
        MAX_SAFE_SINGLE_LINE_BYTES / 1024
    );
    let edit = (!view.document.read(cx).read_only).then(|| {
        Button::new(("code-edit-anyway", cx.entity_id()))
            .debug_selector(|| "code-edit-anyway".into())
            .xsmall()
            .ghost()
            .label("Edit Anyway")
            .on_click(cx.listener(|this, _, window, cx| this.edit_long_lines(window, cx)))
    });
    Some(banner(&words, NoticeTone::Info, edit, palette))
}

pub(super) fn render_read_only_banner(palette: SagePalette) -> AnyElement {
    render_calm_banner_strip(
        "Read-only external definition — edits are disabled.".to_owned(),
        NoticeTone::Info,
        gpui::Empty.into_any_element(),
        &palette,
    )
}

pub(super) fn sync_readonly(view: &mut CodeTabView, cx: &mut Context<CodeTabView>) {
    let ro = view.document.read(cx).read_only || view.large_file.chunked_single_line;
    let stamp = (ro, view.shown_load, view.synced_doc_revision);
    if view.applied_readonly != Some(stamp) {
        view.applied_readonly = Some(stamp);
        view.editor.update(cx, |ed, cx| ed.set_readonly(ro, cx));
    }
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
        && let Some(position) = view.state.update(cx, |s, _| {
            let is_active = s.active_editor_side() == view.side;
            s.editor_pending_line
                .take_if(|(r, _)| is_active && *r == resource)
                .map(|(_, position)| position)
        })
    {
        match position {
            Some(position) => view.go_to_match(position.into(), window, cx),
            None => view
                .editor
                .update(cx, |editor, cx| editor.focus(window, cx)),
        }
    }
    let document = view.document.read(cx);
    let revisions = (
        view.state.read(cx).editor_settings_revision,
        document.chosen.revision,
        document.long_lines_editable,
    );
    if view.applied_revisions == revisions {
        return;
    }
    view.applied_revisions = revisions;
    let large_plain = view.large_file.plain_text || document.large_file.plain_text;
    let language = if large_plain {
        "text"
    } else {
        document.language()
    };
    let (indent, found_indent) = (document.chosen.indent, document.chosen.found_indent);
    let wraps_long_lines = document.long_lines_editable;
    let changes_language = std::mem::replace(&mut view.language, language) != language;
    view.options = CodeOptions::read(&view.state.read(cx).editor_settings, cx);
    if large_plain {
        view.options.folding = false;
    }
    view.options.word_wrap |= wraps_long_lines;
    let options = &mut view.options;
    match (indent, found_indent) {
        (Some(chosen), _) => (options.tab_size, options.insert_spaces) = chosen,
        (None, Some(FoundIndent::Spaces(size))) => {
            (options.tab_size, options.insert_spaces) = (size, true);
        }
        (None, Some(FoundIndent::Tabs)) => options.insert_spaces = false,
        (None, None) => {}
    }
    let options = view.options.clone();
    view.editor.update(cx, |editor, cx| {
        options.apply(editor, window, cx);
        if changes_language {
            editor.set_highlighter(language, cx);
        }
    });
    view.apply_gutter_decorations(cx);
    view.mark_around_cursor_soon(cx);
}
