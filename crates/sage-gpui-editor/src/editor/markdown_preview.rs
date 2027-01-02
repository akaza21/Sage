//! Zed-style live Markdown Preview for Editor `.md` / `.markdown` / `.mdx` tabs.
//!
//! Renders calm `68ch`-measure Markdown via `gpui_component::text::TextView::markdown`
//! directly from the live `CodeDocument` rope (including unsaved edits), delegates fenced
//! Mermaid/SVG blocks through `EditorViewSlots::render_diagram` (preserving Layer 7 boundaries),
//! and blocks unsafe local/UNC/script URLs.

mod images;
mod links;

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{
    AnyElement, Entity, Overflow, ScrollHandle, SharedString, StyleRefinement, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::{TextView, TextViewStyle};
use gpui_component::{Sizable as _, v_flex};
use sage_domain::resource::ResourceRef;

use sage_gpui_core::mermaid_fence::{MarkdownSegment, split_mermaid_blocks};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use sage_gpui_core::ui::{render_calm_error_card, words};

use super::code_options::{LARGE_FILE_DISABLE_HIGHLIGHT_BYTES, LargeFileProfile};
use super::slots::{EditorDiagramRender, EditorDiagramSpec};
use images::markdown_preview_image;
pub use images::resolve_markdown_preview_image_target;
pub use links::{
    MarkdownPreviewLink, MarkdownShortcut, classify_markdown_preview_link, is_markdown_path,
    match_markdown_shortcut,
};

/// Calm reading measure (~68ch at body font size) for Markdown Preview.
const PREVIEW_MEASURE_PX: f32 = 640.0;

/// Maximum Markdown source byte size eligible for live Preview rendering.
pub const MARKDOWN_PREVIEW_MAX_BYTES: usize = LARGE_FILE_DISABLE_HIGHLIGHT_BYTES;

struct CachedPreviewSegments {
    revision: u64,
    is_empty: bool,
    segments: Arc<[MarkdownSegment]>,
}

/// Per-tab preview toggle, scroll handle, revision-keyed parse cache, and optional diagram slot.
pub(super) struct MarkdownPreviewState {
    pub(super) active: bool,
    pub(super) scroll: ScrollHandle,
    pub(super) render_diagram: Option<EditorDiagramRender>,
    cache: Option<CachedPreviewSegments>,
}

impl MarkdownPreviewState {
    pub(super) fn new(active: bool, render_diagram: Option<EditorDiagramRender>) -> Self {
        Self {
            active,
            scroll: ScrollHandle::new(),
            render_diagram,
            cache: None,
        }
    }

    fn segments_for(
        &mut self,
        revision: u64,
        source: impl FnOnce() -> String,
    ) -> (bool, Arc<[MarkdownSegment]>) {
        if let Some(hit) = &self.cache
            && hit.revision == revision
        {
            return (hit.is_empty, hit.segments.clone());
        }
        let text = source();
        let is_empty = text.trim().is_empty();
        let segments: Arc<[MarkdownSegment]> = if is_empty {
            Arc::from([])
        } else {
            Arc::from(split_mermaid_blocks(&text))
        };
        self.cache = Some(CachedPreviewSegments {
            revision,
            is_empty,
            segments: segments.clone(),
        });
        (is_empty, segments)
    }
}

/// Returns `true` when a Markdown buffer exceeds the live-preview safety bound.
pub fn is_markdown_too_large_for_preview(large_file: LargeFileProfile, bytes: usize) -> bool {
    large_file.plain_text || bytes > MARKDOWN_PREVIEW_MAX_BYTES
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
    project_id: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let check_file = active_file.clone();
    let click_file = active_file.clone();
    let img_file = active_file.clone();
    let img_project = project_id.to_owned();
    let img_state = state.clone();
    let click_state = state.clone();
    TextView::markdown(id, markdown)
        .selectable(true)
        .style(preview_text_view_style(palette))
        .image_source(move |url| {
            markdown_preview_image(
                url.to_string().into(),
                img_file.clone(),
                img_project.clone(),
                img_state.clone(),
            )
        })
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

fn hash_diagram_source(is_svg: bool, code: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    is_svg.hash(&mut hasher);
    code.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn render_markdown_if_active(
    view: &mut super::code_tab::CodeTabView,
    palette: SagePalette,
    cx: &gpui::Context<super::code_tab::CodeTabView>,
) -> Option<AnyElement> {
    let (tab_id, project_id, resource, revision, bytes, doc_large) = {
        let document = view.document.read(cx);
        if !view.md_preview.active || !is_markdown_path(&document.resource.relative_path) {
            return None;
        }
        (
            document.tab_id.clone(),
            document.project_id.clone(),
            document.resource.clone(),
            document.content_revision,
            document.text.len(),
            document.large_file,
        )
    };
    if is_markdown_too_large_for_preview(view.large_file, bytes)
        || is_markdown_too_large_for_preview(doc_large, bytes)
    {
        return Some(render_large_markdown_notice(palette, cx));
    }
    let doc = view.document.clone();
    let (is_empty, segments) = view
        .md_preview
        .segments_for(revision, || doc.read(cx).text.0.to_string());
    Some(render_markdown_preview(
        &tab_id,
        &project_id,
        is_empty,
        &segments,
        &resource,
        &view.md_preview,
        &view.state,
        palette,
    ))
}

fn render_large_markdown_notice(
    palette: SagePalette,
    cx: &gpui::Context<super::code_tab::CodeTabView>,
) -> AnyElement {
    let kb = MARKDOWN_PREVIEW_MAX_BYTES / 1024;
    let detail = format!(
        "This Markdown file exceeds the {kb} KiB live preview limit. Edit or inspect it in Code view."
    );
    let back = Button::new(("md-preview-large-code", cx.entity_id()))
        .debug_selector(|| "editor-md-large-switch-code".into())
        .small()
        .primary()
        .label("Switch to Code")
        .on_click(cx.listener(|this, _, window, cx| {
            this.md_preview.active = false;
            this.editor.update(cx, |ed, cx| ed.focus(window, cx));
            cx.emit(super::code_tab::CodeTabEvent::ExitMarkdownPreview);
            cx.notify();
        }));
    div()
        .debug_selector(|| "editor-markdown-preview-large".to_owned())
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .bg(palette.card)
        .child(
            v_flex()
                .w_full()
                .max_w(px(460.0))
                .gap_3()
                .items_start()
                .child(render_calm_error_card(
                    "Preview disabled for large file",
                    Some(detail.as_str()),
                    &palette,
                ))
                .child(back),
        )
        .into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "Markdown preview rendering inputs"
)]
fn render_markdown_preview(
    tab_id: &str,
    project_id: &str,
    is_empty: bool,
    segments: &[MarkdownSegment],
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
    let mut diagram_seen: HashMap<u64, usize> = HashMap::new();
    let body: Vec<AnyElement> = if is_empty {
        vec![
            words(13.0, palette.text_muted, "Empty Markdown document.")
                .py(px(8.0))
                .into_any_element(),
        ]
    } else {
        segments
            .iter()
            .enumerate()
            .map(|(index, segment)| match segment {
                MarkdownSegment::Prose(md) | MarkdownSegment::Drawing(md) => {
                    let seg_id = SharedString::from(format!("ed-md-{tab_id}-p-{index}"));
                    render_markdown_prose(
                        seg_id,
                        md.clone(),
                        active_file,
                        project_id,
                        state,
                        &palette,
                    )
                }
                MarkdownSegment::Mermaid(code) | MarkdownSegment::Svg(code) => {
                    let is_svg = matches!(segment, MarkdownSegment::Svg(_));
                    let hash = hash_diagram_source(is_svg, code);
                    let occ = {
                        let count = diagram_seen.entry(hash).or_insert(0);
                        let cur = *count;
                        *count += 1;
                        cur
                    };
                    let seg_id = SharedString::from(format!("ed-md-{tab_id}-{hash:016x}-{occ}"));
                    if let Some(render) = preview.render_diagram.as_ref() {
                        render(
                            EditorDiagramSpec {
                                id: seg_id.to_string(),
                                source: code.clone(),
                                is_svg,
                                title: title.to_owned(),
                            },
                            state.clone(),
                            &palette,
                        )
                    } else {
                        let fence = if is_svg { "svg" } else { "mermaid" };
                        render_markdown_prose(
                            seg_id,
                            format!("```{fence}\n{code}\n```"),
                            active_file,
                            project_id,
                            state,
                            &palette,
                        )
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
