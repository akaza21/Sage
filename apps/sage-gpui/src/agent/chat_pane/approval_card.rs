//! Stacked Approval Card UI (`#1A1A1B` Linear Charcoal card pinned above Composer) with
//! semantic `ToolCategory` icon, monospace detail box, numbered `1`–`3` radio options + `<kbd>`
//! badges, write-in input, and Linear `Skip` / `Submit` actions.

use gpui::{
    AnyElement, App, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use super::approval::{
    PermissionTarget, build_approval_options_for_request, deny_and_send_alternative,
    is_hidden_command_summary, is_plan_approval_card, resolve_permission,
};
use super::approval_ui::{
    render_kbd_badge, render_primary_submit_button, render_secondary_action_button,
};
use super::plan_card::{render_approval_header, render_approval_summary_body};
use crate::theme::SagePalette;

pub(super) fn render_docked_approval_card(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    pending_count: usize,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    cx: &App,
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
        is_plan_approval,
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
    let specs = build_approval_options_for_request(
        offered,
        always_allow_scopes.as_slice(),
        *is_plan_approval,
    );
    let is_plan = is_plan_approval_card(*is_plan_approval, summary.as_str());
    let is_hidden_cmd = is_hidden_command_summary(summary.as_str());
    let write_in_active = !alt_input.read(cx).value().trim().is_empty();
    let in_flight = wb
        .read(cx)
        .permissions_in_flight
        .contains(target.request_id.as_str());
    let heading = if is_plan {
        "Review plan".to_owned()
    } else if label.as_str().trim().is_empty() {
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
        let is_sel = !write_in_active && idx == active_idx;
        let sel_pane = pane.clone();
        let sel_alt = alt_input.clone();
        let hover_bg = palette.row_hover;
        let dbg_sel = format!(
            "perm-opt-{}-{}",
            opt.suffix,
            if is_sel { "selected" } else { "idle" }
        );
        rows = rows.child(
            h_flex()
                .id(SharedString::from(format!(
                    "perm-{slot_tag}-{item_id}-{}",
                    opt.suffix
                )))
                .debug_selector(move || dbg_sel.clone())
                .h(px(32.0))
                .px(px(10.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(if is_sel {
                    palette.accent.opacity(0.8)
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .when(is_sel, |d| d.bg(palette.accent_surface))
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
                .child(render_kbd_badge(opt.num, palette)),
        );
    }

    v_flex()
        .id(SharedString::from(format!("approval-{slot_tag}-{item_id}")))
        .debug_selector(move || {
            if is_plan {
                "perm-card-plan"
            } else {
                "perm-card-generic"
            }
            .into()
        })
        .w_full()
        .max_w(px(768.0))
        .mx_auto()
        .px(px(20.0))
        .pb(px(4.0))
        .child(
            v_flex()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(12.0))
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
                        "1" | "2" | "3" | "4" | "5" | "6" | "up" | "down" => {
                            let next = match ev.keystroke.key.as_str() {
                                "up" => Some(active_idx.saturating_sub(1)),
                                "down" => Some((active_idx + 1).min(specs_len.saturating_sub(1))),
                                k => Some((k.as_bytes()[0] - b'1') as usize)
                                    .filter(|&i| i < specs_len),
                            };
                            if let Some(idx) = next {
                                cx.stop_propagation();
                                key_alt.update(cx, |inp, cx| {
                                    if !inp.value().is_empty() {
                                        inp.set_value("", win, cx);
                                    }
                                });
                                key_pane.update(cx, |this, cx| {
                                    this.selected_approval_idx = idx;
                                    cx.notify();
                                });
                            }
                        }
                        "enter" if !in_flight => {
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
                .child(render_approval_header(
                    *category,
                    summary.as_str(),
                    heading,
                    pending_count,
                    palette,
                ))
                .when(!summary.as_str().is_empty(), |d| {
                    d.child(render_approval_summary_body(
                        slot_tag,
                        item_id,
                        summary.as_str(),
                        is_plan,
                        is_hidden_cmd,
                        palette,
                    ))
                })
                .child(rows)
                .child(
                    h_flex()
                        .debug_selector(move || {
                            if write_in_active {
                                "perm-writein-selected".into()
                            } else {
                                "perm-writein-idle".into()
                            }
                        })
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
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if write_in_active {
                                    palette.accent
                                } else {
                                    palette.hairline_strong
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(write_in_active, |r| {
                                    r.child(div().size(px(6.0)).rounded_full().bg(palette.accent))
                                }),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(alt_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .xsmall(),
                            ),
                        )
                        .child(render_kbd_badge(write_in_num, palette)),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.0))
                        .pt(px(2.0))
                        .child(if in_flight {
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
                                    resolve_permission(
                                        &skip_st,
                                        &skip_tgt,
                                        PermissionDecision::DENY,
                                        cx,
                                    );
                                },
                            )
                        })
                        .child(if in_flight {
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
                                },
                            )
                        }),
                ),
        )
        .into_any_element()
}
