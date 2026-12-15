//! Inline clickable Subagent delegation row rendered inside a parent transcript (`F2`).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_domain::harness::HarnessBrand;

use crate::agent::brand_color;
use crate::state::{SubagentTranscriptRequest, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct SubagentRowProps<'a> {
    pub id: String,
    pub parent_chat_id: Option<&'a str>,
    pub item_id: &'a str,
    pub child_thread_id: Option<&'a str>,
    pub role_label: &'a str,
    pub summary: &'a str,
    pub status_tag: Option<&'a str>,
    pub harness_id: Option<&'a str>,
    pub brand: Option<HarnessBrand>,
}

/// Renders an inline clickable subagent delegation row inside the parent transcript.
/// Inside a read-only subagent view (`parent_chat_id == None`), renders non-clickable (`U2`).
pub(super) fn render_subagent_row(
    props: &SubagentRowProps<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let brand_col = brand_color(props.brand, palette);
    let clickable = props.parent_chat_id.is_some() && props.child_thread_id.is_some();
    let st = state.clone();
    let pid = props.parent_chat_id.map(str::to_owned);
    let iid = props.item_id.to_owned();
    let cid = props.child_thread_id.map(str::to_owned);
    let role = props.role_label.to_owned();
    let hid = props.harness_id.map(str::to_owned);
    let brand = props.brand;
    let dbg_id = props.id.clone();

    h_flex()
        .id(SharedString::from(props.id.clone()))
        .debug_selector(move || dbg_id.clone())
        .h(px(28.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(7.0))
        .when(clickable, |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    if let (Some(parent), Some(child)) = (pid.clone(), cid.clone()) {
                        st.update(cx, |s, cx| {
                            s.open_subagent_transcript(
                                SubagentTranscriptRequest {
                                    parent_chat_id: parent,
                                    item_id: iid.clone(),
                                    child_thread_id: child,
                                    role_label: role.clone(),
                                    harness_id: hid.clone(),
                                    brand,
                                },
                                cx,
                            );
                        });
                    }
                })
        })
        .child(harness_brand_icon(props.brand, 13.0, brand_col))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child(format!("Subagent · {}", props.role_label)),
        )
        .when(!props.summary.trim().is_empty(), |r| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(props.summary.to_owned()),
            )
        })
        .when(props.summary.trim().is_empty(), |r| r.child(div().flex_1()))
        .when_some(props.status_tag, |r, tag| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(palette.text_dim)
                    .child(tag.to_owned()),
            )
        })
        .when(clickable, |r| {
            r.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_dim),
            )
        })
        .into_any_element()
}
