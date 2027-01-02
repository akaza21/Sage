//! Zed-style live Markdown Preview for Editor `.md` / `.markdown` / `.mdx` tabs.
//!
//! Renders calm `68ch`-measure Markdown via `gpui_component::text::TextView::markdown`
//! directly from the live `CodeDocument` rope (including unsaved edits), delegates fenced
//! Mermaid/SVG blocks through `EditorViewSlots::render_diagram` (preserving Layer 7 boundaries),
//! and blocks unsafe local/UNC/script URLs.

use std::path::Path;

use gpui::{
    AnyElement, Entity, Keystroke, Overflow, ScrollHandle, SharedString, StyleRefinement, div,
    prelude::*, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::v_flex;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::mermaid_fence::{MarkdownSegment, split_mermaid_blocks};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use sage_gpui_core::ui::words;

use super::slots::{EditorDiagramRender, EditorDiagramSpec};

/// Calm reading measure (~68ch at body font size) for Markdown Preview.
const PREVIEW_MEASURE_PX: f32 = 640.0;

/// Keyboard shortcuts for Markdown Preview in Editor (never conflicts with `Ctrl+K` Quick Search).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownShortcut {
    /// `Ctrl+Shift+V` / `Cmd+Shift+V`: toggle in-place `Preview | Code`.
    TogglePreview,
    /// `Ctrl+Alt+V` / `Cmd+Alt+V`: open live Preview beside Code in the opposite Editor side.
    OpenPreviewBeside,
}

/// Safe classification of a link clicked inside Editor Markdown Preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownPreviewLink {
    ExternalWeb(String),
    ExternalMailto(String),
    Anchor(String),
    WorkspaceRelative(ResourceRef),
    Blocked,
}

/// Per-tab preview toggle, scroll handle, and optional diagram renderer.
pub(super) struct MarkdownPreviewState {
    pub(super) active: bool,
    pub(super) scroll: ScrollHandle,
    pub(super) render_diagram: Option<EditorDiagramRender>,
}

impl MarkdownPreviewState {
    pub(super) fn new(active: bool, render_diagram: Option<EditorDiagramRender>) -> Self {
        Self {
            active,
            scroll: ScrollHandle::new(),
            render_diagram,
        }
    }
}

/// Returns `true` for Markdown file paths (`.md`, `.markdown`, `.mdx`, case-insensitive).
pub fn is_markdown_path(relative_path: &str) -> bool {
    Path::new(relative_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("markdown")
                || ext.eq_ignore_ascii_case("mdx")
        })
}

/// Matches Editor Markdown Preview shortcuts (`Ctrl/Cmd+Shift+V` and `Ctrl/Cmd+Alt+V`).
/// Never intercepts `Ctrl/Cmd+K`.
pub fn match_markdown_shortcut(keystroke: &Keystroke) -> Option<MarkdownShortcut> {
    let mods = &keystroke.modifiers;
    let secondary = if cfg!(target_os = "macos") {
        mods.platform && !mods.control
    } else {
        mods.control && !mods.platform
    };
    if !secondary || !keystroke.key.eq_ignore_ascii_case("v") {
        return None;
    }
    match (mods.shift, mods.alt) {
        (true, false) => Some(MarkdownShortcut::TogglePreview),
        (false, true) => Some(MarkdownShortcut::OpenPreviewBeside),
        _ => None,
    }
}

/// Classifies a Markdown link target while strictly blocking `file://`, UNC paths,
/// absolute filesystem paths, script/data URIs, and `..` workspace root escapes.
pub fn classify_markdown_preview_link(
    raw_url: &str,
    active_file: &ResourceRef,
) -> MarkdownPreviewLink {
    let trimmed = raw_url.trim();
    let trimmed = trimmed
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(trimmed)
        .trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return MarkdownPreviewLink::Blocked;
    }
    if let Some(slug) = trimmed.strip_prefix('#') {
        return MarkdownPreviewLink::Anchor(slug.to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return MarkdownPreviewLink::ExternalWeb(trimmed.to_owned());
    }
    if lower.starts_with("mailto:") {
        return MarkdownPreviewLink::ExternalMailto(trimmed.to_owned());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.contains('\\') {
        return MarkdownPreviewLink::Blocked;
    }
    let before_delim = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if before_delim.contains(':') {
        return MarkdownPreviewLink::Blocked;
    }
    let path_only = trimmed.split(['?', '#']).next().unwrap_or("").trim();
    if path_only.is_empty() {
        return MarkdownPreviewLink::Blocked;
    }
    let mut parts: Vec<&str> = active_file
        .relative_path
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir)
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    for seg in path_only.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return MarkdownPreviewLink::Blocked;
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return MarkdownPreviewLink::Blocked;
    }
    MarkdownPreviewLink::WorkspaceRelative(ResourceRef {
        root_id: active_file.root_id.clone(),
        relative_path: parts.join("/"),
    })
}

fn preview_text_view_style(palette: &SagePalette) -> TextViewStyle {
    let code_block = StyleRefinement::default()
        .px(px(12.0))
        .py(px(10.0))
        .font_family(MONO_FONT_FAMILY)
        .bg(palette.subcard)
        .rounded(px(8.0));
    let mut table = StyleRefinement::default().pb(px(8.0));
    table.overflow.x = Some(Overflow::Scroll);
    TextViewStyle::default()
        .paragraph_gap(gpui::rems(0.75))
        .code_block(code_block)
        .table(table)
}

fn render_markdown_prose(
    id: SharedString,
    markdown: String,
    active_file: &ResourceRef,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let check_file = active_file.clone();
    let click_file = active_file.clone();
    let click_state = state.clone();
    TextView::markdown(id, markdown)
        .selectable(true)
        .style(preview_text_view_style(palette))
        .link(move |link, _| {
            let target = classify_markdown_preview_link(link.url.as_str(), &check_file);
            (!matches!(target, MarkdownPreviewLink::Blocked)).then(|| link.clone())
        })
        .on_link_click(move |url, _, _, cx| {
            match classify_markdown_preview_link(url.as_str(), &click_file) {
                MarkdownPreviewLink::ExternalWeb(web) => {
                    click_state.update(cx, |s, cx| {
                        let _ = s.open_or_focus_browser_url(web, cx);
                    });
                }
                MarkdownPreviewLink::ExternalMailto(mailto) => cx.open_url(&mailto),
                MarkdownPreviewLink::WorkspaceRelative(resource) => {
                    click_state.update(cx, |s, cx| s.open_file_tab(resource, cx));
                }
                MarkdownPreviewLink::Anchor(_) | MarkdownPreviewLink::Blocked => {}
            }
        })
        .into_any_element()
}

pub(super) fn render_markdown_if_active(
    view: &super::code_tab::CodeTabView,
    palette: SagePalette,
    cx: &gpui::Context<super::code_tab::CodeTabView>,
) -> Option<AnyElement> {
    let document = view.document.read(cx);
    if !view.md_preview.active || !is_markdown_path(&document.resource.relative_path) {
        return None;
    }
    let source = document.text.0.to_string();
    Some(render_markdown_preview(
        &document.tab_id,
        &source,
        &document.resource,
        &view.md_preview,
        &view.state,
        palette,
    ))
}

pub(super) fn render_markdown_preview(
    tab_id: &str,
    source: &str,
    active_file: &ResourceRef,
    preview: &MarkdownPreviewState,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> AnyElement {
    let title = active_file
        .relative_path
        .rsplit('/')
        .next()
        .unwrap_or("Markdown");
    let segments = split_mermaid_blocks(source);
    let body: Vec<AnyElement> = if source.trim().is_empty() {
        vec![
            words(13.0, palette.text_muted, "Empty Markdown document.")
                .py(px(8.0))
                .into_any_element(),
        ]
    } else {
        segments
            .into_iter()
            .enumerate()
            .map(|(index, segment)| {
                let seg_id = SharedString::from(format!("ed-md-{tab_id}-{index}"));
                match segment {
                    MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => {
                        render_markdown_prose(seg_id, md, active_file, state, &palette)
                    }
                    MarkdownSegment::Mermaid(code) => {
                        if let Some(render) = preview.render_diagram.as_ref() {
                            render(
                                EditorDiagramSpec {
                                    id: seg_id.to_string(),
                                    source: code,
                                    is_svg: false,
                                    title: title.to_owned(),
                                },
                                state.clone(),
                                &palette,
                            )
                        } else {
                            render_markdown_prose(
                                seg_id,
                                format!("```mermaid\n{code}\n```"),
                                active_file,
                                state,
                                &palette,
                            )
                        }
                    }
                    MarkdownSegment::Svg(code) => {
                        if let Some(render) = preview.render_diagram.as_ref() {
                            render(
                                EditorDiagramSpec {
                                    id: seg_id.to_string(),
                                    source: code,
                                    is_svg: true,
                                    title: title.to_owned(),
                                },
                                state.clone(),
                                &palette,
                            )
                        } else {
                            render_markdown_prose(
                                seg_id,
                                format!("```svg\n{code}\n```"),
                                active_file,
                                state,
                                &palette,
                            )
                        }
                    }
                }
            })
            .collect()
    };

    let column = v_flex()
        .w_full()
        .max_w(px(PREVIEW_MEASURE_PX))
        .mx_auto()
        .px(px(28.0))
        .py(px(24.0))
        .gap(px(12.0))
        .text_size(ui_px(14.5))
        .line_height(ui_px(24.0))
        .text_color(palette.text_body)
        .children(body);

    div()
        .debug_selector(|| "editor-markdown-preview".to_owned())
        .relative()
        .flex_1()
        .min_h_0()
        .size_full()
        .bg(palette.card)
        .child(
            v_flex()
                .id(SharedString::from(format!("ed-md-scroll-{tab_id}")))
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&preview.scroll)
                .child(column),
        )
        .child(Scrollbar::vertical(&preview.scroll))
        .into_any_element()
}
