use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, Pixels, Point, Role, SharedString, WeakEntity, Window,
    prelude::*, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::{
    SpatialAnchor, StructuredArtifactAnchor, format_anchor_badge, format_line_anchor,
    format_node_anchor, format_widget_anchor, format_widget_anchor_json, parse_structured_anchor,
};

use crate::agent::chat_pane::annotations::point_in_pane;
use crate::agent::chat_pane::selectable_md::{
    AnnotationMarks, SelectableMarkdown, SelectionCaptureCallback, SelectionScope,
};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};
use sage_gpui_diagrams::mermaid::DiagramNodeAnnotate;
use sage_gpui_diagrams::widgets::{AnnotatedWidgetBlock, WidgetAnnotationHooks, WidgetBlockHit};

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

pub(super) struct MarkdownBlockHit {
    pub(super) start_line: usize,
    pub(super) excerpt: String,
    pub(super) position: Point<Pixels>,
}

impl AgentRightPane {
    pub(super) fn open_spatial_artifact_comment(
        &mut self,
        art: &ChatArtifact,
        active_version: u32,
        spatial: SpatialAnchor,
        screen_point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(screen_point, self.artifact_annotations.preview_bounds.get());
        let label = spatial.format_label();
        let quote = format!("Image {} {label}", spatial.kind_str());
        let anchor_label = format!("v{} · {label}", active_version.max(1));
        let spatial_meta = spatial
            .to_json_string()
            .ok()
            .map(|json| (spatial.kind_str().to_owned(), json));
        let place_key = spatial_meta
            .as_ref()
            .map(|(k, j)| format!("{k}\0{j}"))
            .unwrap_or_else(|| format!("{}\0{label}", spatial.kind_str()));
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label, place_key, pos),
            spatial_meta,
            window,
            cx,
        );
    }

    pub(super) fn open_diagram_node_comment(
        &mut self,
        hit: DiagramNodeAnnotate,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let quote = if hit.label.trim().is_empty() {
            hit.node_id.clone()
        } else {
            hit.label
        };
        let anchor_label = format_node_anchor(&hit.node_id);
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label.clone(), anchor_label, pos),
            None,
            window,
            cx,
        );
    }

    pub(super) fn open_widget_block_comment(
        &mut self,
        hit: WidgetBlockHit,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let label = (!hit.label.trim().is_empty()).then_some(hit.label.as_str());
        let anchor_label = format_widget_anchor(hit.block_kind, &hit.path, label);
        let anchor_json = format_widget_anchor_json(hit.block_kind, &hit.path, label);
        let quote = if hit.quote.trim().is_empty() {
            format_anchor_badge(&anchor_label)
        } else {
            hit.quote
        };
        let place_key = format!("widget\0{}", hit.path);
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label, place_key, pos),
            Some(("widget".to_owned(), anchor_json)),
            window,
            cx,
        );
    }

    pub(super) fn open_markdown_block_comment(
        &mut self,
        hit: MarkdownBlockHit,
        art: &ChatArtifact,
        active_version: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = hit.start_line.max(1);
        let pos = point_in_pane(hit.position, self.artifact_annotations.preview_bounds.get());
        let anchor_label = format_line_anchor(line, false);
        let quote = if hit.excerpt.trim().is_empty() {
            format!("Line {line}")
        } else {
            hit.excerpt
        };
        let place_key = format!("line\0new\0{line}");
        let spatial_meta = Some((
            "line".to_owned(),
            format!(r#"{{"line":{line},"side":"new"}}"#),
        ));
        self.open_comment_composer(
            art,
            active_version,
            (quote, anchor_label, place_key, pos),
            spatial_meta,
            window,
            cx,
        );
    }

    pub(super) fn widget_annotation_hooks(
        &self,
        sel: &ChatArtifact,
        active_version: u32,
        text_marks: AnnotationMarks,
        on_selection: SelectionCaptureCallback,
        cx: &Context<Self>,
    ) -> WidgetAnnotationHooks {
        let annotated_blocks: Vec<AnnotatedWidgetBlock> = self
            .artifact_annotations
            .store
            .open_notes_for(&sel.id)
            .into_iter()
            .filter_map(|note| match parse_structured_anchor(&note.anchor) {
                Some(StructuredArtifactAnchor::Widget { path, .. }) => Some(AnnotatedWidgetBlock {
                    id: note.id,
                    path,
                    comment: note.comment,
                }),
                _ => None,
            })
            .collect();
        let (ent_add, ent_focus, art) = (
            cx.entity().downgrade(),
            cx.entity().downgrade(),
            sel.clone(),
        );
        WidgetAnnotationHooks {
            annotated_blocks: Arc::new(annotated_blocks),
            text_marks,
            scroll: self.reading.scroll.clone(),
            on_selection,
            on_annotate_block: Rc::new(move |hit, window, cx| {
                let _ = ent_add.update(cx, |pane, cx| {
                    pane.open_widget_block_comment(hit, &art, active_version, window, cx);
                });
            }),
            on_focus: Rc::new(move |id, _, cx| {
                let _ = ent_focus.update(cx, |pane, cx| pane.focus_artifact_annotation(&id, cx));
            }),
            render_markdown: Rc::new(|id, markdown, scroll, part_marks, on_selection| {
                SelectableMarkdown::new(id, markdown, SelectionScope::ArtifactPane)
                    .reveal_in(scroll)
                    .on_selection_change(on_selection)
                    .annotation_marks(part_marks)
                    .into_any_element()
            }),
        }
    }
}

pub(super) struct MarkdownGutterRow<'a> {
    pub(super) sel: &'a ChatArtifact,
    pub(super) active_version: u32,
    pub(super) start_line: usize,
    pub(super) excerpt: String,
    pub(super) group: SharedString,
    pub(super) first_note_id: Option<String>,
    pub(super) note_count: usize,
    pub(super) pane_ent: WeakEntity<AgentRightPane>,
    pub(super) p: SagePalette,
}

pub(super) fn render_markdown_gutter_col(row: MarkdownGutterRow<'_>) -> AnyElement {
    let MarkdownGutterRow {
        sel,
        active_version,
        start_line,
        excerpt,
        group,
        first_note_id,
        note_count,
        pane_ent,
        p,
    } = row;
    let note_pill = first_note_id.map(|note_id| {
        let ent = pane_ent.clone();
        h_flex()
            .id(SharedString::from(format!(
                "rp-md-gutter-note-{}-{start_line}",
                sel.id
            )))
            .debug_selector(move || format!("rp-md-gutter-note-{start_line}"))
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "View {note_count} block comments"
            )))
            .h(px(16.0))
            .min_w(px(16.0))
            .px(px(4.0))
            .justify_center()
            .items_center()
            .rounded(px(99.0))
            .bg(p.accent_surface)
            .text_size(ui_px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.accent_text)
            .cursor_pointer()
            .hover(move |s| s.bg(p.accent).text_color(p.text_inverse))
            .tooltip(|w, cx| Tooltip::new("View block comments").build(w, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = ent.update(cx, |pane, cx| {
                    pane.focus_artifact_annotation(&note_id, cx);
                });
            })
            .child(note_count.to_string())
    });
    let art = sel.clone();
    let add_btn = h_flex()
        .id(SharedString::from(format!(
            "rp-md-gutter-add-{}-{start_line}",
            sel.id
        )))
        .debug_selector(move || format!("rp-md-gutter-add-{start_line}"))
        .role(Role::Button)
        .aria_label(SharedString::from("Comment on this block"))
        .size(px(16.0))
        .justify_center()
        .items_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .opacity(0.0)
        .group_hover(group, |s| s.opacity(1.0))
        .hover(move |s| s.bg(p.row_hover))
        .tooltip(|w, cx| Tooltip::new("Comment on this block").build(w, cx))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            let hit = MarkdownBlockHit {
                start_line,
                excerpt: excerpt.clone(),
                position: ev.position(),
            };
            let _ = pane_ent.update(cx, |pane, cx| {
                pane.open_markdown_block_comment(hit, &art, active_version, window, cx);
            });
        })
        .child(tinted_icon(AssetIcon::Plus, 11.0, p.text_dim));
    h_flex()
        .w(px(38.0))
        .flex_shrink_0()
        .justify_end()
        .items_center()
        .gap(px(2.0))
        .pr(px(2.0))
        .pt(px(3.0))
        .children(note_pill)
        .child(add_btn)
        .into_any_element()
}

pub(super) fn render_writing_banner(
    sel: &ChatArtifact,
    is_patch: bool,
    p: &SagePalette,
) -> AnyElement {
    let status = if is_patch {
        "Applying patch…".to_owned()
    } else if sel.version_count >= 2 || sel.version >= 2 {
        format!("Updating artifact (v{})…", sel.version.max(2))
    } else {
        "Writing artifact…".to_owned()
    };
    h_flex()
        .id(SharedString::from(format!(
            "rp-artifact-writing-banner-{}",
            sel.id
        )))
        .debug_selector(|| "rp-artifact-writing-banner".into())
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(loading_line(
            format!("rp-art-writing-spin-{}", sel.id),
            status,
            p,
        ))
        .child(words(
            11.0,
            p.text_dim,
            "Live preview — comments and editing unlock when finished.",
        ))
        .into_any_element()
}

pub(super) fn render_writing_empty_placeholder(p: &SagePalette) -> AnyElement {
    v_flex()
        .debug_selector(|| "rp-artifact-writing-empty".into())
        .w_full()
        .px(px(14.0))
        .py(px(20.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(words(12.0, p.text_muted, "Waiting for initial content…"))
        .into_any_element()
}
