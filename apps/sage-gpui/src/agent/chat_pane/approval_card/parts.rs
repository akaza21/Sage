//! Option radio rows, write-in input row, and Skip/Submit footer for `approval_card`.

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::permissions::PermissionDecision;

use super::super::ChatPane;
use super::super::approval::{ApprovalOptionSpec, deny_and_send_alternative, resolve_permission};
use super::super::approval_ui::{
    render_kbd_badge, render_primary_submit_button, render_secondary_action_button,
};
use crate::state::{PermissionTarget, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct ApprovalOptionRowsProps<'a> {
    pub slot_tag: &'static str,
    pub item_id: &'a str,
    pub specs: &'a [ApprovalOptionSpec],
    pub active_idx: usize,
    pub write_in_active: bool,
    pub pane: &'a Entity<ChatPane>,
    pub alt_input: &'a Entity<InputState>,
    pub palette: &'a SagePalette,
}

pub(super) fn render_approval_option_rows(props: ApprovalOptionRowsProps<'_>) -> AnyElement {
    let mut rows = v_flex().flex_shrink_0().gap(px(4.0));
    for (idx, opt) in props.specs.iter().enumerate() {
        let is_sel = !props.write_in_active && idx == props.active_idx;
        let sel_pane = props.pane.clone();
        let sel_alt = props.alt_input.clone();
        let hover_bg = props.palette.row_hover;
        let dbg_sel = format!(
            "perm-opt-{}-{}",
            opt.suffix,
            if is_sel { "selected" } else { "idle" }
        );
        rows = rows.child(
            h_flex()
                .id(SharedString::from(format!(
                    "perm-{}-{}-{}",
                    props.slot_tag, props.item_id, opt.suffix
                )))
                .debug_selector(move || dbg_sel.clone())
                .min_h(px(32.0))
                .py(px(5.0))
                .px(px(10.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(if is_sel {
                    props.palette.accent.opacity(0.8)
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .when(is_sel, |d| d.bg(props.palette.accent_surface))
                .when(!is_sel, |d| d.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, win, cx| {
                    cx.stop_propagation();
                    sel_alt.update(cx, |inp, cx| {
                        if !inp.value().is_empty() {
                            inp.set_value("", win, cx);
                        }
                    });
                    sel_pane.update(cx, |this, cx| {
                        this.selected_approval_idx = idx;
                        cx.notify();
                    });
                })
                .child(render_radio_dot(is_sel, props.palette))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(13.0))
                        .text_color(props.palette.text_primary)
                        .child(opt.label.clone()),
                )
                .child(render_kbd_badge(opt.num, props.palette)),
        );
    }
    rows.into_any_element()
}

pub(super) fn render_write_in_row(
    alt_input: &Entity<InputState>,
    write_in_active: bool,
    write_in_num: String,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .debug_selector(move || {
            if write_in_active {
                "perm-writein-selected".into()
            } else {
                "perm-writein-idle".into()
            }
        })
        .flex_shrink_0()
        .gap(px(10.0))
        .px(px(10.0))
        .h(px(34.0))
        .items_center()
        .rounded(px(8.0))
        .bg(if write_in_active {
            palette.accent_surface
        } else {
            palette.card
        })
        .border_1()
        .border_color(if write_in_active {
            palette.accent.opacity(0.8)
        } else {
            palette.hairline
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(render_radio_dot(write_in_active, palette))
        .child(
            div().flex_1().min_w_0().child(
                Input::new(alt_input)
                    .appearance(false)
                    .bordered(false)
                    .xsmall(),
            ),
        )
        .child(render_kbd_badge(write_in_num, palette))
        .into_any_element()
}

pub(super) struct ApprovalActionsProps<'a> {
    pub slot_tag: &'static str,
    pub item_id: &'a str,
    pub in_flight: bool,
    pub wb: &'a Entity<WorkbenchState>,
    pub target: &'a PermissionTarget,
    pub alt_input: &'a Entity<InputState>,
    pub active_decision: PermissionDecision,
    pub palette: &'a SagePalette,
}

pub(super) fn render_approval_actions(props: ApprovalActionsProps<'_>) -> AnyElement {
    let (skip_st, skip_tgt) = (props.wb.clone(), props.target.clone());
    let (sub_st, sub_tgt, sub_inp) = (
        props.wb.clone(),
        props.target.clone(),
        props.alt_input.clone(),
    );
    let active_decision = props.active_decision;
    let slot_tag = props.slot_tag;
    let item_id = props.item_id;
    let palette = props.palette;

    h_flex()
        .debug_selector(|| "perm-actions".into())
        .flex_shrink_0()
        .justify_end()
        .gap(px(8.0))
        .pt(px(2.0))
        .child(if props.in_flight {
            div()
                .id(SharedString::from(format!(
                    "perm-skip-{slot_tag}-{item_id}"
                )))
                .h(px(28.0))
                .px(px(11.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(palette.hairline)
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.45)
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child("Skip")
                .into_any_element()
        } else {
            render_secondary_action_button(
                format!("perm-skip-{slot_tag}-{item_id}"),
                "Skip",
                palette,
                move |_, cx| {
                    resolve_permission(&skip_st, &skip_tgt, PermissionDecision::DENY, cx);
                },
            )
        })
        .child(if props.in_flight {
            crate::loading::render_sending_pill(
                SharedString::from(format!("perm-submit-{slot_tag}-{item_id}")),
                "perm-submit-sending",
                "Sending…",
                palette,
            )
        } else {
            render_primary_submit_button(
                format!("perm-submit-{slot_tag}-{item_id}"),
                "Submit",
                Some(AssetIcon::CornerDownLeft),
                palette,
                move |win, cx| {
                    if !sub_inp.read(cx).value().trim().is_empty() {
                        deny_and_send_alternative(&sub_st, &sub_tgt, &sub_inp, win, cx);
                    } else {
                        resolve_permission(&sub_st, &sub_tgt, active_decision.clone(), cx);
                    }
                },
            )
        })
        .into_any_element()
}

fn render_radio_dot(selected: bool, palette: &SagePalette) -> impl IntoElement {
    div()
        .size(px(14.0))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            palette.accent
        } else {
            palette.hairline_strong
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |r| {
            r.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
        })
}
