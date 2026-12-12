//! Queued follow-up messages drawer (`C08`) and composer under-row status/access bar (`C18`).

use gpui::{
    Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::{ComposerPopover, ComposerView};
use crate::state::{QueuedPrompt, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct UnderRowProps<'a> {
    pub slot_tag: &'a str,
    pub active_turn: bool,
    pub is_draft: bool,
    pub project_name: String,
    pub branch_name: Option<String>,
    pub access_label: String,
    pub access_open: bool,
}

pub(super) fn render_queued_drawer(
    queued: &[QueuedPrompt],
    chat_id: Option<&str>,
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let mut drawer = v_flex()
        .mx(px(20.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded_tl(px(14.0))
        .rounded_tr(px(14.0))
        .bg(palette.subcard)
        .border_1()
        .border_b_0()
        .border_color(palette.hairline_strong)
        .child(
            h_flex()
                .h(px(22.0))
                .gap(px(6.0))
                .items_center()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Queued messages"),
                )
                .child("· Sends after the agent finishes"),
        );

    for item in queued {
        let qid = item.id;
        let send_st = state.clone();
        let del_st = state.clone();
        let cid1 = chat_id.map(str::to_owned);
        let cid2 = chat_id.map(str::to_owned);
        drawer = drawer.child(
            h_flex()
                .h(px(28.0))
                .gap(px(4.0))
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child(item.text.clone()),
                )
                .child(
                    Button::new(SharedString::from(format!("q-send-{slot_tag}-{qid}")))
                        .icon(IconName::ArrowUp)
                        .ghost()
                        .xsmall()
                        .compact()
                        .tooltip("Send now")
                        .on_click(move |_, _, cx| {
                            if let Some(cid) = cid1.as_deref() {
                                send_st.update(cx, |s, cx| {
                                    s.send_queued_now(cid, qid, cx);
                                });
                            }
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("q-del-{slot_tag}-{qid}")))
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .compact()
                        .tooltip("Delete")
                        .on_click(move |_, _, cx| {
                            if let Some(cid) = cid2.as_deref() {
                                del_st.update(cx, |s, cx| {
                                    s.remove_queued_prompt(cid, qid, cx);
                                });
                            }
                        }),
                ),
        );
    }
    drawer
}

pub(super) fn render_under_row(
    props: &UnderRowProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let hover = palette.row_hover;
    let acc_c = composer.clone();
    let active_turn = props.active_turn;
    let acc_border = if props.access_open {
        palette.accent
    } else {
        palette.hairline
    };

    h_flex()
        .min_h(px(30.0))
        .mt(px(8.0))
        .px(px(6.0))
        .gap(px(6.0))
        .items_center()
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .when(active_turn, |d| {
            d.child("Enter queues a follow-up while this turn runs")
        })
        .when(!active_turn && props.is_draft, |d| {
            d.child("Work in")
                .child(
                    h_flex()
                        .h(px(26.0))
                        .px(px(10.0))
                        .gap(px(5.0))
                        .rounded_full()
                        .bg(palette.fill_soft)
                        .border_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .text_color(palette.text_body)
                        .child(Icon::new(AssetIcon::Laptop).size(px(12.0)))
                        .child("This computer"),
                )
                .child(
                    h_flex()
                        .h(px(26.0))
                        .px(px(10.0))
                        .gap(px(5.0))
                        .rounded_full()
                        .bg(palette.fill_soft)
                        .border_1()
                        .border_color(palette.hairline)
                        .items_center()
                        .text_color(palette.text_body)
                        .child(Icon::new(IconName::Folder).size(px(12.0)))
                        .child(props.project_name.clone()),
                )
                .when_some(props.branch_name.clone(), |row, branch| {
                    row.child(
                        h_flex()
                            .h(px(26.0))
                            .px(px(10.0))
                            .gap(px(5.0))
                            .rounded_full()
                            .bg(palette.fill_soft)
                            .border_1()
                            .border_color(palette.hairline)
                            .items_center()
                            .text_color(palette.text_body)
                            .child(Icon::new(AssetIcon::GitBranch).size(px(12.0)))
                            .child(branch),
                    )
                })
        })
        .child(div().flex_1())
        .child(
            h_flex()
                .id(SharedString::from(format!(
                    "comp-access-{}",
                    props.slot_tag
                )))
                .h(px(28.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.fill_soft)
                .border_1()
                .border_color(acc_border)
                .text_color(palette.text_body)
                .when(active_turn, |b| b.opacity(0.45))
                .when(!active_turn, |b| {
                    b.cursor_pointer().hover(move |s| s.bg(hover))
                })
                .on_click(move |_, _, cx| {
                    if !active_turn {
                        acc_c.update(cx, |c, cx| {
                            c.toggle_popover(ComposerPopover::Access, cx);
                        });
                    }
                })
                .child(
                    Icon::new(AssetIcon::Shield)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                )
                .child(props.access_label.clone())
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(10.0))
                        .text_color(palette.text_muted),
                ),
        )
}
