//! Stacked Approval Card UI (`16px` radius `#131317`, pinned above Composer) with `ToolCategory`
//! icon, monospace detail box, numbered `1`–`3` radio options + `<kbd>` badges, write-in input,
//! and `Skip` / blue `Submit ↵` actions.

use gpui::{
    AnyElement, Entity, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*,
    px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::ToolCategory;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use super::approval::{
    PermissionTarget, build_approval_options_with_scopes, deny_and_send_alternative,
    resolve_permission,
};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

fn category_icon(category: ToolCategory) -> Icon {
    match category {
        ToolCategory::Execute => Icon::new(IconName::SquareTerminal),
        ToolCategory::Edit | ToolCategory::Delete | ToolCategory::Move => {
            Icon::new(AssetIcon::Pencil)
        }
        ToolCategory::Read | ToolCategory::Search | ToolCategory::ImageView => {
            Icon::new(IconName::FileText)
        }
        ToolCategory::WebSearch | ToolCategory::Fetch => Icon::new(IconName::Globe),
        _ => Icon::new(AssetIcon::ShieldCheck),
    }
}

pub(super) fn render_docked_approval_card(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    pending_count: usize,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let selected_idx = pane_ref.selected_approval_idx;
    let focus = &pane_ref.approval_focus;
    let alt_input = &pane_ref.approval_input;
    let wb = &pane_ref.state;
    let ItemContent::PermissionRequest {
        request_id,
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        accepts_deny_reason,
        category,
        user_input,
        ..
    } = &item.content
    else {
        return div().into_any_element();
    };
    let target = PermissionTarget {
        project_id: item.project_id.clone(),
        chat_id: item.chat_id.clone(),
        session_id: item.session_id.clone(),
        turn_id: item.turn_id.clone(),
        runtime_epoch: item.runtime_epoch,
        request_id: request_id.clone(),
        accepts_deny_reason: *accepts_deny_reason,
    };
    if let Some(req) = user_input.as_deref().filter(|r| !r.is_confirmation()) {
        let heading = if label.as_str().trim().is_empty() {
            "Question from agent".to_owned()
        } else {
            label.as_str().to_owned()
        };
        return super::question_card::render_docked_question_card(
            pane_ref,
            super::question_card::QuestionCardProps {
                item_id: item.id.as_str(),
                heading,
                req,
                target,
                pending_count,
            },
            pane,
            palette,
        );
    }
    let offered = offered_option_kinds.as_ref().map(|k| k.as_slice());
    let specs = build_approval_options_with_scopes(offered, always_allow_scopes.as_slice());
    let heading = if label.as_str().trim().is_empty() {
        "Allow this action?".to_owned()
    } else {
        label.as_str().to_owned()
    };

    let active_idx = selected_idx.min(specs.len() - 1);
    let active_decision = specs[active_idx].decision.clone();
    let item_id = item.id.as_str();
    let (click_focus, key_focus) = (focus.clone(), focus.clone());
    let (key_state, key_target, key_pane) = (wb.clone(), target.clone(), pane.clone());
    let (skip_st, skip_tgt) = (wb.clone(), target.clone());
    let (sub_st, sub_tgt, sub_inp) = (wb.clone(), target.clone(), alt_input.clone());
    let key_alt = alt_input.clone();
    let specs_len = specs.len();
    let key_dec_enter = active_decision.clone();
    let write_in_num = (specs_len + 1).to_string();
    let key_write_in = write_in_num.clone();

    let mut rows = v_flex().gap(px(4.0));
    for (idx, opt) in specs.iter().enumerate() {
        let is_sel = idx == active_idx;
        let sel_pane = pane.clone();
        let hover_bg = palette.row_hover;
        rows = rows.child(
            h_flex()
                .id(SharedString::from(format!(
                    "perm-{slot_tag}-{item_id}-{}",
                    opt.suffix
                )))
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(is_sel, |d| {
                    d.bg(palette.accent_surface)
                        .border_1()
                        .border_color(palette.accent)
                })
                .when(!is_sel, |d| d.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    sel_pane.update(cx, |this, cx| {
                        this.selected_approval_idx = idx;
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .size(px(14.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if is_sel {
                            palette.accent
                        } else {
                            palette.hairline_strong
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(is_sel, |r| {
                            r.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.0))
                        .text_color(palette.text_primary)
                        .child(opt.label.clone()),
                )
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(palette.fill_soft)
                        .border_1()
                        .border_color(palette.hairline)
                        .text_size(px(10.5))
                        .text_color(palette.text_muted)
                        .child(opt.num),
                ),
        );
    }

    v_flex()
        .id(SharedString::from(format!("approval-{slot_tag}-{item_id}")))
        .w_full()
        .max_w(px(768.0))
        .mx_auto()
        .px(px(20.0))
        .pb(px(4.0))
        .child(
            v_flex()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(16.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .shadow_md()
                .track_focus(focus)
                .on_mouse_down(MouseButton::Left, move |_, win, cx| {
                    win.focus(&click_focus, cx);
                })
                .on_key_down(move |ev: &KeyDownEvent, win, cx| {
                    if !key_focus.is_focused(win) || ev.is_held || ev.keystroke.modifiers.modified()
                    {
                        return;
                    }
                    match ev.keystroke.key.as_str() {
                        k if k == key_write_in.as_str() => {
                            cx.stop_propagation();
                            let fh = key_alt.focus_handle(cx);
                            win.focus(&fh, cx);
                        }
                        "1" | "2" | "3" | "4" | "5" | "6" => {
                            let idx = (ev.keystroke.key.as_bytes()[0] - b'1') as usize;
                            if idx < specs_len {
                                cx.stop_propagation();
                                key_pane.update(cx, |this, cx| {
                                    this.selected_approval_idx = idx;
                                    cx.notify();
                                });
                            }
                        }
                        "up" | "down" => {
                            let next = if ev.keystroke.key == "up" {
                                active_idx.saturating_sub(1)
                            } else {
                                (active_idx + 1).min(specs_len.saturating_sub(1))
                            };
                            cx.stop_propagation();
                            key_pane.update(cx, |this, cx| {
                                this.selected_approval_idx = next;
                                cx.notify();
                            });
                        }
                        "enter" => {
                            cx.stop_propagation();
                            if !key_alt.read(cx).value().trim().is_empty() {
                                deny_and_send_alternative(
                                    &key_state,
                                    &key_target,
                                    &key_alt,
                                    win,
                                    cx,
                                );
                            } else {
                                resolve_permission(
                                    &key_state,
                                    &key_target,
                                    key_dec_enter.clone(),
                                    cx,
                                );
                            }
                        }
                        _ => {}
                    }
                })
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            category_icon(*category)
                                .size(px(15.0))
                                .text_color(palette.accent_text),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(heading),
                        )
                        .when(pending_count > 1, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(palette.fill_soft)
                                    .border_1()
                                    .border_color(palette.hairline)
                                    .text_size(px(10.5))
                                    .text_color(palette.text_muted)
                                    .child(format!("1 of {pending_count}")),
                            )
                        }),
                )
                .when(!summary.as_str().is_empty(), |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("perm-sum-{slot_tag}-{item_id}")))
                            .w_full()
                            .min_w_0()
                            .px(px(10.0))
                            .py(px(8.0))
                            .max_h(px(140.0))
                            .overflow_y_scroll()
                            .rounded(px(8.0))
                            .bg(palette.card)
                            .border_1()
                            .border_color(palette.hairline)
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(palette.text_body)
                            .child(summary.as_str().to_owned()),
                    )
                })
                .child(rows)
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .h(px(34.0))
                        .items_center()
                        .rounded(px(8.0))
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.hairline)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(alt_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .xsmall(),
                            ),
                        )
                        .child(
                            div()
                                .px(px(5.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(palette.fill_soft)
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(write_in_num),
                        ),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.0))
                        .pt(px(2.0))
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "perm-skip-{slot_tag}-{item_id}"
                                )))
                                .h(px(28.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .text_color(palette.text_secondary)
                                .hover(|s| s.bg(palette.row_hover))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    resolve_permission(
                                        &skip_st,
                                        &skip_tgt,
                                        PermissionDecision::DENY,
                                        cx,
                                    );
                                })
                                .child("Skip"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "perm-submit-{slot_tag}-{item_id}"
                                )))
                                .h(px(28.0))
                                .px(px(14.0))
                                .rounded(px(8.0))
                                .bg(palette.accent)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_inverse)
                                .on_click(move |_, win, cx| {
                                    cx.stop_propagation();
                                    if !sub_inp.read(cx).value().trim().is_empty() {
                                        deny_and_send_alternative(
                                            &sub_st, &sub_tgt, &sub_inp, win, cx,
                                        );
                                    } else {
                                        resolve_permission(
                                            &sub_st,
                                            &sub_tgt,
                                            active_decision.clone(),
                                            cx,
                                        );
                                    }
                                })
                                .child("Submit ↵"),
                        ),
                ),
        )
        .into_any_element()
}
