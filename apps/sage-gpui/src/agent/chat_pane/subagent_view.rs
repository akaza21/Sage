//! Inline clickable Subagent delegation row & full read-only Subagent transcript view
//! (`< Back` / `Esc`), driven by `AcpService::read_child_transcript`.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::codex_protocol::{ChildItem, ChildTextRole};
use sage_acp_protocol::intent::NormalizedPayload;
use sage_domain::harness::HarnessBrand;

use crate::agent::brand_color;
use crate::state::{SubagentTranscriptRequest, SubagentTranscriptView, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, harness_brand_icon};

pub(super) struct SubagentRowProps<'a> {
    pub id: String,
    pub parent_chat_id: Option<&'a str>,
    pub item_id: &'a str,
    pub child_thread_id: Option<&'a str>,
    pub role_label: &'a str,
    pub summary: &'a str,
    pub status_tag: Option<&'a str>,
    pub brand: Option<HarnessBrand>,
    pub model: Option<&'a str>,
}

/// Renders an inline clickable subagent delegation row inside the parent transcript.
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
    let brand = props.brand;
    let model = props.model.map(str::to_owned);

    h_flex()
        .id(SharedString::from(props.id.clone()))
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
                                    brand,
                                    model: model.clone(),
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

fn back_btn(
    id: &'static str,
    label: String,
    boxed: bool,
    state: Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = if boxed {
        palette.row_selected
    } else {
        palette.row_hover
    };
    h_flex()
        .id(id)
        .h(px(if boxed { 26.0 } else { 24.0 }))
        .px(px(if boxed { 10.0 } else { 6.0 }))
        .gap(px(5.0))
        .items_center()
        .rounded(px(if boxed { 7.0 } else { 6.0 }))
        .when(boxed, |d| {
            d.bg(palette.row_hover)
                .border_1()
                .border_color(palette.hairline)
        })
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.close_subagent_transcript(cx)))
        .child(
            Icon::new(IconName::ArrowLeft)
                .size(px(12.5))
                .text_color(palette.text_primary),
        )
        .child(
            div()
                .when(!boxed, |d| d.max_w(px(180.0)).truncate())
                .text_size(px(12.0))
                .text_color(palette.text_primary)
                .child(label),
        )
        .into_any_element()
}

/// Renders the full read-only subagent conversation transcript inside `ChatPane`.
pub(super) fn render_subagent_transcript_view(
    view: &SubagentTranscriptView,
    parent_title: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let brand_col = brand_color(view.brand, palette);

    let mut body = v_flex()
        .max_w(px(720.0))
        .w_full()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(24.0))
        .gap(px(14.0))
        .child(
            h_flex()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(7.0))
                .items_center()
                .rounded(px(9.0))
                .bg(palette.row_hover.opacity(0.6))
                .border_1()
                .border_color(palette.hairline)
                .child(back_btn(
                    "subagent-back-top",
                    parent_title.to_owned(),
                    false,
                    state.clone(),
                    palette,
                ))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_dim)
                        .child("/"),
                )
                .child(harness_brand_icon(view.brand, 13.0, brand_col))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(view.role_label.clone()),
                )
                .child(div().flex_1())
                .when_some(view.model.as_deref(), |r, m| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(palette.text_dim)
                            .child(m.to_owned()),
                    )
                }),
        );

    if view.loading {
        body = body.child(
            h_flex()
                .gap(px(8.0))
                .py(px(20.0))
                .items_center()
                .text_size(px(13.0))
                .text_color(palette.text_muted)
                .child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(14.0))
                        .text_color(palette.accent),
                )
                .child("Loading subagent transcript…"),
        );
    } else if let Some(err) = view.error.as_deref() {
        body = body.child(
            div()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(err.to_owned()),
        );
    } else if let Some(snap) = view.snapshot.as_ref() {
        let mut rendered = snap
            .turns
            .iter()
            .flat_map(|t| t.items.iter())
            .filter_map(|it| render_child_item(it, palette))
            .peekable();
        if rendered.peek().is_none() {
            body = body.child(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child("This subagent has no recorded turns yet."),
            );
        } else {
            body = body.children(rendered);
        }
        if snap.retention_limited {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Earlier subagent turns were trimmed to stay within retention bounds."),
            );
        }
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            v_flex()
                .id("subagent-transcript-scroll")
                .flex_1()
                .min_h_0()
                .items_center()
                .overflow_y_scrollbar()
                .child(body),
        )
        .child(
            h_flex()
                .h(px(44.0))
                .px(px(20.0))
                .gap(px(8.0))
                .items_center()
                .flex_shrink_0()
                .border_t_1()
                .border_color(palette.hairline)
                .child(
                    Icon::new(AssetIcon::Lock)
                        .size(px(13.0))
                        .text_color(palette.text_dim),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Subagent transcript · Read-only"),
                )
                .child(div().flex_1())
                .child(back_btn(
                    "subagent-back-foot",
                    format!("Back to {parent_title}"),
                    true,
                    state.clone(),
                    palette,
                )),
        )
        .into_any_element()
}

fn child_meta_row(icon: AssetIcon, text: String, mono: bool, palette: &SagePalette) -> AnyElement {
    let mut row = h_flex().gap(px(8.0)).pl(px(10.0)).py(px(3.0));
    row = if mono {
        row.border_l_1()
            .border_color(palette.hairline)
            .items_center()
    } else {
        row.border_l_2()
            .border_color(palette.hairline_strong)
            .items_start()
    };
    let mut label = div()
        .flex_1()
        .min_w_0()
        .text_size(px(12.0))
        .text_color(palette.text_muted);
    label = if mono {
        label.truncate().font_family(MONO_FONT_FAMILY)
    } else {
        label.line_height(px(18.0)).whitespace_normal()
    };
    row.child(
        Icon::new(icon)
            .size(px(12.5))
            .flex_shrink_0()
            .text_color(palette.text_muted),
    )
    .child(label.child(text))
    .into_any_element()
}

fn render_child_item(item: &ChildItem, palette: &SagePalette) -> Option<AnyElement> {
    match &item.payload {
        NormalizedPayload::Text { text, .. } => {
            let body = text.as_str().trim();
            if body.is_empty() {
                return None;
            }
            if item.role == Some(ChildTextRole::User) {
                Some(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .child(
                            div()
                                .max_w(relative(0.86))
                                .px(px(14.0))
                                .py(px(10.0))
                                .rounded(px(16.0))
                                .bg(palette.row_hover)
                                .text_size(px(13.5))
                                .line_height(px(21.0))
                                .text_color(palette.text_primary)
                                .whitespace_normal()
                                .child(body.to_owned()),
                        )
                        .into_any_element(),
                )
            } else {
                Some(
                    div()
                        .text_size(px(13.5))
                        .line_height(px(22.0))
                        .text_color(palette.text_body)
                        .whitespace_normal()
                        .child(body.to_owned())
                        .into_any_element(),
                )
            }
        }
        NormalizedPayload::ThoughtSummary { summary, .. } => Some(child_meta_row(
            AssetIcon::Brain,
            summary.as_str().to_owned(),
            false,
            palette,
        )),
        NormalizedPayload::ToolCall { label, .. } => Some(child_meta_row(
            AssetIcon::Wrench,
            label.as_str().to_owned(),
            true,
            palette,
        )),
        NormalizedPayload::Error { message, .. } => Some(
            div()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(palette.danger.opacity(0.12))
                .border_1()
                .border_color(palette.danger.opacity(0.35))
                .text_size(px(12.0))
                .text_color(palette.danger)
                .child(message.as_str().to_owned())
                .into_any_element(),
        ),
        _ => None,
    }
}
