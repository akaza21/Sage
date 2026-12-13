//! Segmented Markdown + inline Mermaid/SVG renderer extracted from `mermaid/card.rs`.

use gpui::{
    AnyElement, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::text::TextView;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::MarkdownSegment;
use super::card::{copy_toast, render_mermaid_card, render_svg_card};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Returns `true` when `segments` contain at least one fenced Mermaid or SVG block.
pub fn has_mermaid_blocks(segments: &[MarkdownSegment]) -> bool {
    segments
        .iter()
        .any(|s| matches!(s, MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_)))
}

/// Renders segmented Markdown prose + inline Mermaid/SVG diagram cards with optional copy footer.
pub fn render_markdown_with_mermaid(
    id_prefix: &str,
    segments: Vec<MarkdownSegment>,
    copy_source: Option<String>,
    hl: (bool, bool),
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let (is_match, is_active) = hl;
    let body = v_flex().w_full().gap(px(10.0)).when(is_match, |d| {
        let d = d.px(px(10.0)).py(px(8.0)).rounded(px(10.0));
        d.border_color(p.accent)
    });
    let body = body.when(is_active, |d| d.border_2());
    let mut body = body.when(is_match && !is_active, |d| d.border_1());

    for (idx, seg) in segments.into_iter().enumerate() {
        let child = match seg {
            MarkdownSegment::Prose(md) => {
                let id = SharedString::from(format!("{id_prefix}-p{idx}"));
                let tv = TextView::markdown(id, md).selectable(true);
                let d = div().w_full().text_size(px(14.0)).line_height(px(23.0));
                d.text_color(p.text_body).child(tv).into_any_element()
            }
            MarkdownSegment::Mermaid(src) => {
                render_mermaid_card(format!("{id_prefix}-m{idx}"), &src, state.clone(), p)
            }
            MarkdownSegment::Svg(src) => {
                render_svg_card(format!("{id_prefix}-s{idx}"), &src, state.clone(), p)
            }
        };
        body = body.child(child);
    }

    let mut wrap = v_flex().w_full().gap(px(6.0)).child(body);
    if let Some(full_text) = copy_source {
        let st_copy = state;
        let cid = SharedString::from(format!("{id_prefix}-copy-all"));
        let btn = Button::new(cid).icon(IconName::Copy).ghost();
        let btn = btn.xsmall().compact().tooltip("Copy response");
        let copy = btn.on_click(move |_, _, cx| {
            copy_toast(full_text.clone(), "Copied response", st_copy.clone(), cx);
        });
        wrap = wrap.child(h_flex().gap(px(6.0)).items_center().child(copy));
    }
    wrap.into_any_element()
}
